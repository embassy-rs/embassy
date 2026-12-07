//! Async buffered UART driver.
//!
//! Note that discarding a future from a read or write operation may lead to losing
//! data. For example, when using `futures_util::future::select` and completion occurs
//! on the "other" future, you should capture the incomplete future and continue to use
//! it for the next read or write. This pattern is a consideration for all IO, and not
//! just serial communications.
//!
//! Please also see [crate::uarte] to understand when [BufferedUarte] should be used.

use core::cmp::min;
use core::future::{Future, poll_fn};
use core::marker::PhantomData;
use core::slice;
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, AtomicUsize, Ordering, compiler_fence};
use core::task::Poll;

use embassy_hal_internal::Peri;
use embassy_hal_internal::atomic_ring_buffer::RingBuffer;
use pac::uarte::vals;
// Re-export SVD variants to allow user to directly set values.
pub use pac::uarte::vals::ConfigParity as Parity;

use crate::gpio::Flex;
use crate::interrupt::InterruptExt;
use crate::interrupt::typelevel::Interrupt;
use crate::ppi::{self, ChannelNumber, ConfigurableChannel, Event, Group, GroupNumber, Ppi, PpiGroup, Task};
use crate::timer::{Instance as TimerInstance, Timer};
use crate::uarte::{
    Config, ConfigError, CtsPin, DMA_SIZE, Instance as UarteInstance, RtsPin, RxPin, TxPin, configure,
    configure_rx_pins, configure_tx_pins, drop_tx_rx, set_baudrate,
};
use crate::{interrupt, pac};

pub(crate) struct State {
    tx_buf: RingBuffer,
    tx_count: AtomicUsize,

    rx_buf: RingBuffer,
    rx_started: AtomicBool,
    rx_ppi_ch: AtomicU8,
    rx_overrun: AtomicBool,
    /// The TIMER counting RXDRDY events.
    rx_timer: AtomicPtr<()>,
}

/// UART error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub enum Error {
    /// Buffer Overrun
    Overrun,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Overrun => f.write_str("buffer overrun"),
        }
    }
}

impl core::error::Error for Error {}

impl State {
    pub(crate) const fn new() -> Self {
        Self {
            tx_buf: RingBuffer::new(),
            tx_count: AtomicUsize::new(0),

            rx_buf: RingBuffer::new(),
            rx_started: AtomicBool::new(false),
            rx_ppi_ch: AtomicU8::new(0),
            rx_overrun: AtomicBool::new(false),
            rx_timer: AtomicPtr::new(core::ptr::null_mut()),
        }
    }
}

/// Interrupt handler.
pub struct InterruptHandler<U: UarteInstance> {
    _phantom: PhantomData<U>,
}

impl<U: UarteInstance> interrupt::typelevel::Handler<U::Interrupt> for InterruptHandler<U> {
    unsafe fn on_interrupt() {
        //trace!("irq: start");
        let r = U::regs();
        let ss = U::state();
        let s = U::buffered_state();

        if let Some(mut rx) = unsafe { s.rx_buf.try_writer() } {
            let buf_len = s.rx_buf.len();
            let half_len = buf_len / 2;

            if r.events_error().read() != 0 {
                r.events_error().write_value(0);
                let errs = r.errorsrc().read();
                r.errorsrc().write_value(errs);

                if errs.overrun() {
                    s.rx_overrun.store(true, Ordering::Release);
                    ss.rx_waker.wake();
                }
            }

            // Received some bytes, wake task.
            if r.inten().read().rxdrdy() && r.events_rxdrdy().read() != 0 {
                r.intenclr().write(|w| w.set_rxdrdy(true));
                r.events_rxdrdy().write_value(0);
                ss.rx_waker.wake();
            }

            if r.events_dma().rx().ready().read() != 0 || !s.rx_started.load(Ordering::Relaxed) {
                //trace!("  irq_rx: rxstarted");
                let (ptr, len) = rx.push_buf();
                if len >= half_len {
                    r.events_dma().rx().ready().write_value(0);

                    //trace!("  irq_rx: starting second {:?}", half_len);

                    // Set up the DMA read
                    r.dma().rx().ptr().write_value(ptr as u32);
                    r.dma().rx().maxcnt().write(|w| w.set_maxcnt(half_len as _));

                    if s.rx_started.load(Ordering::Relaxed) {
                        // Queue the transfer: the PPI channel starts it when the running one ends
                        // (ENDRX), and then disables itself. If that ENDRX has already happened,
                        // the PPI channel never fires; the check below catches that.
                        let chn = s.rx_ppi_ch.load(Ordering::Relaxed);
                        ppi::regs().chenset().write(|w| w.0 = 1 << chn);
                    } else {
                        r.tasks_dma().rx().start().write_value(1);
                        s.rx_started.store(true, Ordering::Relaxed);
                    }

                    rx.push_done(half_len);
                } else {
                    //trace!("  irq_rx: rxstarted no buf");
                    r.intenclr().write(|w| w.set_dmarxready(true));
                }
            }

            // If a transfer is queued but the PPI channel missed the ENDRX it waits for, the DMA
            // has stopped. Read its state from the hardware every time rather than counting ENDRX
            // events: ENDRX is a flag, so two transfers ending while this interrupt is held off
            // look like one.
            let pos = RxDmaPos::read(s);
            if pos.queued {
                match pos.counter_past_dma_end(buf_len) {
                    Some(0) => {
                        // All bytes of the running transfer are counted, nothing more. Either it is
                        // still finishing and the PPI channel will start the queued transfer, or
                        // it ended before the channel was armed. Nothing is waiting either way, so
                        // decide when the next byte arrives.
                        r.intenset().write(|w| w.set_rxdrdy(true));
                    }
                    Some(_) => {
                        // A byte past the end of the running transfer has been received, so the
                        // running transfer ended at least one frame ago: the PPI channel missed
                        // its ENDRX and can't fire any more. Start the queued transfer by hand.
                        let chn = s.rx_ppi_ch.load(Ordering::Relaxed);
                        ppi::regs().chenclr().write(|w| w.set_ch(chn as _, true));
                        r.tasks_dma().rx().start().write_value(1);
                        ss.rx_waker.wake();
                    }
                    None => {}
                }
            }
        }

        // =============================

        if let Some(mut tx) = unsafe { s.tx_buf.try_reader() } {
            // TX end
            if r.events_dma().tx().end().read() != 0 {
                r.events_dma().tx().end().write_value(0);

                let n = s.tx_count.load(Ordering::Relaxed);
                //trace!("  irq_tx: endtx {:?}", n);
                tx.pop_done(n);
                ss.tx_waker.wake();
                s.tx_count.store(0, Ordering::Relaxed);
            }

            // If not TXing, start.
            if s.tx_count.load(Ordering::Relaxed) == 0 {
                let (ptr, len) = tx.pop_buf();
                let len = len.min(DMA_SIZE);
                if len != 0 {
                    //trace!("  irq_tx: starting {:?}", len);
                    s.tx_count.store(len, Ordering::Relaxed);

                    // Set up the DMA write
                    r.dma().tx().ptr().write_value(ptr as u32);
                    r.dma().tx().maxcnt().write(|w| w.set_maxcnt(len as _));

                    // Start UARTE Transmit transaction
                    r.tasks_dma().tx().start().write_value(1);
                }
            }
        }

        //trace!("irq: end");
    }
}

/// Read the RXDRDY count, in the ring's `0..2*len` index space.
fn rxdrdy_counter(timer: pac::timer::Timer, len: usize) -> usize {
    // Read the RXDRDY counter. The interrupt also captures into CC[0]; if it does so between the
    // reader's capture and read, the reader gets the newer count, which is just as valid.
    timer.tasks_capture(0).write_value(1);
    let mut rxdrdy = timer.cc(0).read() as usize;
    //trace!("  rxdrdy count = {:?}", rxdrdy);

    // We've set a compare channel that resets the counter to 0 when it reaches `len*2`.
    // However, it's unclear if that's instant, or there's a small window where you can
    // still read `len()*2`.
    // This could happen if in one clock cycle the counter is updated, and in the next the
    // clear takes effect. The docs are very sparse, they just say "Task delays: After TIMER
    // is started, the CLEAR, COUNT, and STOP tasks are guaranteed to take effect within one
    // clock cycle of the PCLK16M." :shrug:
    // So, we wrap the counter ourselves, just in case.
    if rxdrdy >= len * 2 {
        rxdrdy = 0;
    }

    rxdrdy
}

/// Where the RX DMA is, read from the hardware.
///
/// RX transfers are exactly half the ring each, back to back. At most one is queued (set up, with
/// the ENDRX -> STARTRX PPI channel armed) while another one runs.
struct RxDmaPos {
    /// Received bytes, from the RXDRDY counter, in the ring's `0..2*len` index space.
    ///
    /// RXDRDY fires when a byte enters the UARTE, before the DMA writes it to RAM. While the DMA is
    /// stopped, received bytes wait in the UARTE, and some of them are already counted.
    counter: usize,
    /// End of the transfers the DMA has started, in the same index space. The DMA writes nothing
    /// past it.
    dma_end: usize,
    /// Whether a transfer is queued and hasn't started yet.
    queued: bool,
}

impl RxDmaPos {
    /// Read the position. The interrupt changes the ring's write index and the PPI channel, so the
    /// reader must call this with the interrupt masked to get a consistent result.
    fn read(s: &State) -> Self {
        let len = s.rx_buf.len();
        let timer = unsafe { pac::timer::Timer::from_ptr(s.rx_timer.load(Ordering::Relaxed)) };

        // Read the counter before the PPI channel: if the channel is still armed when read, the
        // queued transfer hadn't started when the counter was read either.
        let counter = rxdrdy_counter(timer, len);
        let chn = s.rx_ppi_ch.load(Ordering::Relaxed);
        let queued = ppi::regs().chen().read().ch(chn as _);

        // The ring's write index is the end of all transfers set up so far. A queued transfer
        // hasn't started.
        let mut dma_end = s.rx_buf.end.load(Ordering::Relaxed);
        if queued {
            dma_end = (dma_end + 2 * len - len / 2) % (2 * len);
        }

        Self {
            counter,
            dma_end,
            queued,
        }
    }

    /// How many bytes past `dma_end` the counter is, or `None` if the running transfer still has
    /// bytes to receive.
    fn counter_past_dma_end(&self, len: usize) -> Option<usize> {
        // The counter is never more than half the ring behind `dma_end` (the running transfer),
        // and never more than a few bytes past it (bytes waiting in the UARTE).
        let past = (self.counter + 2 * len - self.dma_end) % (2 * len);
        if past < len { Some(past) } else { None }
    }
}

/// Buffered UARTE driver.
pub struct BufferedUarte<'d> {
    tx: BufferedUarteTx<'d>,
    rx: BufferedUarteRx<'d>,
}

impl<'d> Unpin for BufferedUarte<'d> {}

impl<'d> BufferedUarte<'d> {
    /// Create a new BufferedUarte without hardware flow control.
    ///
    /// # Panics
    ///
    /// Panics if `rx_buffer.len()` is odd.
    #[allow(clippy::too_many_arguments)]
    pub fn new<U: UarteInstance, T: TimerInstance>(
        uarte: Peri<'d, U>,
        txd: Peri<'d, impl TxPin<U>>,
        rxd: Peri<'d, impl RxPin<U>>,
        timer: Peri<'d, T>,
        ppi_ch1: Peri<'d, impl ConfigurableChannel>,
        ppi_ch2: Peri<'d, impl ConfigurableChannel>,
        ppi_group: Peri<'d, impl Group>,
        _irq: impl interrupt::typelevel::Binding<U::Interrupt, InterruptHandler<U>> + 'd,
        tx_buffer: &'d mut [u8],
        rx_buffer: &'d mut [u8],
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            uarte,
            Flex::new(txd),
            Flex::new(rxd),
            None,
            None,
            timer,
            ChannelNumber::new(ppi_ch1),
            ChannelNumber::new(ppi_ch2),
            GroupNumber::new(ppi_group),
            tx_buffer,
            rx_buffer,
            config,
        )
    }

    /// Create a new BufferedUarte with hardware flow control (RTS/CTS)
    ///
    /// # Panics
    ///
    /// Panics if `rx_buffer.len()` is odd.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_rtscts<U: UarteInstance, T: TimerInstance>(
        uarte: Peri<'d, U>,
        txd: Peri<'d, impl TxPin<U>>,
        rxd: Peri<'d, impl RxPin<U>>,
        cts: Peri<'d, impl CtsPin<U>>,
        rts: Peri<'d, impl RtsPin<U>>,
        timer: Peri<'d, T>,
        ppi_ch1: Peri<'d, impl ConfigurableChannel>,
        ppi_ch2: Peri<'d, impl ConfigurableChannel>,
        ppi_group: Peri<'d, impl Group>,
        _irq: impl interrupt::typelevel::Binding<U::Interrupt, InterruptHandler<U>> + 'd,
        tx_buffer: &'d mut [u8],
        rx_buffer: &'d mut [u8],
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            uarte,
            Flex::new(txd),
            Flex::new(rxd),
            Some(Flex::new(cts)),
            Some(Flex::new(rts)),
            timer,
            ChannelNumber::new(ppi_ch1),
            ChannelNumber::new(ppi_ch2),
            GroupNumber::new(ppi_group),
            tx_buffer,
            rx_buffer,
            config,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_inner<U: UarteInstance, T: TimerInstance>(
        peri: Peri<'d, U>,
        txd: Flex<'d>,
        rxd: Flex<'d>,
        cts: Option<Flex<'d>>,
        rts: Option<Flex<'d>>,
        timer: Peri<'d, T>,
        ppi_ch1: ChannelNumber,
        ppi_ch2: ChannelNumber,
        ppi_group: GroupNumber,
        tx_buffer: &'d mut [u8],
        rx_buffer: &'d mut [u8],
        config: Config,
    ) -> Result<Self, ConfigError> {
        let r = U::regs();
        let irq = U::Interrupt::IRQ;
        let state = U::state();

        let clk = U::clk();
        configure(r, config, cts.is_some(), clk)?;

        let tx = BufferedUarteTx::new_innerer(unsafe { peri.clone_unchecked() }, txd, cts, tx_buffer, clk);
        let rx = BufferedUarteRx::new_innerer(peri, rxd, rts, timer, ppi_ch1, ppi_ch2, ppi_group, rx_buffer);

        r.enable().write(|w| w.set_enable(vals::Enable::Enabled));
        irq.pend();
        unsafe { irq.enable() };

        state.tx_rx_refcount.store(2, Ordering::Relaxed);

        Ok(Self { tx, rx })
    }

    /// Adjust the baud rate to the provided value.
    pub fn set_baudrate(&mut self, baudrate: u32) -> Result<(), ConfigError> {
        self.tx.set_baudrate(baudrate)
    }

    /// Split the UART in writer and reader parts.
    ///
    /// This allows reading and writing concurrently from independent tasks.
    pub fn split(self) -> (BufferedUarteTx<'d>, BufferedUarteRx<'d>) {
        (self.tx, self.rx)
    }

    /// Split the UART in writer and reader parts, by reference.
    ///
    /// The returned halves borrow from `self`, so you can drop them and go back to using
    /// the "un-split" `self`. This allows temporarily splitting the UART.
    pub fn split_ref(&mut self) -> (BufferedUarteTx<'_>, BufferedUarteRx<'_>) {
        (
            BufferedUarteTx {
                r: self.tx.r,
                _irq: self.tx._irq,
                state: self.tx.state,
                buffered_state: self.tx.buffered_state,
                clk: self.tx.clk,
                is_borrowed: true,
                _p: PhantomData,
            },
            BufferedUarteRx {
                r: self.rx.r,
                state: self.rx.state,
                buffered_state: self.rx.buffered_state,
                resources: None,
                is_borrowed: true,
                _p: PhantomData,
            },
        )
    }

    /// Pull some bytes from this source into the specified buffer, returning how many bytes were read.
    pub async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        self.rx.read(buf).await
    }

    /// Return the contents of the internal buffer, filling it with more data from the inner reader if it is empty.
    pub async fn fill_buf(&mut self) -> Result<&[u8], Error> {
        self.rx.fill_buf().await
    }

    /// Tell this buffer that `amt` bytes have been consumed from the buffer, so they should no longer be returned in calls to `fill_buf`.
    pub fn consume(&mut self, amt: usize) {
        self.rx.consume(amt)
    }

    /// Check whether there is data available to read without waiting.
    ///
    /// If this returns `true`, the next call to [`read`](Self::read) or [`fill_buf`](Self::fill_buf) will not wait.
    pub fn read_ready(&mut self) -> Result<bool, Error> {
        self.rx.read_ready()
    }

    /// Write a buffer into this writer, returning how many bytes were written.
    pub async fn write(&mut self, buf: &[u8]) -> Result<usize, Error> {
        self.tx.write(buf).await
    }

    /// Try writing a buffer without waiting, returning how many bytes were written.
    pub fn try_write(&mut self, buf: &[u8]) -> Result<usize, Error> {
        self.tx.try_write(buf)
    }

    /// Flush this output stream, ensuring that all intermediately buffered contents reach their destination.
    pub async fn flush(&mut self) -> Result<(), Error> {
        self.tx.flush().await
    }
}

/// Writer part of the buffered UARTE driver.
pub struct BufferedUarteTx<'d> {
    r: pac::uarte::Uarte,
    _irq: interrupt::Interrupt,
    state: &'static crate::uarte::State,
    buffered_state: &'static State,
    clk: u32,
    /// Whether this half was borrowed via `split_ref`, in which case dropping it must not tear down the peripheral.
    is_borrowed: bool,
    _p: PhantomData<&'d ()>,
}

impl<'d> BufferedUarteTx<'d> {
    /// Create a new BufferedUarteTx without hardware flow control.
    pub fn new<U: UarteInstance>(
        uarte: Peri<'d, U>,
        txd: Peri<'d, impl TxPin<U>>,
        _irq: impl interrupt::typelevel::Binding<U::Interrupt, InterruptHandler<U>> + 'd,
        tx_buffer: &'d mut [u8],
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(uarte, Flex::new(txd), None, tx_buffer, config)
    }

    /// Create a new BufferedUarteTx with hardware flow control (CTS)
    pub fn new_with_cts<U: UarteInstance>(
        uarte: Peri<'d, U>,
        txd: Peri<'d, impl TxPin<U>>,
        cts: Peri<'d, impl CtsPin<U>>,
        _irq: impl interrupt::typelevel::Binding<U::Interrupt, InterruptHandler<U>> + 'd,
        tx_buffer: &'d mut [u8],
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(uarte, Flex::new(txd), Some(Flex::new(cts)), tx_buffer, config)
    }

    fn new_inner<U: UarteInstance>(
        peri: Peri<'d, U>,
        txd: Flex<'d>,
        cts: Option<Flex<'d>>,
        tx_buffer: &'d mut [u8],
        config: Config,
    ) -> Result<Self, ConfigError> {
        let r = U::regs();
        let irq = U::Interrupt::IRQ;
        let state = U::state();
        let _buffered_state = U::buffered_state();

        let clk = U::clk();
        configure(r, config, cts.is_some(), clk)?;

        let this = Self::new_innerer(peri, txd, cts, tx_buffer, clk);

        r.enable().write(|w| w.set_enable(vals::Enable::Enabled));
        irq.pend();
        unsafe { irq.enable() };

        state.tx_rx_refcount.store(1, Ordering::Relaxed);

        Ok(this)
    }

    fn new_innerer<U: UarteInstance>(
        _peri: Peri<'d, U>,
        txd: Flex<'d>,
        cts: Option<Flex<'d>>,
        tx_buffer: &'d mut [u8],
        clk: u32,
    ) -> Self {
        let r = U::regs();
        let irq = U::Interrupt::IRQ;
        let state = U::state();
        let buffered_state = U::buffered_state();

        configure_tx_pins(r, txd, cts);

        // Initialize state
        buffered_state.tx_count.store(0, Ordering::Relaxed);
        let len = tx_buffer.len();
        unsafe { buffered_state.tx_buf.init(tx_buffer.as_mut_ptr(), len) };

        r.events_dma().tx().ready().write_value(0);

        // Enable interrupts
        r.intenset().write(|w| {
            w.set_dmatxend(true);
        });

        Self {
            r,
            _irq: irq,
            state,
            buffered_state,
            clk,
            is_borrowed: false,
            _p: PhantomData,
        }
    }

    /// Write a buffer into this writer, returning how many bytes were written.
    pub fn write<'a>(&'a mut self, buf: &'a [u8]) -> impl Future<Output = Result<usize, Error>> + 'a + use<'a, 'd> {
        poll_fn(move |cx| {
            //trace!("poll_write: {:?}", buf.len());
            let ss = self.state;
            let s = self.buffered_state;
            let mut tx = unsafe { s.tx_buf.writer() };

            let tx_buf = tx.push_slice();
            if tx_buf.is_empty() {
                //trace!("poll_write: pending");
                ss.tx_waker.register(cx.waker());
                return Poll::Pending;
            }

            let n = min(tx_buf.len(), buf.len());
            tx_buf[..n].copy_from_slice(&buf[..n]);
            tx.push_done(n);

            //trace!("poll_write: queued {:?}", n);

            compiler_fence(Ordering::SeqCst);
            self._irq.pend();

            Poll::Ready(Ok(n))
        })
    }

    /// Try writing a buffer without waiting, returning how many bytes were written.
    pub fn try_write(&mut self, buf: &[u8]) -> Result<usize, Error> {
        //trace!("poll_write: {:?}", buf.len());
        let s = self.buffered_state;
        let mut tx = unsafe { s.tx_buf.writer() };

        let tx_buf = tx.push_slice();
        if tx_buf.is_empty() {
            return Ok(0);
        }

        let n = min(tx_buf.len(), buf.len());
        tx_buf[..n].copy_from_slice(&buf[..n]);
        tx.push_done(n);

        //trace!("poll_write: queued {:?}", n);

        compiler_fence(Ordering::SeqCst);
        self._irq.pend();

        Ok(n)
    }

    /// Flush this output stream, ensuring that all intermediately buffered contents reach their destination.
    pub fn flush(&mut self) -> impl Future<Output = Result<(), Error>> + '_ {
        let ss = self.state;
        let s = self.buffered_state;
        poll_fn(move |cx| {
            //trace!("poll_flush");
            if !s.tx_buf.is_empty() {
                //trace!("poll_flush: pending");
                ss.tx_waker.register(cx.waker());
                return Poll::Pending;
            }

            Poll::Ready(Ok(()))
        })
    }

    /// Adjust the baud rate to the provided value.
    pub fn set_baudrate(&mut self, baudrate: u32) -> Result<(), ConfigError> {
        set_baudrate(self.r, baudrate, self.clk)
    }
}

impl<'a> Drop for BufferedUarteTx<'a> {
    fn drop(&mut self) {
        if self.is_borrowed {
            return;
        }

        let r = self.r;

        r.intenclr().write(|w| {
            w.set_txdrdy(true);
            w.set_dmatxready(true);
            w.set_txstopped(true);
        });
        r.events_txstopped().write_value(0);
        r.tasks_dma().tx().stop().write_value(1);
        while r.events_txstopped().read() == 0 {}

        let s = self.buffered_state;
        unsafe { s.tx_buf.deinit() }

        let s = self.state;
        drop_tx_rx(r, s);
    }
}

/// Peripherals owned by a [`BufferedUarteRx`] that aren't needed by a borrowed half.
struct RxResources<'d> {
    timer: Timer<'d>,
    _ppi_ch1: Ppi<'d, 1, 1>,
    _ppi_ch2: Ppi<'d, 1, 2>,
    ppi_group: PpiGroup<'d>,
}

/// Reader part of the buffered UARTE driver.
pub struct BufferedUarteRx<'d> {
    r: pac::uarte::Uarte,
    state: &'static crate::uarte::State,
    buffered_state: &'static State,
    /// `None` for a half borrowed via `split_ref`.
    resources: Option<RxResources<'d>>,
    /// Whether this half was borrowed via `split_ref`, in which case dropping it must not tear down the peripheral.
    is_borrowed: bool,
    _p: PhantomData<&'d ()>,
}

impl<'d> BufferedUarteRx<'d> {
    /// Create a new BufferedUarteRx without hardware flow control.
    ///
    /// # Panics
    ///
    /// Panics if `rx_buffer.len()` is odd.
    #[allow(clippy::too_many_arguments)]
    pub fn new<U: UarteInstance, T: TimerInstance>(
        uarte: Peri<'d, U>,
        rxd: Peri<'d, impl RxPin<U>>,
        timer: Peri<'d, T>,
        ppi_ch1: Peri<'d, impl ConfigurableChannel>,
        ppi_ch2: Peri<'d, impl ConfigurableChannel>,
        ppi_group: Peri<'d, impl Group>,
        _irq: impl interrupt::typelevel::Binding<U::Interrupt, InterruptHandler<U>> + 'd,
        rx_buffer: &'d mut [u8],
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            uarte,
            Flex::new(rxd),
            None,
            timer,
            ChannelNumber::new(ppi_ch1),
            ChannelNumber::new(ppi_ch2),
            GroupNumber::new(ppi_group),
            rx_buffer,
            config,
        )
    }

    /// Create a new BufferedUarteRx with hardware flow control (RTS)
    ///
    /// # Panics
    ///
    /// Panics if `rx_buffer.len()` is odd.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_rts<U: UarteInstance, T: TimerInstance>(
        uarte: Peri<'d, U>,
        rxd: Peri<'d, impl RxPin<U>>,
        rts: Peri<'d, impl RtsPin<U>>,
        timer: Peri<'d, T>,
        ppi_ch1: Peri<'d, impl ConfigurableChannel>,
        ppi_ch2: Peri<'d, impl ConfigurableChannel>,
        ppi_group: Peri<'d, impl Group>,
        _irq: impl interrupt::typelevel::Binding<U::Interrupt, InterruptHandler<U>> + 'd,
        rx_buffer: &'d mut [u8],
        config: Config,
    ) -> Result<Self, ConfigError> {
        Self::new_inner(
            uarte,
            Flex::new(rxd),
            Some(Flex::new(rts)),
            timer,
            ChannelNumber::new(ppi_ch1),
            ChannelNumber::new(ppi_ch2),
            GroupNumber::new(ppi_group),
            rx_buffer,
            config,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_inner<U: UarteInstance, T: TimerInstance>(
        peri: Peri<'d, U>,
        rxd: Flex<'d>,
        rts: Option<Flex<'d>>,
        timer: Peri<'d, T>,
        ppi_ch1: ChannelNumber,
        ppi_ch2: ChannelNumber,
        ppi_group: GroupNumber,
        rx_buffer: &'d mut [u8],
        config: Config,
    ) -> Result<Self, ConfigError> {
        let r = U::regs();
        let irq = U::Interrupt::IRQ;
        let state = U::state();
        let _buffered_state = U::buffered_state();

        configure(r, config, rts.is_some(), U::clk())?;

        let this = Self::new_innerer(peri, rxd, rts, timer, ppi_ch1, ppi_ch2, ppi_group, rx_buffer);

        r.enable().write(|w| w.set_enable(vals::Enable::Enabled));
        irq.pend();
        unsafe { irq.enable() };

        state.tx_rx_refcount.store(1, Ordering::Relaxed);

        Ok(this)
    }

    #[allow(clippy::too_many_arguments)]
    fn new_innerer<U: UarteInstance, T: TimerInstance>(
        _peri: Peri<'d, U>,
        rxd: Flex<'d>,
        rts: Option<Flex<'d>>,
        timer: Peri<'d, T>,
        ppi_ch1: ChannelNumber,
        ppi_ch2: ChannelNumber,
        ppi_group: GroupNumber,
        rx_buffer: &'d mut [u8],
    ) -> Self {
        assert!(rx_buffer.len() % 2 == 0);

        let r = U::regs();
        let state = U::state();
        let buffered_state = U::buffered_state();
        let timer_regs = T::regs();

        configure_rx_pins(r, rxd, rts);

        // Initialize state
        buffered_state.rx_started.store(false, Ordering::Relaxed);
        buffered_state.rx_overrun.store(false, Ordering::Relaxed);
        let rx_len = rx_buffer.len().min(DMA_SIZE * 2);
        unsafe { buffered_state.rx_buf.init(rx_buffer.as_mut_ptr(), rx_len) };

        // clear errors
        let errors = r.errorsrc().read();
        r.errorsrc().write_value(errors);

        r.events_dma().rx().ready().write_value(0);
        r.events_error().write_value(0);
        r.events_dma().rx().end().write_value(0);

        // Enable interrupts
        r.intenset().write(|w| {
            w.set_dmatxend(true);
            w.set_dmarxready(true);
            w.set_error(true);
        });

        // Configure byte counter.
        let timer = Timer::new_counter(timer);
        buffered_state.rx_timer.store(timer_regs.as_ptr(), Ordering::Relaxed);
        timer.cc(1).write(rx_len as u32 * 2);
        timer.cc(1).short_compare_clear();
        timer.clear();
        timer.start();

        let mut ppi_ch1 = Ppi::new_one_to_one_inner(ppi_ch1, Event::from_reg(r.events_rxdrdy()), timer.task_count());
        ppi_ch1.enable();

        buffered_state
            .rx_ppi_ch
            .store(ppi_ch2.number() as u8, Ordering::Relaxed);
        let mut ppi_group = PpiGroup::new_inner(ppi_group);
        let mut ppi_ch2 = Ppi::new_one_to_two_inner(
            ppi_ch2,
            Event::from_reg(r.events_dma().rx().end()),
            Task::from_reg(r.tasks_dma().rx().start()),
            ppi_group.task_disable_all(),
        );
        ppi_ch2.disable();
        ppi_group.add_channel(&ppi_ch2);

        Self {
            r,
            state,
            buffered_state,
            resources: Some(RxResources {
                timer,
                _ppi_ch1: ppi_ch1,
                _ppi_ch2: ppi_ch2,
                ppi_group,
            }),
            is_borrowed: false,
            _p: PhantomData,
        }
    }

    /// The ring index up to which received bytes are in RAM.
    fn rx_end(&self) -> usize {
        let s = self.buffered_state;
        let len = s.rx_buf.len();
        let pos = critical_section::with(|_| RxDmaPos::read(s));
        // Bytes counted past the end of the started transfers are still waiting in the UARTE.
        let start = s.rx_buf.start.load(Ordering::Relaxed);
        let received = (pos.counter + 2 * len - start) % (2 * len);
        let in_ram = (pos.dma_end + 2 * len - start) % (2 * len);
        (start + received.min(in_ram)) % (2 * len)
    }

    /// Pull some bytes from this source into the specified buffer, returning how many bytes were read.
    pub async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        let data = self.fill_buf().await?;
        let n = data.len().min(buf.len());
        buf[..n].copy_from_slice(&data[..n]);
        self.consume(n);
        Ok(n)
    }

    /// Return the contents of the internal buffer, filling it with more data from the inner reader if it is empty.
    pub fn fill_buf(&mut self) -> impl Future<Output = Result<&'_ [u8], Error>> {
        let r = self.r;
        let s = self.buffered_state;
        let ss = self.state;

        poll_fn(move |cx| {
            compiler_fence(Ordering::SeqCst);
            //trace!("poll_read");

            if s.rx_overrun.swap(false, Ordering::Acquire) {
                return Poll::Ready(Err(Error::Overrun));
            }

            let mut end = self.rx_end();

            // This logic mirrors `atomic_ring_buffer::Reader::pop_buf()`
            let mut start = s.rx_buf.start.load(Ordering::Relaxed);
            let len = s.rx_buf.len();
            if start == end {
                //trace!("  empty");
                ss.rx_waker.register(cx.waker());
                r.intenset().write(|w| w.set_rxdrdy(true));
                return Poll::Pending;
            }

            if start >= len {
                start -= len
            }
            if end >= len {
                end -= len
            }

            let n = if end > start { end - start } else { len - start };
            assert!(n != 0);
            //trace!("  uarte ringbuf: pop_buf {:?}..{:?}", start, start + n);

            let buf = s.rx_buf.buf.load(Ordering::Relaxed);
            Poll::Ready(Ok(unsafe { slice::from_raw_parts(buf.add(start), n) }))
        })
    }

    /// Tell this buffer that `amt` bytes have been consumed from the buffer, so they should no longer be returned in calls to `fill_buf`.
    pub fn consume(&mut self, amt: usize) {
        if amt == 0 {
            return;
        }

        let s = self.buffered_state;
        let mut rx = unsafe { s.rx_buf.reader() };
        rx.pop_done(amt);
        self.r.intenset().write(|w| w.set_dmarxready(true));
    }

    /// Check whether there is data available to read without waiting.
    ///
    /// If this returns `true`, the next call to [`read`](Self::read) or [`fill_buf`](Self::fill_buf) will not wait.
    pub fn read_ready(&mut self) -> Result<bool, Error> {
        let state = self.buffered_state;
        if state.rx_overrun.swap(false, Ordering::Acquire) {
            return Err(Error::Overrun);
        }

        let start = state.rx_buf.start.load(Ordering::Relaxed);
        let end = self.rx_end();

        Ok(start != end)
    }
}

impl<'a> Drop for BufferedUarteRx<'a> {
    fn drop(&mut self) {
        if self.is_borrowed {
            return;
        }

        if let Some(resources) = &mut self.resources {
            resources.ppi_group.disable_all();
            resources.timer.stop();
            // workaround errata 78
            #[cfg(any(feature = "_nrf51", feature = "_nrf52", feature = "_nrf5340", feature = "_nrf91"))]
            resources.timer.shutdown();
        }

        let r = self.r;

        r.intenclr().write(|w| {
            w.set_rxdrdy(true);
            w.set_dmarxready(true);
            w.set_rxto(true);
            w.set_error(true);
        });
        r.events_rxto().write_value(0);
        r.tasks_dma().rx().stop().write_value(1);
        while r.events_rxto().read() == 0 {}

        let s = self.buffered_state;
        unsafe { s.rx_buf.deinit() }

        let s = self.state;
        drop_tx_rx(r, s);
    }
}

mod _embedded_io {
    use super::*;

    impl embedded_io_async::Error for Error {
        fn kind(&self) -> embedded_io_async::ErrorKind {
            match *self {
                Error::Overrun => embedded_io_async::ErrorKind::OutOfMemory,
            }
        }
    }

    impl<'d> embedded_io_async::ErrorType for BufferedUarte<'d> {
        type Error = Error;
    }

    impl<'d> embedded_io_async::ErrorType for BufferedUarteRx<'d> {
        type Error = Error;
    }

    impl<'d> embedded_io_async::ErrorType for BufferedUarteTx<'d> {
        type Error = Error;
    }

    impl<'d> embedded_io_async::Read for BufferedUarte<'d> {
        async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
            self.read(buf).await
        }
    }

    impl<'d> embedded_io_async::Read for BufferedUarteRx<'d> {
        async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
            self.read(buf).await
        }
    }

    impl<'d> embedded_io_async::ReadReady for BufferedUarte<'d> {
        fn read_ready(&mut self) -> Result<bool, Self::Error> {
            self.read_ready()
        }
    }

    impl<'d> embedded_io_async::ReadReady for BufferedUarteRx<'d> {
        fn read_ready(&mut self) -> Result<bool, Self::Error> {
            self.read_ready()
        }
    }

    impl<'d> embedded_io_async::BufRead for BufferedUarte<'d> {
        async fn fill_buf(&mut self) -> Result<&[u8], Self::Error> {
            self.fill_buf().await
        }

        fn consume(&mut self, amt: usize) {
            self.consume(amt)
        }
    }

    impl<'d> embedded_io_async::BufRead for BufferedUarteRx<'d> {
        async fn fill_buf(&mut self) -> Result<&[u8], Self::Error> {
            self.fill_buf().await
        }

        fn consume(&mut self, amt: usize) {
            self.consume(amt)
        }
    }

    impl<'d> embedded_io_async::Write for BufferedUarte<'d> {
        async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
            self.write(buf).await
        }

        async fn flush(&mut self) -> Result<(), Self::Error> {
            self.flush().await
        }
    }

    impl<'d> embedded_io_async::Write for BufferedUarteTx<'d> {
        async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
            self.write(buf).await
        }

        async fn flush(&mut self) -> Result<(), Self::Error> {
            self.flush().await
        }
    }
}
