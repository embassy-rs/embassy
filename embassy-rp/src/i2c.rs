#![cfg_attr(feature = "defmt", allow(deprecated))] // Suppress warnings for defmt::Format using Error::AddressReserved

//! I2C driver.
use core::future;
use core::marker::PhantomData;
use core::mem::DropGuard;
use core::task::Poll;

use embassy_hal_internal::{Peri, PeripheralType};
use embassy_sync::waitqueue::AtomicWaker;
use embassy_time::{Duration, Instant, Timer};
pub use embedded_hal_1::i2c::Operation;
use pac::i2c;

use crate::gpio::{Flex, SIO_FUNCSEL};
use crate::interrupt::Interrupt;
use crate::interrupt::typelevel::{Binding, Interrupt as _};
use crate::mode::{Async, Blocking, Mode};
use crate::time::Hertz;
use crate::{interrupt, pac, peripherals};

/// I2C error abort reason
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AbortReason {
    /// A bus operation was not acknowledged, e.g. due to the addressed device
    /// not being available on the bus or the device not being ready to process
    /// requests at the moment
    NoAcknowledge,
    /// The arbitration was lost, e.g. electrical problems with the clock signal
    ArbitrationLoss,
    /// Transmit ended with data still in fifo
    TxNotEmpty(u16),
    /// Other reason.
    Other(u32),
}

/// I2C error
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub enum Error {
    /// I2C abort with error
    Abort(AbortReason),
    /// User passed in a read buffer that was 0 length
    InvalidReadBufferLength,
    /// User passed in a write buffer that was 0 length
    InvalidWriteBufferLength,
    /// Target i2c address is out of range
    AddressOutOfRange(u16),
    /// SDA is being held low
    SDAHeldLow,
    /// SCL is being held low
    SCLHeldLow,
    /// Target i2c address is reserved
    #[deprecated = "embassy_rp no longer prevents accesses to reserved addresses."]
    AddressReserved(u16),
    /// Operation timed out
    Timeout,
}

/// I2C Config error
#[derive(Debug, PartialEq, Eq, Copy, Clone)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub enum ConfigError {
    /// Max i2c speed is 1MHz
    FrequencyTooHigh,
    /// The sys clock is too slow to support given frequency
    ClockTooSlow,
    /// The sys clock is too fast to support given frequency
    ClockTooFast,
}

/// I2C target address.
///
/// Use [`Address::SevenBit`] for the usual 7-bit addressing, and [`Address::TenBit`] for
/// devices using the 10-bit addressing extension. A bare `u8` converts to a 7-bit address,
/// a bare `u16` to a 10-bit one.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Address {
    /// 7-bit address.
    SevenBit(u8),
    /// 10-bit address.
    TenBit(u16),
}

impl Address {
    fn is_ten_bit(self) -> bool {
        matches!(self, Self::TenBit(_))
    }

    fn value(self) -> u16 {
        match self {
            Self::SevenBit(a) => a as u16,
            Self::TenBit(a) => a,
        }
    }

    fn check(self) -> Result<(), Error> {
        let max = match self {
            Self::SevenBit(_) => 0x7f,
            Self::TenBit(_) => 0x3ff,
        };
        if self.value() > max {
            return Err(Error::AddressOutOfRange(self.value()));
        }
        Ok(())
    }
}

impl From<u8> for Address {
    fn from(addr: u8) -> Self {
        Self::SevenBit(addr)
    }
}

impl From<u16> for Address {
    fn from(addr: u16) -> Self {
        Self::TenBit(addr)
    }
}

/// I2C config.
#[non_exhaustive]
#[derive(Copy, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Config {
    /// Frequency.
    pub frequency: Hertz,
    /// Enable internal pullup on SDA.
    ///
    /// Using external pullup resistors is recommended for I2C. If you do
    /// have external pullups you should not enable this.
    pub sda_pullup: bool,
    /// Enable internal pullup on SCL.
    ///
    /// Using external pullup resistors is recommended for I2C. If you do
    /// have external pullups you should not enable this.
    pub scl_pullup: bool,
    /// Timeout for I2C operations.
    pub timeout: Duration,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            frequency: Hertz(100_000),
            sda_pullup: true,
            scl_pullup: true,
            timeout: Duration::from_millis(1000),
        }
    }
}
/// Reject empty operations up front: one partway through would leave the bus held with no STOP.
fn check_operations(operations: &[Operation<'_>]) -> Result<(), Error> {
    check_lens(operations.iter().map(|op| match op {
        Operation::Read(buf) => (true, buf.len()),
        Operation::Write(buf) => (false, buf.len()),
    }))
}

fn check_lens(lens: impl Iterator<Item = (bool, usize)>) -> Result<(), Error> {
    for (is_read, len) in lens {
        if len == 0 {
            return Err(if is_read {
                Error::InvalidReadBufferLength
            } else {
                Error::InvalidWriteBufferLength
            });
        }
    }
    Ok(())
}

#[derive(Copy, Clone)]
struct Timeout {
    deadline: Instant,
}

impl Timeout {
    #[inline]
    fn new(duration: Duration) -> Self {
        Self {
            deadline: Instant::now() + duration,
        }
    }

    #[inline]
    fn expired(self) -> bool {
        Instant::now() > self.deadline
    }
}

/// Size of I2C FIFO.
pub const FIFO_SIZE: u8 = 16;

/// I2C driver.
pub struct I2c<'d, M: Mode> {
    info: &'static Info,
    phantom: PhantomData<(&'d mut (), M)>,
    sda: Flex<'d>,
    scl: Flex<'d>,
    timeout: Duration,
}

impl<M: Mode> core::fmt::Debug for I2c<'_, M> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("I2c")
            .field("phantom", &self.phantom)
            .finish_non_exhaustive()
    }
}

impl<'d> I2c<'d, Blocking> {
    /// Create a new driver instance in blocking mode.
    pub fn new_blocking<T: Instance>(
        _peri: Peri<'d, T>,
        scl: Peri<'d, impl SclPin<T>>,
        sda: Peri<'d, impl SdaPin<T>>,
        config: Config,
    ) -> Self {
        Self::new_inner(
            T::info(),
            Flex::new_unconfigured(scl),
            Flex::new_unconfigured(sda),
            config,
        )
    }
}

async fn with_timeout(timeout: Duration, f: impl future::Future<Output = Result<(), Error>>) -> Result<(), Error> {
    embassy_time::with_timeout(timeout, f)
        .await
        .unwrap_or(Err(Error::Timeout))
}

impl<'d> I2c<'d, Async> {
    /// Create a new driver instance in async mode.
    pub fn new<T: Instance>(
        _peri: Peri<'d, T>,
        scl: Peri<'d, impl SclPin<T>>,
        sda: Peri<'d, impl SdaPin<T>>,
        _irq: impl Binding<T::Interrupt, InterruptHandler<T>>,
        config: Config,
    ) -> Self {
        let info = T::info();
        let i2c = Self::new_inner(info, Flex::new_unconfigured(scl), Flex::new_unconfigured(sda), config);

        let r = info.regs;

        // mask everything initially
        r.ic_intr_mask().write_value(i2c::regs::IcIntrMask(0));
        T::Interrupt::unpend();
        unsafe { T::Interrupt::enable() };

        i2c
    }

    /// Calls `f` to check if we are ready or not.
    /// If not, `g` is called once(to eg enable the required interrupts).
    /// The waker will always be registered prior to calling `f`.
    async fn wait_on<F, U, G>(&mut self, mut f: F, mut g: G) -> U
    where
        F: FnMut(&mut Self) -> Poll<U>,
        G: FnMut(&mut Self),
    {
        future::poll_fn(|cx| {
            // Register prior to checking the condition
            self.info.waker.register(cx.waker());
            let r = f(self);

            if r.is_pending() {
                g(self);
            }
            r
        })
        .await
    }

    async fn read_async_internal(&mut self, buffer: &mut [u8], restart: bool, send_stop: bool) -> Result<(), Error> {
        with_timeout(self.timeout, self.read_async_inner(buffer, restart, send_stop)).await
    }

    async fn read_async_inner(&mut self, buffer: &mut [u8], restart: bool, send_stop: bool) -> Result<(), Error> {
        if buffer.is_empty() {
            return Err(Error::InvalidReadBufferLength);
        }

        let p = self.info.regs;

        let mut remaining = buffer.len();
        let mut remaining_queue = buffer.len();

        let mut abort_reason = Ok(());

        // Cancel-safety
        let on_drop = DropGuard::new((), |()| {
            // Abort
            p.ic_enable().write(|w| {
                w.set_abort(true);
                w.set_enable(true);
            });
        });

        while remaining > 0 {
            // Waggle SCK - basically the same as write
            let tx_fifo_space = self.tx_fifo_capacity();
            let mut batch = 0;

            debug_assert!(remaining_queue > 0);

            for _ in 0..remaining_queue.min(tx_fifo_space as usize) {
                remaining_queue -= 1;
                let last = remaining_queue == 0;
                batch += 1;

                p.ic_data_cmd().write(|w| {
                    w.set_restart(restart && remaining_queue == buffer.len() - 1);
                    w.set_stop(last && send_stop);
                    w.set_cmd(true);
                });
            }

            // We've either run out of txfifo or just plain finished setting up
            // the clocks for the message - either way we need to wait for rx
            // data.

            debug_assert!(batch > 0);
            let res = self
                .wait_on(
                    |me| {
                        let rxfifo = me.rx_fifo_len();
                        if let Err(abort_reason) = me.read_and_clear_abort_reason() {
                            Poll::Ready(Err(abort_reason))
                        } else if rxfifo >= batch {
                            Poll::Ready(Ok(rxfifo))
                        } else {
                            Poll::Pending
                        }
                    },
                    |_me| {
                        // Set the read threshold to the number of bytes we're
                        // expecting so we don't get spurious interrupts.
                        p.ic_rx_tl().write(|w| w.set_rx_tl(batch - 1));

                        p.ic_intr_mask().modify(|w| {
                            w.set_m_rx_full(true);
                            w.set_m_tx_abrt(true);
                        });
                    },
                )
                .await;

            match res {
                Err(reason) => {
                    abort_reason = Err(reason);
                    break;
                }
                Ok(rxfifo) => {
                    // Fetch things from rx fifo. We're assuming we're the only
                    // rxfifo reader, so nothing else can take things from it.
                    let rxbytes = (rxfifo as usize).min(remaining);
                    let received = buffer.len() - remaining;
                    for b in &mut buffer[received..received + rxbytes] {
                        *b = p.ic_data_cmd().read().dat();
                    }
                    remaining -= rxbytes;
                }
            };
        }

        let res = self.wait_stop_det(abort_reason, send_stop).await;
        DropGuard::dismiss(on_drop);
        res
    }

    async fn write_async_internal(
        &mut self,
        bytes: impl IntoIterator<Item = u8>,
        send_stop: bool,
    ) -> Result<(), Error> {
        with_timeout(self.timeout, self.write_async_inner(bytes, send_stop)).await
    }

    async fn write_async_inner(&mut self, bytes: impl IntoIterator<Item = u8>, send_stop: bool) -> Result<(), Error> {
        let p = self.info.regs;

        let mut bytes = bytes.into_iter().peekable();
        if bytes.peek().is_none() {
            return Err(Error::InvalidWriteBufferLength);
        }

        // Cancel-safety
        let on_drop = DropGuard::new((), |()| {
            // Abort
            p.ic_enable().write(|w| {
                w.set_abort(true);
                w.set_enable(true);
            });
        });

        let res = 'xmit: loop {
            let tx_fifo_space = self.tx_fifo_capacity();

            for _ in 0..tx_fifo_space {
                if let Some(byte) = bytes.next() {
                    let last = bytes.peek().is_none();

                    p.ic_data_cmd().write(|w| {
                        w.set_stop(last && send_stop);
                        w.set_cmd(false);
                        w.set_dat(byte);
                    });
                } else {
                    break 'xmit Ok(());
                }
            }

            let res = self
                .wait_on(
                    |me| {
                        if let abort_reason @ Err(_) = me.read_and_clear_abort_reason() {
                            Poll::Ready(abort_reason)
                        } else if !me.tx_fifo_full() {
                            // resume if there's any space free in the tx fifo
                            Poll::Ready(Ok(()))
                        } else {
                            Poll::Pending
                        }
                    },
                    |_me| {
                        // Set tx "free" threshold a little high so that we get
                        // woken before the fifo completely drains to minimize
                        // transfer stalls.
                        p.ic_tx_tl().write(|w| w.set_tx_tl(1));

                        p.ic_intr_mask().modify(|w| {
                            w.set_m_tx_empty(true);
                            w.set_m_tx_abrt(true);
                        })
                    },
                )
                .await;
            if res.is_err() {
                break res;
            }
        };

        let res = self.wait_stop_det(res, send_stop).await;
        DropGuard::dismiss(on_drop);
        res
    }

    /// Helper to wait for a stop bit, for both tx and rx. If we had an abort,
    /// then we'll get a hardware-generated stop, otherwise wait for a stop if
    /// we're expecting it.
    ///
    /// Also handles an abort which arises while processing the tx fifo.
    async fn wait_stop_det(&mut self, had_abort: Result<(), Error>, do_stop: bool) -> Result<(), Error> {
        if had_abort.is_err() || do_stop {
            let p = self.info.regs;

            let had_abort2 = self
                .wait_on(
                    |me| {
                        // We could see an abort while processing fifo backlog,
                        // so handle it here.
                        let abort = me.read_and_clear_abort_reason();
                        if had_abort.is_ok() && abort.is_err() {
                            Poll::Ready(abort)
                        } else if p.ic_raw_intr_stat().read().stop_det() {
                            Poll::Ready(Ok(()))
                        } else {
                            Poll::Pending
                        }
                    },
                    |_me| {
                        p.ic_intr_mask().modify(|w| {
                            w.set_m_stop_det(true);
                            w.set_m_tx_abrt(true);
                        });
                    },
                )
                .await;
            p.ic_clr_stop_det().read();

            had_abort.and(had_abort2)
        } else {
            had_abort
        }
    }

    /// Read from address into buffer.
    pub async fn read(&mut self, address: impl Into<Address>, read: &mut [u8]) -> Result<(), Error> {
        self.setup_with_recovery(address.into()).await?;
        self.read_async_internal(read, true, true).await
    }

    /// Write to address from buffer.
    pub async fn write(&mut self, address: impl Into<Address>, write: &[u8]) -> Result<(), Error> {
        self.setup_with_recovery(address.into()).await?;
        self.write_async_internal(write.iter().copied(), true).await
    }

    /// Write to address from bytes and read from address into buffer.
    pub async fn write_read(
        &mut self,
        address: impl Into<Address>,
        write: &[u8],
        read: &mut [u8],
    ) -> Result<(), Error> {
        self.setup_with_recovery(address.into()).await?;
        self.write_async_internal(write.iter().copied(), false).await?;
        self.read_async_internal(read, true, true).await
    }

    /// Execute a sequence of operations as a single I2C transaction.
    pub async fn transaction(
        &mut self,
        address: impl Into<Address>,
        operations: &mut [Operation<'_>],
    ) -> Result<(), Error> {
        if operations.is_empty() {
            return Ok(());
        }
        check_operations(operations)?;

        self.setup_with_recovery(address.into()).await?;

        let mut iterator = operations.iter_mut();
        while let Some(op) = iterator.next() {
            let last = iterator.len() == 0;
            match op {
                Operation::Read(buffer) => self.read_async_internal(buffer, false, last).await?,
                Operation::Write(buffer) => self.write_async_internal(buffer.iter().copied(), last).await?,
            }
        }
        Ok(())
    }
}

/// Interrupt handler.
pub struct InterruptHandler<T: Instance> {
    _uart: PhantomData<T>,
}

impl<T: Instance> interrupt::typelevel::Handler<T::Interrupt> for InterruptHandler<T> {
    // Mask interrupts and wake any task waiting for this interrupt
    unsafe fn on_interrupt() {
        let info = T::info();
        let i2c = info.regs;
        i2c.ic_intr_mask().write_value(pac::i2c::regs::IcIntrMask::default());

        info.waker.wake();
    }
}

/// I2C function select.
const I2C_FUNCSEL: u8 = 3;

pub(crate) fn set_up_i2c_pin(pin: &mut Flex<'_>, pullup: bool) {
    pin.write_pad(|w| {
        w.set_schmitt(true);
        w.set_slewfast(false);
        w.set_ie(true);
        w.set_od(false);
        w.set_pue(pullup);
        w.set_pde(false);
    });
    pin.set_function(I2C_FUNCSEL);
}

impl<'d, M: Mode> I2c<'d, M> {
    fn new_inner(info: &'static Info, mut scl: Flex<'d>, mut sda: Flex<'d>, config: Config) -> Self {
        let reset = (info.reset)();
        crate::reset::reset(reset);
        crate::reset::unreset_wait(reset);

        // Configure SCL & SDA pins
        set_up_i2c_pin(&mut scl, config.scl_pullup);
        set_up_i2c_pin(&mut sda, config.sda_pullup);

        let mut me = Self {
            info,
            phantom: PhantomData,
            scl,
            sda,
            timeout: config.timeout,
        };

        if let Err(e) = me.set_config_inner(&config) {
            panic!("Error configuring i2c: {:?}", e);
        }

        me
    }

    fn set_config_inner(&mut self, config: &Config) -> Result<(), ConfigError> {
        if config.frequency.0 > 1_000_000 {
            return Err(ConfigError::FrequencyTooHigh);
        }

        self.timeout = config.timeout;

        let p = self.info.regs;

        p.ic_enable().write(|w| w.set_enable(false));
        self.wait_ic_en_clear();

        // Configure baudrate

        // There are some subtleties to I2C timing which we are completely
        // ignoring here See:
        // https://github.com/raspberrypi/pico-sdk/blob/bfcbefafc5d2a210551a4d9d80b4303d4ae0adf7/src/rp2_common/hardware_i2c/i2c.c#L69
        let clk_base = crate::clocks::clk_peri_freq();

        let period = (clk_base + config.frequency.0 / 2) / config.frequency.0;
        let lcnt = period * 3 / 5; // spend 3/5 (60%) of the period low
        let hcnt = period - lcnt; // and 2/5 (40%) of the period high

        // Check for out-of-range divisors:
        if hcnt > 0xffff || lcnt > 0xffff {
            return Err(ConfigError::ClockTooFast);
        }
        if hcnt < 8 || lcnt < 8 {
            return Err(ConfigError::ClockTooSlow);
        }

        // Per I2C-bus specification a device in standard or fast mode must
        // internally provide a hold time of at least 300ns for the SDA
        // signal to bridge the undefined region of the falling edge of SCL.
        // A smaller hold time of 120ns is used for fast mode plus.
        let sda_tx_hold_count = if config.frequency.0 < 1_000_000 {
            // sda_tx_hold_count = clk_base [cycles/s] * 300ns * (1s /
            // 1e9ns) Reduce 300/1e9 to 3/1e7 to avoid numbers that don't
            // fit in uint. Add 1 to avoid division truncation.
            ((clk_base * 3) / 10_000_000) + 1
        } else {
            // fast mode plus requires a clk_base > 32MHz
            if clk_base <= 32_000_000 {
                return Err(ConfigError::ClockTooSlow);
            }

            // sda_tx_hold_count = clk_base [cycles/s] * 120ns * (1s /
            // 1e9ns) Reduce 120/1e9 to 3/25e6 to avoid numbers that don't
            // fit in uint. Add 1 to avoid division truncation.
            ((clk_base * 3) / 25_000_000) + 1
        };

        if sda_tx_hold_count > lcnt - 2 {
            return Err(ConfigError::ClockTooSlow);
        }

        p.ic_fs_scl_hcnt().write(|w| w.set_ic_fs_scl_hcnt(hcnt as u16));
        p.ic_fs_scl_lcnt().write(|w| w.set_ic_fs_scl_lcnt(lcnt as u16));
        p.ic_fs_spklen()
            .write(|w| w.set_ic_fs_spklen(if lcnt < 16 { 1 } else { (lcnt / 16) as u8 }));
        p.ic_sda_hold()
            .modify(|w| w.set_ic_sda_tx_hold(sda_tx_hold_count as u16));

        p.ic_enable().write(|w| w.set_enable(true));

        Ok(())
    }

    fn is_scl_low(&self) -> bool {
        self.scl.is_low()
    }

    fn is_sda_low(&self) -> bool {
        self.sda.is_low()
    }

    fn setup(&mut self, addr: Address, ignore_lockup: bool) -> Result<(), Error> {
        addr.check()?;

        let ten_bit = addr.is_ten_bit();

        let p = self.info.regs;
        p.ic_enable().write(|w| w.set_enable(false));

        // IC_TAR and IC_CON only change while disabled; a timed out transfer may still be shutting down.
        if !self.wait_ic_en_clear() {
            return Err(Error::Timeout);
        }
        // Discard the abort a cancelled or timed out transfer latched while shutting down.
        self.read_and_clear_abort_reason().ok();

        if !ignore_lockup {
            if self.is_sda_low() {
                return Err(Error::SDAHeldLow);
            }
            if self.is_scl_low() {
                return Err(Error::SCLHeldLow);
            }
        }

        p.ic_con().modify(|w| w.set_ic_10bitaddr_master(ten_bit));
        p.ic_tar().write(|w| w.set_ic_tar(addr.value()));
        p.ic_enable().write(|w| w.set_enable(true));
        Ok(())
    }

    /// calc time to tx one byte (9 SCL periods).
    fn byte_time(&self) -> Duration {
        let p = self.info.regs;
        let period = u64::from(p.ic_fs_scl_hcnt().read().ic_fs_scl_hcnt())
            + u64::from(p.ic_fs_scl_lcnt().read().ic_fs_scl_lcnt());
        Duration::from_micros(9 * period * 1_000_000 / u64::from(crate::clocks::clk_peri_freq()))
    }

    fn settle_timeout(&self) -> Timeout {
        Timeout::new(self.byte_time() * 2)
    }

    fn wait_ic_en_clear(&self) -> bool {
        let timeout = self.settle_timeout();
        while self.info.regs.ic_enable_status().read().ic_en() {
            if timeout.expired() {
                return false;
            }
        }
        true
    }

    /// Check deadline and abort/release bus on timeout.
    fn check_timeout(&mut self, timeout: Timeout) -> Result<(), Error> {
        if !timeout.expired() {
            return Ok(());
        }

        // timed out, abort and release bus.
        let p = self.info.regs;
        p.ic_enable().write(|w| {
            w.set_abort(true);
            w.set_enable(true);
        });
        // wait for abort to take effect.
        let settle = self.settle_timeout();
        while p.ic_enable().read().abort() && !settle.expired() {}
        // disable.
        p.ic_enable().write(|w| w.set_enable(false));
        // wait for disable to take effect.
        self.wait_ic_en_clear();
        self.read_and_clear_abort_reason().ok();
        Err(Error::Timeout)
    }

    /// Disable the controller and wait until it releases the bus
    async fn wait_disabled(&self) -> Result<(), Error> {
        let p = self.info.regs;

        // A cancelled transfer can outlast the disable timeout.
        if p.ic_enable().read().abort() {
            let timeout = Timeout::new(self.timeout);
            while p.ic_enable().read().abort() {
                if timeout.expired() {
                    return Err(Error::Timeout);
                }
                Timer::after_micros(10).await;
            }
        }

        p.ic_enable().write(|w| w.set_enable(false));

        // One byte (9 SCL periods) may still be in flight, plus a stretched clock.
        let timeout = self.settle_timeout();
        while p.ic_enable_status().read().ic_en() {
            // A slave stretching the clock may still timeout.
            if timeout.expired() {
                return Err(Error::Timeout);
            }
            Timer::after_micros(10).await;
        }
        Ok(())
    }

    async fn setup_with_recovery(&mut self, addr: Address) -> Result<(), Error> {
        // wait for bus to be released.
        self.wait_disabled().await?;
        let setup_result = self.setup(addr, false);
        if setup_result == Err(Error::SDAHeldLow) {
            #[cfg(feature = "defmt")]
            defmt::warn!("SDA held low, attempting recovery");
            // Cancel safety. The closure can't borrow the `Flex`es while the code below uses them,
            // so it works on the pin numbers.
            let (scl, sda) = (self.scl.pin_number(), self.sda.pin_number());
            let on_drop = DropGuard::new((), move |()| {
                // Set back to i2c mode
                scl.gpio().ctrl().modify(|w| w.set_funcsel(I2C_FUNCSEL));
                sda.gpio().ctrl().modify(|w| w.set_funcsel(I2C_FUNCSEL));
            });

            // Set low and flip between input for high and output for low
            self.scl.set_low();
            self.sda.set_low();
            self.scl.set_as_input(); // High
            self.sda.set_as_input(); // High
            // Switch to sio mode
            self.scl.set_function(SIO_FUNCSEL);
            self.sda.set_function(SIO_FUNCSEL);
            // Attempt automatic recovery
            for _ in 0..9 {
                self.scl.set_as_output(); // Low
                Timer::after_micros(5).await;
                self.scl.set_as_input(); // High
                Timer::after_micros(5).await;
                if !self.is_sda_low() {
                    // Recovery successful
                    #[cfg(feature = "defmt")]
                    defmt::warn!("SDA recovered");
                    break;
                }
            }
            if !self.is_sda_low() {
                // Send a stop
                self.sda.set_as_output(); // Low
                Timer::after_micros(5).await;
                self.sda.set_as_input(); // High
                Timer::after_micros(5).await;
            }
            // Reset gpio config
            drop(on_drop);

            self.read_and_clear_abort_reason().ok();
            self.setup(addr, false)
        } else {
            setup_result
        }
    }

    #[inline]
    fn tx_fifo_full(&self) -> bool {
        self.tx_fifo_capacity() == 0
    }

    #[inline]
    fn tx_fifo_capacity(&self) -> u8 {
        let p = self.info.regs;
        FIFO_SIZE - p.ic_txflr().read().txflr()
    }

    #[inline]
    fn rx_fifo_len(&self) -> u8 {
        let p = self.info.regs;
        p.ic_rxflr().read().rxflr()
    }

    fn read_and_clear_abort_reason(&mut self) -> Result<(), Error> {
        let p = self.info.regs;
        let abort_reason = p.ic_tx_abrt_source().read();
        if abort_reason.0 != 0 {
            // Note clearing the abort flag also clears the reason, and this
            // instance of flag is clear-on-read! Note also the
            // IC_CLR_TX_ABRT register always reads as 0.
            p.ic_clr_tx_abrt().read();

            let reason = if abort_reason.abrt_7b_addr_noack()
                | abort_reason.abrt_10addr1_noack()
                | abort_reason.abrt_10addr2_noack()
            {
                AbortReason::NoAcknowledge
            } else if abort_reason.arb_lost() {
                AbortReason::ArbitrationLoss
            } else {
                AbortReason::Other(abort_reason.0)
            };

            Err(Error::Abort(reason))
        } else {
            Ok(())
        }
    }

    fn read_blocking_internal(&mut self, read: &mut [u8], restart: bool, send_stop: bool) -> Result<(), Error> {
        let timeout = Timeout::new(self.timeout);

        if read.is_empty() {
            return Err(Error::InvalidReadBufferLength);
        }

        let p = self.info.regs;
        let lastindex = read.len() - 1;
        for (i, byte) in read.iter_mut().enumerate() {
            let first = i == 0;
            let last = i == lastindex;

            // wait until there is space in the FIFO to write the next byte
            while self.tx_fifo_full() {
                self.check_timeout(timeout)?;
            }

            p.ic_data_cmd().write(|w| {
                w.set_restart(restart && first);
                w.set_stop(send_stop && last);

                w.set_cmd(true);
            });

            while self.rx_fifo_len() == 0 {
                self.check_timeout(timeout)?;
                self.read_and_clear_abort_reason()?;
            }

            *byte = p.ic_data_cmd().read().dat();
        }

        Ok(())
    }

    fn write_blocking_internal(&mut self, write: &[u8], send_stop: bool) -> Result<(), Error> {
        let timeout = Timeout::new(self.timeout);

        if write.is_empty() {
            return Err(Error::InvalidWriteBufferLength);
        }

        let p = self.info.regs;

        for (i, byte) in write.iter().enumerate() {
            let last = i == write.len() - 1;

            p.ic_data_cmd().write(|w| {
                w.set_stop(send_stop && last);
                w.set_dat(*byte);
            });

            // Wait until the transmission of the address/data from the
            // internal shift register has completed. For this to function
            // correctly, the TX_EMPTY_CTRL flag in IC_CON must be set. The
            // TX_EMPTY_CTRL flag was set in i2c_init.
            while !p.ic_raw_intr_stat().read().tx_empty() {
                self.check_timeout(timeout)?;
            }

            let mut abort_reason = self.read_and_clear_abort_reason();

            if abort_reason.is_err() || (send_stop && last) {
                // If the transaction was aborted or if it completed
                // successfully wait until the STOP condition has occurred.

                while !p.ic_raw_intr_stat().read().stop_det() {
                    self.check_timeout(timeout)?;
                }

                p.ic_clr_stop_det().read();

                // Recheck abort, may be triggered while waiting.
                if abort_reason.is_ok() {
                    abort_reason = self.read_and_clear_abort_reason();
                }
            }

            // Note the hardware issues a STOP automatically on an abort
            // condition. Note also the hardware clears RX FIFO as well as
            // TX on abort, because we set hwparam
            // IC_AVOID_RX_FIFO_FLUSH_ON_TX_ABRT to 0.
            abort_reason?;
        }
        Ok(())
    }

    // =========================
    // Blocking public API
    // =========================

    /// Read from address into buffer blocking caller until done.
    pub fn blocking_read(&mut self, address: impl Into<Address>, read: &mut [u8]) -> Result<(), Error> {
        self.setup(address.into(), true)?;
        self.read_blocking_internal(read, true, true)
        // Automatic Stop
    }

    /// Write to address from buffer blocking caller until done.
    pub fn blocking_write(&mut self, address: impl Into<Address>, write: &[u8]) -> Result<(), Error> {
        self.setup(address.into(), true)?;
        self.write_blocking_internal(write, true)
    }

    /// Write to address from bytes and read from address into buffer blocking caller until done.
    pub fn blocking_write_read(
        &mut self,
        address: impl Into<Address>,
        write: &[u8],
        read: &mut [u8],
    ) -> Result<(), Error> {
        self.setup(address.into(), true)?;
        self.write_blocking_internal(write, false)?;
        self.read_blocking_internal(read, true, true)
        // Automatic Stop
    }

    /// Execute a sequence of operations as a single I2C transaction, blocking caller until done.
    pub fn blocking_transaction(
        &mut self,
        address: impl Into<Address>,
        operations: &mut [Operation<'_>],
    ) -> Result<(), Error> {
        if operations.is_empty() {
            return Ok(());
        }
        check_operations(operations)?;

        self.setup(address.into(), false)?;
        for i in 0..operations.len() {
            let last = i == operations.len() - 1;
            match &mut operations[i] {
                Operation::Read(buf) => self.read_blocking_internal(buf, false, last)?,
                Operation::Write(buf) => self.write_blocking_internal(buf, last)?,
            }
        }
        Ok(())
    }
}

impl<'d, M: Mode> embedded_hal_02::blocking::i2c::Read for I2c<'d, M> {
    type Error = Error;

    fn read(&mut self, address: u8, buffer: &mut [u8]) -> Result<(), Self::Error> {
        self.blocking_read(address, buffer)
    }
}

impl<'d, M: Mode> embedded_hal_02::blocking::i2c::Write for I2c<'d, M> {
    type Error = Error;

    fn write(&mut self, address: u8, bytes: &[u8]) -> Result<(), Self::Error> {
        self.blocking_write(address, bytes)
    }
}

impl<'d, M: Mode> embedded_hal_02::blocking::i2c::WriteRead for I2c<'d, M> {
    type Error = Error;

    fn write_read(&mut self, address: u8, bytes: &[u8], buffer: &mut [u8]) -> Result<(), Self::Error> {
        self.blocking_write_read(address, bytes, buffer)
    }
}

impl<'d, M: Mode> embedded_hal_02::blocking::i2c::Transactional for I2c<'d, M> {
    type Error = Error;

    fn exec(
        &mut self,
        address: u8,
        operations: &mut [embedded_hal_02::blocking::i2c::Operation<'_>],
    ) -> Result<(), Self::Error> {
        use embedded_hal_02::blocking::i2c::Operation as Op;
        check_lens(operations.iter().map(|op| match op {
            Op::Read(buf) => (true, buf.len()),
            Op::Write(buf) => (false, buf.len()),
        }))?;

        self.setup(address.into(), false)?;
        for i in 0..operations.len() {
            let last = i == operations.len() - 1;
            match &mut operations[i] {
                embedded_hal_02::blocking::i2c::Operation::Read(buf) => {
                    self.read_blocking_internal(buf, false, last)?
                }
                embedded_hal_02::blocking::i2c::Operation::Write(buf) => self.write_blocking_internal(buf, last)?,
            }
        }
        Ok(())
    }
}

impl embedded_hal_1::i2c::Error for Error {
    fn kind(&self) -> embedded_hal_1::i2c::ErrorKind {
        match *self {
            Self::Abort(AbortReason::ArbitrationLoss) => embedded_hal_1::i2c::ErrorKind::ArbitrationLoss,
            Self::Abort(AbortReason::NoAcknowledge) => {
                embedded_hal_1::i2c::ErrorKind::NoAcknowledge(embedded_hal_1::i2c::NoAcknowledgeSource::Address)
            }
            Self::Abort(AbortReason::TxNotEmpty(_)) => embedded_hal_1::i2c::ErrorKind::Other,
            Self::Abort(AbortReason::Other(_)) => embedded_hal_1::i2c::ErrorKind::Other,
            Self::InvalidReadBufferLength => embedded_hal_1::i2c::ErrorKind::Other,
            Self::InvalidWriteBufferLength => embedded_hal_1::i2c::ErrorKind::Other,
            Self::AddressOutOfRange(_) => embedded_hal_1::i2c::ErrorKind::Other,
            Self::SDAHeldLow => embedded_hal_1::i2c::ErrorKind::Bus,
            Self::SCLHeldLow => embedded_hal_1::i2c::ErrorKind::Bus,
            #[allow(deprecated)]
            Self::AddressReserved(_) => embedded_hal_1::i2c::ErrorKind::Other,
            Self::Timeout => embedded_hal_1::i2c::ErrorKind::Other,
        }
    }
}

impl<'d, M: Mode> embedded_hal_1::i2c::ErrorType for I2c<'d, M> {
    type Error = Error;
}

impl<'d, M: Mode, A> embedded_hal_1::i2c::I2c<A> for I2c<'d, M>
where
    A: embedded_hal_1::i2c::AddressMode + Into<Address> + 'static,
{
    fn read(&mut self, address: A, read: &mut [u8]) -> Result<(), Self::Error> {
        self.blocking_read(address, read)
    }

    fn write(&mut self, address: A, write: &[u8]) -> Result<(), Self::Error> {
        self.blocking_write(address, write)
    }

    fn write_read(&mut self, address: A, write: &[u8], read: &mut [u8]) -> Result<(), Self::Error> {
        self.blocking_write_read(address, write, read)
    }

    fn transaction(&mut self, address: A, operations: &mut [Operation<'_>]) -> Result<(), Self::Error> {
        self.blocking_transaction(address, operations)
    }
}

impl<'d, A> embedded_hal_async::i2c::I2c<A> for I2c<'d, Async>
where
    A: embedded_hal_async::i2c::AddressMode + Into<Address> + 'static,
{
    async fn read(&mut self, address: A, read: &mut [u8]) -> Result<(), Self::Error> {
        self.read(address, read).await
    }

    async fn write(&mut self, address: A, write: &[u8]) -> Result<(), Self::Error> {
        self.write(address, write).await
    }

    async fn write_read(&mut self, address: A, write: &[u8], read: &mut [u8]) -> Result<(), Self::Error> {
        self.write_read(address, write, read).await
    }

    async fn transaction(&mut self, address: A, operations: &mut [Operation<'_>]) -> Result<(), Self::Error> {
        self.transaction(address, operations).await
    }
}

impl<'d, M: Mode> embassy_embedded_hal::SetConfig for I2c<'d, M> {
    type Config = Config;
    type ConfigError = ConfigError;

    fn set_config(&mut self, config: &Self::Config) -> Result<(), Self::ConfigError> {
        self.set_config_inner(config)
    }
}

pub(crate) trait SealedInstance {
    fn info() -> &'static Info;
}

pub(crate) struct Info {
    pub(crate) regs: pac::i2c::I2c,
    pub(crate) reset: fn() -> pac::resets::regs::Peripherals,
    pub(crate) waker: AtomicWaker,
    pub(crate) interrupt: Interrupt,
}

/// I2C instance.
#[allow(private_bounds)]
pub trait Instance: SealedInstance + PeripheralType {
    /// Interrupt for this peripheral.
    type Interrupt: interrupt::typelevel::Interrupt;
}

macro_rules! impl_instance {
    ($inst:ident, $irq:ident, $reset:ident) => {
        impl SealedInstance for peripherals::$inst {
            fn info() -> &'static Info {
                static INFO: Info = Info {
                    regs: pac::$inst,
                    reset: || {
                        let mut ret = pac::resets::regs::Peripherals::default();
                        ret.$reset(true);
                        ret
                    },
                    waker: AtomicWaker::new(),
                    interrupt: crate::interrupt::typelevel::$irq::IRQ,
                };
                &INFO
            }
        }
        impl Instance for peripherals::$inst {
            type Interrupt = crate::interrupt::typelevel::$irq;
        }
    };
}

impl_instance!(I2C0, I2C0_IRQ, set_i2c0);
impl_instance!(I2C1, I2C1_IRQ, set_i2c1);

/// SDA pin.
pub trait SdaPin<T: Instance>: crate::gpio::Pin {}
/// SCL pin.
pub trait SclPin<T: Instance>: crate::gpio::Pin {}

macro_rules! impl_pin {
    ($pin:ident, $instance:ident, $function:ident) => {
        impl $function<peripherals::$instance> for peripherals::$pin {}
    };
}

impl_pin!(PIN_0, I2C0, SdaPin);
impl_pin!(PIN_1, I2C0, SclPin);
impl_pin!(PIN_2, I2C1, SdaPin);
impl_pin!(PIN_3, I2C1, SclPin);
impl_pin!(PIN_4, I2C0, SdaPin);
impl_pin!(PIN_5, I2C0, SclPin);
impl_pin!(PIN_6, I2C1, SdaPin);
impl_pin!(PIN_7, I2C1, SclPin);
impl_pin!(PIN_8, I2C0, SdaPin);
impl_pin!(PIN_9, I2C0, SclPin);
impl_pin!(PIN_10, I2C1, SdaPin);
impl_pin!(PIN_11, I2C1, SclPin);
impl_pin!(PIN_12, I2C0, SdaPin);
impl_pin!(PIN_13, I2C0, SclPin);
impl_pin!(PIN_14, I2C1, SdaPin);
impl_pin!(PIN_15, I2C1, SclPin);
impl_pin!(PIN_16, I2C0, SdaPin);
impl_pin!(PIN_17, I2C0, SclPin);
impl_pin!(PIN_18, I2C1, SdaPin);
impl_pin!(PIN_19, I2C1, SclPin);
impl_pin!(PIN_20, I2C0, SdaPin);
impl_pin!(PIN_21, I2C0, SclPin);
impl_pin!(PIN_22, I2C1, SdaPin);
impl_pin!(PIN_23, I2C1, SclPin);
impl_pin!(PIN_24, I2C0, SdaPin);
impl_pin!(PIN_25, I2C0, SclPin);
impl_pin!(PIN_26, I2C1, SdaPin);
impl_pin!(PIN_27, I2C1, SclPin);
impl_pin!(PIN_28, I2C0, SdaPin);
impl_pin!(PIN_29, I2C0, SclPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_30, I2C1, SdaPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_31, I2C1, SclPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_32, I2C0, SdaPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_33, I2C0, SclPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_34, I2C1, SdaPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_35, I2C1, SclPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_36, I2C0, SdaPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_37, I2C0, SclPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_38, I2C1, SdaPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_39, I2C1, SclPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_40, I2C0, SdaPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_41, I2C0, SclPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_42, I2C1, SdaPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_43, I2C1, SclPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_44, I2C0, SdaPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_45, I2C0, SclPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_46, I2C1, SdaPin);
#[cfg(feature = "rp235xb")]
impl_pin!(PIN_47, I2C1, SclPin);
