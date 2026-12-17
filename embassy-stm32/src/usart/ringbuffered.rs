use core::future::poll_fn;
use core::mem;
use core::sync::atomic::{Ordering, compiler_fence};
use core::task::Poll;

use embassy_embedded_hal::SetConfig;
use embassy_futures::select::{Either, select};
use embedded_io_async::ReadReady;

#[cfg(not(any(usart_v3, usart_v4)))]
use super::rdr;
use super::{
    Config, ConfigError, Error, Info, State, UartRx, UsartWord, clear_interrupt_flags, flush, reconfigure,
    set_baudrate, sr,
};
use crate::dma::{ReadableRingBuffer, RingBufferError, RingBufferTableSlot};
use crate::gpio::Flex;
use crate::interrupt::InterruptExt;
use crate::mode::Async;
use crate::rcc::{MaybeWakeGuard, PowerMode};
use crate::time::Hertz;
use crate::usart::Regs;

/// Rx-only Ring-buffered UART Driver
///
/// Created with [UartRx::into_ring_buffered]
///
/// ### Notes on 'waiting for words'
///
/// The `read(buf)` (but not `read()`) function may need to wait for
/// words to arrive, if the ring buffer does not contain enough words
/// to fill the buffer passed by the caller of the function, or is
/// empty.
///
/// Waiting for words operates in one of three modes, depending on
/// the behavior of the sender, the size of the buffer passed
/// to the function, and the configuration:
///
/// - If the sender sends intermittently, the 'idle line'
///   condition will be detected when the sender stops, and any
///   words in the ring buffer will be returned. If there are no
///   words in the buffer, the check will be repeated each time the
///   'idle line' condition is detected, so if the sender sends just
///   a single word, it will be returned once the 'idle line'
///   condition is detected.
///
/// - If the sender sends continuously, the call will wait until
///   the DMA controller indicates that it has written to either the
///   middle word or last word of the ring buffer ('half transfer'
///   or 'transfer complete', respectively). This does not indicate
///   the buffer is half-full or full, though, because the DMA
///   controller does not detect those conditions; it sends an
///   interrupt when those specific buffer addresses have been
///   written.
///
/// - If `eager_reads` is enabled in `config`, the UART interrupt
///   is enabled on all data reception and the call will only wait
///   for at least one word to be available before returning.
///
/// In the first two cases this will result in variable latency due to the
/// buffering effect. For example, if the baudrate is 2400 bps, and
/// the configuration is 8 data bits (so each word is one byte), no parity
/// bit, and one stop bit, then a byte will be received every ~4.16ms. If
/// the ring buffer is 32 bytes, then a 'wait for bytes' delay may have to
/// wait for 16 bytes in the worst case, resulting in a delay (latency) of
/// ~62.46ms for the first byte in the ring buffer. If the sender
/// sends only 6 bytes and then stops, but the buffer was empty when
/// the read function was called, then those bytes may not be returned
/// until ~24.96ms after the first byte was received (time for 5
/// additional bytes plus the 'idle frame' which triggers the 'idle
/// line' condition).
///
/// Applications subject to this latency must be careful if they
/// also apply timeouts during reception, as it may appear (to
/// them) that the sender has stopped sending when it did not. In
/// the example above, a 50ms timeout (12 bytes at 2400bps) might
/// seem to be reasonable to detect that the sender has stopped
/// sending, but would be falsely triggered in the worst-case
/// buffer delay scenario.
///
/// Note: Enabling `eager_reads` with `RingBufferedUartRx` will enable
/// an UART RXNE interrupt, which will cause an interrupt to occur on
/// every received word. The data is still copied using DMA, but
/// there is nevertheless additional processing overhead for each word.
pub struct RingBufferedUartRx<'d, W: UsartWord = u8> {
    info: &'static Info,
    state: &'static State,
    kernel_clock: Hertz,
    wake_guard: MaybeWakeGuard,
    _rx: Option<Flex<'d>>,
    _rts: Option<Flex<'d>>,
    ring_buf: ReadableRingBuffer<'d, W>,
}

impl<'d, W: UsartWord> SetConfig for RingBufferedUartRx<'d, W> {
    type Config = Config;
    type ConfigError = ConfigError;

    fn set_config(&mut self, config: &Self::Config) -> Result<(), Self::ConfigError> {
        self.set_config(config)
    }
}

impl<'d> UartRx<'d, Async> {
    /// Turn the `UartRx` into a buffered uart which can continuously receive in the background
    /// without the possibility of losing words. The `dma_buf` is a buffer registered to the
    /// DMA controller, and must be large enough to prevent overflows.
    ///
    /// The word type is taken from `dma_buf`: pass a `[u8]` buffer for 7 or 8 data bits, or a
    /// `[u16]` buffer for 9 data bits. A `[u16]` buffer requires
    /// [`DataBits::DataBits9`](crate::usart::DataBits::DataBits9) to be useful;
    /// with a narrower word size the high-order bits of each received word are zero.
    pub fn into_ring_buffered<W: UsartWord>(
        mut self,
        dma_buf: &'d mut [W],
        slot: &'d mut RingBufferTableSlot,
    ) -> RingBufferedUartRx<'d, W> {
        assert!(!dma_buf.is_empty() && dma_buf.len() <= 0xFFFF);

        let opts = Default::default();

        // Safety: we forget the struct before this function returns.
        let rx_dma = self.rx_dma.as_mut().unwrap();
        let request = rx_dma.request;
        let rx_dma = unsafe { rx_dma.channel.clone_unchecked() };

        let info = self.info;
        let state = self.state;
        let kernel_clock = self.kernel_clock;
        let ring_buf = unsafe { ReadableRingBuffer::new(rx_dma, request, W::rdr_ptr(info.regs), dma_buf, slot, opts) };
        let rx = unsafe { self.rx.as_ref().map(|x| x.clone_unchecked()) };
        let rts = unsafe { self.rts.as_ref().map(|x| x.clone_unchecked()) };

        let wake_guard = MaybeWakeGuard::new(PowerMode::Sleep);

        // Don't disable the clock
        mem::forget(self);

        RingBufferedUartRx {
            info,
            state,
            kernel_clock,
            wake_guard,
            _rx: rx,
            _rts: rts,
            ring_buf,
        }
    }
}

impl<'d, W: UsartWord> RingBufferedUartRx<'d, W> {
    /// Reconfigure the driver
    pub fn set_config(&mut self, config: &Config) -> Result<(), ConfigError> {
        self.state
            .eager_reads
            .store(config.eager_reads.unwrap_or(0), Ordering::Relaxed);
        reconfigure(self.info, self.kernel_clock, config)
    }

    /// Configure and start the DMA backed UART receiver
    ///
    /// Note: This is also done automatically by the read functions if
    /// required.
    pub fn start(&mut self) {
        self.wake_guard.enable();

        // Clear the buffer so that it is ready to receive data
        compiler_fence(Ordering::SeqCst);
        self.ring_buf.start();

        let r = self.info.regs;
        // discard bytes received while DMA requests were disabled.
        #[cfg(any(usart_v3, usart_v4))]
        if !r.cr3().read().dmar() {
            r.rqr().write(|w| w.set_rxfrq(true));
        }
        // clear all interrupts and DMA Rx Request
        r.cr1().modify(|w| {
            // use RXNE only when returning reads early
            w.set_rxneie(self.state.eager_reads.load(Ordering::Relaxed) > 0);
            // enable parity interrupt if not ParityNone
            w.set_peie(w.pce());
            // enable idle line interrupt
            w.set_idleie(true);
        });
        r.cr3().modify(|w| {
            // enable Error Interrupt: (Frame error, Noise error, Overrun error)
            w.set_eie(true);
            // enable DMA Rx Request
            w.set_dmar(true);
        });
    }

    /// Stop DMA backed UART receiver and release its low-power Stop blocker.
    pub fn stop(&mut self) {
        let r = self.info.regs;
        // Clear all RX interrupts and DMA Rx Request before pausing DMA so
        // no new flags latch while the channel drains.
        r.cr1().modify(|w| {
            // disable RXNE interrupt
            w.set_rxneie(false);
            // disable parity interrupt
            w.set_peie(false);
            // disable idle line interrupt
            w.set_idleie(false);
            #[cfg(any(usart_v3, usart_v4))]
            w.set_uesm(false);
        });
        r.cr3().modify(|w| {
            // disable Error Interrupt: (Frame error, Noise error, Overrun error)
            w.set_eie(false);
            // disable DMA Rx Request
            w.set_dmar(false);
            #[cfg(any(usart_v3, usart_v4))]
            w.set_wufie(false);
        });

        self.ring_buf.stop();

        #[cfg(any(usart_v3, usart_v4))]
        super::clear_rx_flags(r, sr(r).read());
        self.info.interrupt.unpend();
        self.wake_guard.disable();

        compiler_fence(Ordering::SeqCst);
    }

    /// Discards all data currently in the ring buffer.
    /// Returns error that were detected during background reception,
    /// and were not yet consumed by calling read functions.
    /// After calling this function ring buffer is empty and has no errors.
    pub fn clear(&mut self) -> Result<(), Error> {
        let result = check_idle_and_errors(self.info.regs);
        // clear ring buffer after clearing errors, otherwise errors
        // that occur between could leave garbage and be unnoticed
        self.ring_buf.clear();
        result.map(|_| ())
    }

    /// (Re-)start DMA and Uart if it is not running (has not been started yet or has failed), and
    /// check for errors in status register. Error flags are checked/cleared first.
    fn start_dma_and_check_errors(&mut self) -> Result<(), Error> {
        let r = self.info.regs;

        let status = check_idle_and_errors(r);
        if !r.cr3().read().dmar() {
            self.start();
        }
        if status?.1 {
            self.state.tc_flag.store(true, Ordering::Release);
            self.state.tx_waker.wake();
        }
        Ok(())
    }

    /// Read words that are available in the ring buffer, or wait for
    /// words to become available and return them. Returns the number of
    /// words read into `buf`.
    ///
    /// Background reception is started if necessary (if `start_uart()` had
    /// not previously been called, or if an error was detected which
    /// caused background reception to be stopped).
    ///
    /// Background reception is terminated when an error is returned.
    /// It must be started again by calling `start_uart()` or by
    /// calling a read function again.
    pub async fn read(&mut self, buf: &mut [W]) -> Result<usize, Error> {
        self.start_dma_and_check_errors()?;

        // In half-duplex mode, we need to disable the Transmitter and enable the Receiver
        // since they can't operate simultaneously on the shared line
        let r = self.info.regs;
        if r.cr3().read().hdsel() && r.cr1().read().te() {
            // Wait for any in-flight transmission to complete before disabling the
            // transmitter, otherwise the last byte(s) would be truncated on the wire.
            flush(self.info, self.state).await?;

            r.cr1().modify(|reg| {
                reg.set_re(true);
                reg.set_te(false);
            });
        }

        loop {
            match self.ring_buf.read(buf) {
                Ok((0, _)) => {}
                Ok((len, _)) => {
                    return Ok(len);
                }
                Err(_) => {
                    self.stop();
                    return Err(Error::Overrun);
                }
            }

            match self.wait_for_data_or_idle().await {
                Ok(_) => {}
                Err(err) => {
                    self.stop();
                    return Err(err);
                }
            }
        }
    }

    /// Wait for uart idle or dma half-full or full
    async fn wait_for_data_or_idle(&mut self) -> Result<(), Error> {
        compiler_fence(Ordering::SeqCst);

        loop {
            // Future which completes when idle line is detected
            let s = self.state;
            let mut uart_init = false;
            let uart = poll_fn(|cx| {
                s.rx_waker.register(cx.waker());

                compiler_fence(Ordering::SeqCst);

                // We may have been woken by IDLE or, if eager_reads is set, by RXNE.
                // However, DMA will clear RXNE, so we can't check directly, and because
                // the other future borrows `ring_buf`, we can't check `len()` here either.
                // Instead, return from this future and we'll check the length afterwards.
                let eager = s.eager_reads.load(Ordering::Relaxed) > 0;

                let (idle, tc) = check_idle_and_errors(self.info.regs)?;
                if tc {
                    self.state.tc_flag.store(true, Ordering::Release);
                    self.state.tx_waker.wake();
                }
                if idle || (eager && uart_init) {
                    // Idle line is detected, or eager reads is set and some data is available.
                    Poll::Ready(Ok(idle))
                } else {
                    uart_init = true;
                    Poll::Pending
                }
            });

            let mut dma_init = false;
            // Future which completes when the DMA controller indicates it
            // has written to the ring buffer's middle word, or last word
            let dma = poll_fn(|cx| {
                self.ring_buf.set_waker(cx.waker());

                let status = match dma_init {
                    false => Poll::Pending,
                    true => Poll::Ready(()),
                };

                dma_init = true;
                status
            });

            match select(uart, dma).await {
                // UART woke with line idle
                Either::First(Ok(true)) => {
                    return Ok(());
                }
                // UART woke without idle or error: word received
                Either::First(Ok(false)) => {
                    let eager = self.state.eager_reads.load(Ordering::Relaxed);
                    if eager > 0 && self.ring_buf.len().unwrap_or(0) >= eager {
                        return Ok(());
                    } else {
                        continue;
                    }
                }
                // UART woke with error
                Either::First(Err(e)) => {
                    return Err(e);
                }
                // DMA woke
                Either::Second(()) => return Ok(()),
            }
        }
    }

    /// Return whether the DMA ring buffer contains data, so that a read would not wait.
    pub fn read_ready(&mut self) -> Result<bool, Error> {
        let len = self.ring_buf.len().map_err(|e| match e {
            RingBufferError::Overrun => Error::Overrun,
        })?;
        Ok(len > 0)
    }

    /// Set baudrate
    pub fn set_baudrate(&self, baudrate: u32) -> Result<(), ConfigError> {
        set_baudrate(self.info, self.kernel_clock, baudrate)
    }
}

impl<W: UsartWord> Drop for RingBufferedUartRx<'_, W> {
    fn drop(&mut self) {
        self.stop();
        super::drop_tx_rx(self.info, self.state);
    }
}

/// Check and clear idle and error interrupts, return true if idle, Err(e) on error
///
/// All flags are read and cleared in a single step, respectively. When more than one flag is set
/// at the same time, all flags will be cleared but only one flag will be reported. So the other
/// flag(s) will gone missing unnoticed. The error flags are checked first, the idle flag last.
///
/// For usart_v1 and usart_v2, all status flags must be handled together anyway because all flags
/// are cleared by a single read to the RDR register. That read's value is discarded here, so the
/// byte-wide access this uses to clear the flags is sufficient even when the peripheral is
/// configured for 9 bit words.
fn check_idle_and_errors(r: Regs) -> Result<(bool, bool), Error> {
    // SAFETY: read only and we only use Rx related flags
    let sr = sr(r).read();

    #[cfg(not(any(usart_v3, usart_v4)))]
    unsafe {
        // This read also clears the error and idle interrupt flags on v1 (TODO and v2?)
        rdr(r).read_volatile()
    };
    clear_interrupt_flags(r, sr);

    if sr.pe() {
        Err(Error::Parity)
    } else if sr.fe() {
        Err(Error::Framing)
    } else if sr.ne() {
        Err(Error::Noise)
    } else if sr.ore() {
        Err(Error::Overrun)
    } else {
        r.cr1().modify(|w| w.set_idleie(true));
        Ok((sr.idle(), sr.tc()))
    }
}

impl<W: UsartWord> embedded_io_async::ErrorType for RingBufferedUartRx<'_, W> {
    type Error = Error;
}

impl embedded_io_async::Read for RingBufferedUartRx<'_, u8> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
        self.read(buf).await
    }
}

impl<W: UsartWord> ReadReady for RingBufferedUartRx<'_, W> {
    fn read_ready(&mut self) -> Result<bool, Self::Error> {
        RingBufferedUartRx::read_ready(self)
    }
}
