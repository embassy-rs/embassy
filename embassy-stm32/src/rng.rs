//! Random Number Generator (RNG)
#![macro_use]

use core::convert::Infallible;
use core::future::poll_fn;
use core::marker::PhantomData;
use core::task::Poll;

use embassy_hal_internal::PeripheralType;
use embassy_sync::waitqueue::AtomicWaker;

use crate::interrupt::typelevel::Interrupt;
use crate::mode::{Async, Blocking, Mode};
use crate::{Peri, interrupt, pac, peripherals, rcc};

static RNG_WAKER: AtomicWaker = AtomicWaker::new();

/// How many times [`blocking_next_u32`](Rng::blocking_next_u32) resets the RNG to clear a seed or
/// clock error before giving up. A transient error clears on the first reset; an
/// error that never clears (typically a misconfigured RNG clock) is a hard fault
/// the infallible API surfaces by panicking, rather than spinning or recursing.
const MAX_RESET_RETRIES: u32 = 3;

/// How many RNG_SR reads [`recover_seed_error`](Rng::recover_seed_error) waits for each of the
/// 12 pipeline words. The conditioning stage makes 4 words at most every 16 * fAHB / fRNG AHB
/// cycles (RM0433 34.5), and with clock error detection on fRNG > fAHB / 32 (34.7.2), so a
/// word takes at most a few hundred AHB cycles; this only stops a noise source that never
/// recovers from hanging the discard.
#[cfg(all(rng_v1, any(stm32h7, stm32g4, stm32wb)))]
const SEED_ERROR_DISCARD_POLLS: u32 = 1 << 16;

#[cfg(not(rng_v1))]
/// Health-test programming profile used during RNG conditioning reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum HealthTestConfig {
    /// Program the recommended threshold values from the reference manual.
    Recommended,
    /// Keep current HTCR values untouched.
    KeepCurrent,
}

#[cfg(not(rng_v1))]
/// RNG configuration knobs for reset/initialization policy.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RngConfig {
    /// NIST/custom conditioning mode selection.
    pub nistc: pac::rng::vals::Nistc,
    /// RNG clock divider before sampling.
    pub clkdiv: pac::rng::vals::Clkdiv,
    /// RNG configuration 1 profile.
    pub rng_config1: pac::rng::vals::RngConfig1,
    /// RNG configuration 2 profile.
    pub rng_config2: pac::rng::vals::RngConfig2,
    /// RNG configuration 3 profile.
    pub rng_config3: pac::rng::vals::RngConfig3,
    /// Enable clock error detector (CED bit, active-low semantics in HW).
    pub clock_error_detector: bool,
    /// Disable automatic reset on seed error when supported (ARDIS bit).
    #[cfg(any(rng_v3, rng_wba6, rng_v4))]
    pub auto_reset_disable: bool,
    /// Lock RNG configuration after setup.
    pub config_lock: bool,
    /// Health-test threshold programming behavior.
    pub health_test_config: HealthTestConfig,
}

#[cfg(not(rng_v1))]
impl Default for RngConfig {
    fn default() -> Self {
        let rng_config1;
        let rng_config2;
        let rng_config3;
        let clkdiv;

        #[cfg(rng_v4)]
        {
            rng_config1 = pac::rng::vals::RngConfig1::ConfigAC;
            rng_config2 = pac::rng::vals::RngConfig2::Recommended;
            rng_config3 = pac::rng::vals::RngConfig3::Recommended;
            clkdiv = pac::rng::vals::Clkdiv::Div32;
        }

        #[cfg(not(rng_v4))]
        {
            rng_config1 = pac::rng::vals::RngConfig1::ConfigA;
            rng_config2 = pac::rng::vals::RngConfig2::ConfigAB;
            rng_config3 = pac::rng::vals::RngConfig3::ConfigA;
            clkdiv = pac::rng::vals::Clkdiv::NoDiv;
        }

        Self {
            nistc: pac::rng::vals::Nistc::Custom,
            clkdiv,
            rng_config1,
            rng_config2,
            rng_config3,
            clock_error_detector: true,
            #[cfg(any(rng_v3, rng_wba6, rng_v4))]
            auto_reset_disable: false,
            config_lock: false,
            health_test_config: HealthTestConfig::Recommended,
        }
    }
}

/// WBA-specific health test configuration values for RNG
#[derive(Clone, Copy)]
#[allow(dead_code)]
enum Htcfg {
    /// WBA-specific health test configuration (0x0000AAC7)
    /// Corresponds to configuration A, B, and C thresholds as recommended in the reference manual
    WbaRecommended = 0x0000_AAC7,
}

impl Htcfg {
    /// Convert to the raw u32 value for register access
    #[allow(dead_code)]
    fn value(self) -> u32 {
        self as u32
    }
}

/// RNG error
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Error {
    /// Seed error.
    SeedError,
    /// Clock error. Double-check the RCC configuration,
    /// see the Reference Manual for details on restrictions
    /// on RNG clocks.
    ClockError,
}

/// RNG interrupt handler.
pub struct InterruptHandler<T: Instance> {
    _marker: PhantomData<T>,
}

impl<T: Instance> interrupt::typelevel::Handler<T::Interrupt> for InterruptHandler<T> {
    unsafe fn on_interrupt() {
        let bits = T::regs().sr().read();
        if bits.drdy() || bits.seis() || bits.ceis() {
            T::regs().cr().modify(|reg| reg.set_ie(false));
            RNG_WAKER.wake();
        }
    }
}

/// RNG driver.
pub struct Rng<'d, M: Mode> {
    info: &'static Info,
    /// Whether this handle enabled the RCC clock with a Stop blocker and must
    /// release it on drop.
    ///
    /// The `embassy-crypto-rng` shared driver enables the clock without a
    /// blocker, so an idle RNG does not keep the chip out of Stop2.
    stop_blocker: bool,
    _phantom: PhantomData<(&'d mut (), M)>,
}

impl<'d> Rng<'d, Async> {
    /// Create a new RNG driver.
    pub fn new<T: Instance>(
        inner: Peri<'d, T>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
    ) -> Self {
        T::Interrupt::unpend();
        unsafe { T::Interrupt::enable() };

        #[cfg(rng_v1)]
        {
            Self::new_inner(inner)
        }
        #[cfg(not(rng_v1))]
        {
            Self::new_inner(inner, RngConfig::default())
        }
    }

    #[cfg(not(rng_v1))]
    /// Create a new RNG driver with explicit configuration policy.
    pub fn new_with_config<T: Instance>(
        inner: Peri<'d, T>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        config: RngConfig,
    ) -> Self {
        T::Interrupt::unpend();
        unsafe { T::Interrupt::enable() };

        Self::new_inner(inner, config)
    }
}

impl<'d> Rng<'d, Blocking> {
    /// Create a new blocking RNG driver.
    pub fn new_blocking<T: Instance>(inner: Peri<'d, T>) -> Self {
        #[cfg(rng_v1)]
        {
            Self::new_inner(inner)
        }
        #[cfg(not(rng_v1))]
        {
            Self::new_inner(inner, RngConfig::default())
        }
    }

    #[cfg(not(rng_v1))]
    /// Create a new blocking RNG driver with explicit configuration policy.
    pub fn new_blocking_with_config<T: Instance>(inner: Peri<'d, T>, config: RngConfig) -> Self {
        Self::new_inner(inner, config)
    }
}

impl<'d, M: Mode> Rng<'d, M> {
    #[inline]
    fn regs(&self) -> pac::rng::Rng {
        self.info.regs
    }

    #[cfg(rng_v1)]
    fn new_inner<T: Instance>(_inner: Peri<'d, T>) -> Self {
        rcc::enable_and_reset::<T>();

        // Verify clock is available
        T::frequency();

        let mut random = Self {
            info: T::info(),
            stop_blocker: true,
            _phantom: PhantomData,
        };
        random.reset();

        random
    }

    /// Like [`Self::new_inner`], but enables the clock without a Stop blocker.
    ///
    /// Used by the `embassy-crypto-rng` shared driver: the RNG stays clocked
    /// between draws, but an idle RNG must not keep the chip out of Stop mode.
    #[cfg(all(feature = "embassy-crypto-rng", rng_v1))]
    fn new_inner_no_blocker<T: Instance>(_inner: Peri<'d, T>) -> Self {
        critical_section::with(|cs| rcc::enable_and_reset_with_cs_no_refcount::<T>(cs));

        // Verify clock is available
        T::frequency();

        let mut random = Self {
            info: T::info(),
            stop_blocker: false,
            _phantom: PhantomData,
        };
        random.reset();

        random
    }

    #[cfg(not(rng_v1))]
    fn new_inner<T: Instance>(_inner: Peri<'d, T>, config: RngConfig) -> Self {
        rcc::enable_and_reset::<T>();

        // Verify clock is available
        T::frequency();

        let mut random = Self {
            info: T::info(),
            stop_blocker: true,
            _phantom: PhantomData,
        };
        random.reset_with_config(config);

        random
    }

    /// Like [`Self::new_inner`], but enables the clock without a Stop blocker.
    ///
    /// Used by the `embassy-crypto-rng` shared driver: the RNG stays clocked
    /// between draws, but an idle RNG must not keep the chip out of Stop mode.
    #[cfg(all(feature = "embassy-crypto-rng", not(rng_v1)))]
    fn new_inner_no_blocker<T: Instance>(_inner: Peri<'d, T>, config: RngConfig) -> Self {
        critical_section::with(|cs| rcc::enable_and_reset_with_cs_no_refcount::<T>(cs));

        // Verify clock is available
        T::frequency();

        let mut random = Self {
            info: T::info(),
            stop_blocker: false,
            _phantom: PhantomData,
        };
        random.reset_with_config(config);

        random
    }

    #[cfg(rng_v1)]
    fn resume_inner(info: &'static Info) -> Self {
        info.rcc.enable_and_reset();

        let mut random = Self {
            info,
            stop_blocker: true,
            _phantom: PhantomData,
        };
        random.reset();

        random
    }

    #[cfg(not(rng_v1))]
    fn resume_inner(info: &'static Info, config: RngConfig) -> Self {
        info.rcc.enable_and_reset();

        let mut random = Self {
            info,
            stop_blocker: true,
            _phantom: PhantomData,
        };
        random.reset_with_config(config);

        random
    }

    /// Reset the RNG.
    #[cfg(rng_v1)]
    pub fn reset(&mut self) {
        self.regs().cr().write(|reg| {
            reg.set_rngen(false);
        });
        self.regs().sr().modify(|reg| {
            reg.set_seis(false);
            reg.set_ceis(false);
        });
        self.regs().cr().modify(|reg| {
            reg.set_rngen(true);
        });
        // Reference manual says to discard the first word. Wait for it
        // directly rather than via next_u32(), whose error handling calls
        // reset(): a persistent clock/seed error would make the two recurse
        // until the stack overflows.
        self.discard_first_word();
    }

    /// Reset the RNG.
    #[cfg(not(rng_v1))]
    pub fn reset(&mut self) {
        self.reset_with_config(RngConfig::default());
    }

    #[cfg(not(rng_v1))]
    /// Reset the RNG with a caller-provided configuration policy.
    pub fn reset_with_config(&mut self, config: RngConfig) {
        self.regs().cr().write(|reg| {
            reg.set_condrst(true);
            reg.set_nistc(config.nistc);
            // set RNG config "A" according to reference manual
            // this has to be written within the same write access as setting the CONDRST bit
            reg.set_rng_config1(config.rng_config1);
            reg.set_clkdiv(config.clkdiv);
            reg.set_rng_config2(config.rng_config2);
            reg.set_rng_config3(config.rng_config3);
            reg.set_ced(!config.clock_error_detector);
            #[cfg(any(rng_v3, rng_wba6, rng_v4))]
            reg.set_ardis(config.auto_reset_disable);
            reg.set_ie(false);
            reg.set_rngen(true);
        });

        // wait for CONDRST to be set
        while !self.regs().cr().read().condrst() {}

        // Set health test configuration values
        match config.health_test_config {
            HealthTestConfig::Recommended => {
                #[cfg(not(any(rng_wba6, rng_v4)))]
                {
                    // magic number must be written immediately before every read or write access to HTCR
                    self.regs().htcr().write(|w| w.set_htcfg(pac::rng::vals::Htcfg::Magic));
                    // write recommended value according to reference manual
                    // note: HTCR can only be written during conditioning
                    self.regs()
                        .htcr()
                        .write(|w| w.set_htcfg(pac::rng::vals::Htcfg::Recommended));
                }
                #[cfg(rng_wba6)]
                {
                    // For WBA6, set RNG_HTCR0 to the recommended value for configurations A, B, and C
                    // This value corresponds to the health test thresholds specified in the reference manual
                    self.regs().htcr(0).write(|w| w.0 = Htcfg::WbaRecommended.value());
                }
                #[cfg(rng_v4)]
                {
                    self.regs()
                        .htcr(0)
                        .write(|w| w.set_htcfg(pac::rng::vals::Htcfg::Recommended));
                }
            }
            HealthTestConfig::KeepCurrent => {}
        }

        // finish conditioning
        self.regs().cr().modify(|reg| {
            reg.set_rngen(true);
            reg.set_condrst(false);
            reg.set_configlock(config.config_lock);
        });

        // According to reference manual for RNGv3: SEIS must be cleared manually.
        // RNGv2 does not say anything about SEIS clearing, but ST Cube HAL clears it.
        self.regs().sr().modify(|reg| {
            reg.set_seis(false);
        });

        // According to reference manual: after software reset, wait for the
        // first random number to be ready. Discard it directly rather than via
        // next_u32(), whose error handling calls reset() and would recurse on a
        // persistent clock/seed error.
        self.discard_first_word();
    }

    /// Try to recover from a seed error.
    pub fn recover_seed_error(&mut self) {
        // RM0433 (H7), RM0440 (G4), and the WB manuals (RM0434, RM0471, RM0473,
        // RM0478): clear SEIS, read and discard 12 words to clean the pipeline,
        // then confirm SEIS is still clear. A reset does not empty the pipeline:
        // the post-processing logic and the output buffer keep running while
        // RNGEN = 0.
        //
        // Each discard waits for DRDY. A read while DRDY is clear returns zero and
        // takes nothing out (RM0433 34.7.3): the output buffer holds 8 words, and
        // the last 4 of the 12 come from the conditioning stage after it. Plain
        // back-to-back reads would leave those 4 for the caller. The wait is
        // bounded so a noise source that never recovers cannot hang it.
        #[cfg(all(rng_v1, any(stm32h7, stm32g4, stm32wb)))]
        {
            self.regs().sr().modify(|reg| reg.set_seis(false));
            for _ in 0..12 {
                if self.discard_word_bounded().is_none() {
                    break;
                }
            }
        }
        #[cfg(not(all(rng_v1, any(stm32h7, stm32g4, stm32wb))))]
        self.reset();
        // SEIS must be clear now
        if self.regs().sr().read().seis() {
            warn!("recovering from seed error failed");
            return;
        }
        // wait for SECS to be cleared by RNG
        while self.regs().sr().read().secs() {}
    }

    /// Spin until the RNG has a word ready or raises an error flag. Returns the
    /// word, or `None` if a seed or clock error is pending.
    ///
    /// This never resets the RNG, so callers decide how to handle an error.
    /// That matters for [`reset`](Self::reset), which discards its first word
    /// through this: recovering here would call back into reset() and recurse.
    fn poll_word(&mut self) -> Option<u32> {
        loop {
            let sr = self.regs().sr().read();
            if sr.seis() | sr.ceis() {
                return None;
            } else if sr.drdy() {
                return Some(self.regs().dr().read());
            }
        }
    }

    /// Read and discard one word for [`recover_seed_error`](Self::recover_seed_error), waiting
    /// on DRDY for at most [`SEED_ERROR_DISCARD_POLLS`] status reads. `None` if no word came or
    /// a new error flag is set.
    #[cfg(all(rng_v1, any(stm32h7, stm32g4, stm32wb)))]
    fn discard_word_bounded(&mut self) -> Option<()> {
        for _ in 0..SEED_ERROR_DISCARD_POLLS {
            let sr = self.regs().sr().read();
            if sr.seis() | sr.ceis() {
                return None;
            }
            if sr.drdy() {
                let _ = self.regs().dr().read();
                return Some(());
            }
        }
        None
    }

    /// Wait for the first random word after a reset and discard it, as the
    /// reference manual requires. If the reset did not take (an error flag is
    /// still set) the word is simply absent; leave the flag for the next
    /// `blocking_next_u32`/`fill_bytes` call to observe and act on.
    fn discard_first_word(&mut self) {
        let _ = self.poll_word();
    }

    /// Get a random u32.
    ///
    /// This call is infallible: a seed or clock error is recovered by resetting
    /// the RNG. If the error persists after `MAX_RESET_RETRIES` resets (almost
    /// always a misconfigured RNG clock) it panics, since an infallible API has
    /// no other way to surface the fault. Use [`fill_bytes`](Rng::<Async>::fill_bytes)
    /// for a fallible path that returns [`Error`] instead.
    pub fn blocking_next_u32(&mut self) -> u32 {
        // Only resets are bounded, not poll iterations: a healthy RNG may take
        // many reads to produce the first word, and that must not count as a
        // failure.
        let mut retries = 0;
        loop {
            if let Some(word) = self.poll_word() {
                return word;
            }
            if retries >= MAX_RESET_RETRIES {
                panic!("RNG error persists after reset; check the RCC clock configuration");
            }
            retries += 1;
            #[cfg(all(rng_v1, any(stm32h7, stm32g4, stm32wb)))]
            if self.regs().sr().read().seis() {
                self.recover_seed_error();
                continue;
            }
            self.reset();
        }
    }

    /// Get a random u64
    pub fn blocking_next_u64(&mut self) -> u64 {
        let mut rand = self.blocking_next_u32() as u64;
        rand |= (self.blocking_next_u32() as u64) << 32;
        rand
    }

    /// Fill a slice with random bytes
    pub fn blocking_fill_bytes(&mut self, dest: &mut [u8]) {
        for chunk in dest.chunks_mut(4) {
            let rand = self.blocking_next_u32();
            for (slot, num) in chunk.iter_mut().zip(rand.to_ne_bytes().iter()) {
                *slot = *num
            }
        }
    }
}

impl<'d> Rng<'d, Async> {
    /// Fill the given slice with random values.
    pub async fn fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), Error> {
        for chunk in dest.chunks_mut(4) {
            let mut bits = self.regs().sr().read();
            if !bits.seis() && !bits.ceis() && !bits.drdy() {
                // wait for interrupt
                poll_fn(|cx| {
                    // quick check to avoid registration if already done.
                    let bits = self.regs().sr().read();
                    if bits.drdy() || bits.seis() || bits.ceis() {
                        return Poll::Ready(());
                    }
                    RNG_WAKER.register(cx.waker());
                    self.regs().cr().modify(|reg| reg.set_ie(true));
                    // Need to check condition **after** `register` to avoid a race
                    // condition that would result in lost notifications.
                    let bits = self.regs().sr().read();
                    if bits.drdy() || bits.seis() || bits.ceis() {
                        Poll::Ready(())
                    } else {
                        Poll::Pending
                    }
                })
                .await;

                // Re-read the status register after wait.
                bits = self.regs().sr().read()
            }
            if bits.seis() {
                // in case of noise-source or seed error we try to recover here
                // but we must not use the data in DR and we return an error
                // to leave retry-logic to the application
                self.recover_seed_error();
                return Err(Error::SeedError);
            } else if bits.ceis() {
                // clock error detected, DR could still be used but keep it safe,
                // clear the error and abort
                self.regs().sr().modify(|sr| sr.set_ceis(false));
                return Err(Error::ClockError);
            } else if bits.drdy() {
                // DR can be read up to four times until the output buffer is empty
                // DRDY is cleared automatically when that happens
                let random_word = self.regs().dr().read();
                // reference manual: always check if DR is zero
                if random_word == 0 {
                    return Err(Error::SeedError);
                }
                // write bytes to chunk
                for (dest, src) in chunk.iter_mut().zip(random_word.to_ne_bytes().iter()) {
                    *dest = *src
                }
            }
        }

        Ok(())
    }
}

impl<'d, M: Mode> Drop for Rng<'d, M> {
    fn drop(&mut self) {
        self.regs().cr().modify(|reg| {
            reg.set_rngen(false);
        });
        // The shared `embassy-crypto-rng` driver enables the clock without a
        // blocker; only release one if this handle acquired it.
        if self.stop_blocker {
            self.info.rcc.disable();
        }
    }
}

impl<'d, M: Mode> crate::suspend::SealedSuspendablePeripheral for Rng<'d, M> {
    #[cfg(rng_v1)]
    type InternalState = &'static Info;

    #[cfg(not(rng_v1))]
    type InternalState = (&'static Info, RngConfig);

    fn suspend(self) -> Self::InternalState {
        #[cfg(not(rng_v1))]
        {
            let cr = self.regs().cr().read();

            let config = RngConfig {
                nistc: cr.nistc(),
                clkdiv: cr.clkdiv(),
                rng_config1: cr.rng_config1(),
                rng_config2: cr.rng_config2(),
                rng_config3: cr.rng_config3(),
                clock_error_detector: !cr.ced(),
                #[cfg(any(rng_v3, rng_wba6, rng_v4))]
                auto_reset_disable: cr.ardis(),
                ..Default::default()
            };

            (self.info, config)
        }

        #[cfg(rng_v1)]
        {
            self.info
        }
    }

    fn resume(state: Self::InternalState) -> Self {
        #[cfg(not(rng_v1))]
        {
            Self::resume_inner(state.0, state.1)
        }

        #[cfg(rng_v1)]
        {
            Self::resume_inner(state)
        }
    }
}

impl<'d, M: Mode> rand_core_10::TryRng for Rng<'d, M> {
    type Error = Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        Ok(self.blocking_next_u32())
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        Ok(self.blocking_next_u64())
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), Self::Error> {
        self.blocking_fill_bytes(dest);

        Ok(())
    }
}

impl<'d, M: Mode> rand_core_10::TryCryptoRng for Rng<'d, M> {}

pub(crate) struct Info {
    pub(crate) regs: pac::rng::Rng,
    pub(crate) rcc: crate::rcc::RccInfo,
}

#[allow(private_interfaces)]
trait SealedInstance {
    fn info() -> &'static Info;
    fn regs() -> pac::rng::Rng {
        Self::info().regs
    }
}

/// RNG instance trait.
#[allow(private_bounds)]
pub trait Instance: SealedInstance + PeripheralType + crate::rcc::RccPeripheral + 'static + Send {
    /// Interrupt for this RNG instance.
    type Interrupt: interrupt::typelevel::Interrupt;
}

foreach_interrupt!(
    ($inst:ident, rng, RNG, GLOBAL, $irq:ident) => {
        impl Instance for peripherals::$inst {
            type Interrupt = crate::interrupt::typelevel::$irq;
        }

        #[allow(private_interfaces)]
        impl SealedInstance for peripherals::$inst {
            fn info() -> &'static Info {
                static INFO: Info = Info {
                    regs: crate::pac::$inst,
                    rcc: <crate::peripherals::$inst as crate::rcc::SealedRccPeripheral>::RCC_INFO,
                };
                &INFO
            }
        }
    };
);

/// `embassy-crypto` random number driver served by the RNG, behind the
/// `embassy-crypto-rng` feature.
///
/// The driver takes the peripheral over on first use and keeps it running:
/// the PKA needs the RNG for its own initialization, and restarting the RNG
/// for every draw would discard its conditioning.
///
/// Unlike the public [`Rng`] constructors, the driver enables the clock
/// without a Stop blocker, so an idle RNG does not keep the chip out of Stop2.
/// When the chip actually enters Stop, `on_stop_exit` marks the RNG invalid
/// and the next draw reinitializes it.
#[cfg(feature = "embassy-crypto-rng")]
pub(crate) mod driver {
    use core::sync::atomic::{AtomicBool, Ordering};

    use embassy_crypto::Error as CryptoError;
    use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
    use embassy_sync::mutex::Mutex;

    use super::{MAX_RESET_RETRIES, Rng};
    use crate::mode::Blocking;

    foreach_peripheral!(
        (rng, $inst:ident) => {
            type Instance = crate::peripherals::$inst;
        };
    );

    static DRIVER: Mutex<CriticalSectionRawMutex, Option<Rng<'static, Blocking>>> = Mutex::new(None);

    /// Set when the chip entered Stop: the RNG state is lost, so the next draw
    /// must reinitialize it.
    static RNG_INVALID: AtomicBool = AtomicBool::new(false);

    /// Runs `f` on the RNG, starting it first if needed.
    pub(crate) fn with_rng<R>(f: impl FnOnce(&mut Rng<'static, Blocking>) -> R) -> R {
        let mut driver = DRIVER.try_lock().expect("the RNG is in use");
        let created = driver.is_none();
        let rng = driver.get_or_insert_with(|| {
            let peri = unsafe { Instance::steal() };
            #[cfg(rng_v1)]
            {
                Rng::new_inner_no_blocker(peri)
            }
            #[cfg(not(rng_v1))]
            {
                Rng::new_inner_no_blocker(peri, super::RngConfig::default())
            }
        });

        if created {
            // A freshly created RNG is already initialized.
            RNG_INVALID.store(false, Ordering::Relaxed);
        } else if critical_section::with(|_| {
            // `swap` needs an atomic RMW, which thumbv6m does not have. The
            // driver mutex serializes draws; the critical section keeps a
            // concurrent `on_stop_exit` from being lost.
            let invalid = RNG_INVALID.load(Ordering::Relaxed);
            if invalid {
                RNG_INVALID.store(false, Ordering::Relaxed);
            }
            invalid
        }) {
            // Stop gated/reset the RNG. Re-enable the clock without taking a
            // Stop blocker and reinitialize the conditioning.
            critical_section::with(|cs| crate::rcc::enable_with_cs_no_refcount::<Instance>(cs));
            #[cfg(rng_v1)]
            rng.reset();
            #[cfg(not(rng_v1))]
            rng.reset_with_config(super::RngConfig::default());
        }

        f(rng)
    }

    /// Marks the RNG as needing reinitialization after a Stop wake-up.
    #[cfg(feature = "low-power")]
    pub(crate) fn on_stop_exit() {
        RNG_INVALID.store(true, Ordering::Relaxed);
    }

    /// Starts the RNG if it is not running yet.
    #[allow(dead_code)]
    pub(crate) fn ensure_running() {
        with_rng(|_| ());
    }

    struct Driver;

    impl embassy_crypto::driver::Rng for Driver {
        fn fill_bytes(buf: &mut [u8]) {
            with_rng(|rng| {
                let mut retries = 0;
                for chunk in buf.chunks_mut(4) {
                    let word = loop {
                        if let Some(word) = rng.poll_word() {
                            // The reference manual asks for a zero word to be treated as an error.
                            if word != 0 {
                                break word;
                            }
                        }
                        if retries >= MAX_RESET_RETRIES {
                            return Err(CryptoError::HardwareError);
                        }
                        retries += 1;
                        #[cfg(all(rng_v1, any(stm32h7, stm32g4, stm32wb)))]
                        if rng.regs().sr().read().seis() {
                            rng.recover_seed_error();
                            continue;
                        }
                        rng.reset();
                    };
                    chunk.copy_from_slice(&word.to_ne_bytes()[..chunk.len()]);
                }

                Ok(())
            })
            .unwrap()
        }
    }

    embassy_crypto::rng_impl!(Driver);
}
