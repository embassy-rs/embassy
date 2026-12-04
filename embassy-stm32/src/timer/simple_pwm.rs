//! Simple PWM driver.

use core::marker::PhantomData;
use core::mem::ManuallyDrop;

use super::low_level::{CountingMode, OutputCompareMode, OutputPolarity, RoundTo, Timer};
use super::ringbuffered::RingBufferedPwmChannel;
use super::{Ch1, Ch2, Ch3, Ch4, Channel, GeneralInstance4Channel, TimerChannel, TimerPin};
use crate::Peri;
use crate::dma::word::Word;
#[cfg(gpio_v2)]
use crate::gpio::Pull;
use crate::gpio::{AfType, Flex, OutputType, Speed};
use crate::pac::timer::regs;
use crate::pac::timer::vals::Ccds;
use crate::rcc::MaybeWakeGuard;
use crate::time::Hertz;
#[cfg(timer_v2)]
use crate::timer::low_level::DitheringConfig;

/// PWM pin wrapper.
///
/// This wraps a pin to make it usable with PWM.
pub struct PwmPin<'d, T, C, #[cfg(afio)] A> {
    #[allow(unused)]
    pub(crate) pin: Flex<'d>,
    phantom: PhantomData<if_afio!((T, C, A))>,
}

/// PWM pin config
///
/// This configures the pwm pin settings
#[derive(Debug, Copy, Clone)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct PwmPinConfig {
    /// PWM Pin output type
    pub output_type: OutputType,
    /// PWM Pin speed
    pub speed: Speed,
    /// PWM Pin pull type
    #[cfg(gpio_v2)]
    pub pull: Pull,
}

impl<'d, T: GeneralInstance4Channel, C: TimerChannel, #[cfg(afio)] A> if_afio!(PwmPin<'d, T, C, A>) {
    /// Create a new PWM pin instance.
    pub fn new(pin: Peri<'d, if_afio!(impl TimerPin<T, C, A>)>, output_type: OutputType) -> Self {
        let pin =
            critical_section::with(|_| set_as_af!(pin, AfType::output(output_type, Speed::VeryHigh), Flex::set_low));
        PwmPin {
            pin,
            phantom: PhantomData,
        }
    }

    /// Create a new PWM pin instance with a specific configuration.
    pub fn new_with_config(pin: Peri<'d, if_afio!(impl TimerPin<T, C, A>)>, pin_config: PwmPinConfig) -> Self {
        #[cfg(gpio_v1)]
        let af_type = AfType::output(pin_config.output_type, pin_config.speed);
        #[cfg(gpio_v2)]
        let af_type = AfType::output_pull(pin_config.output_type, pin_config.speed, pin_config.pull);
        let pin = critical_section::with(|_| set_as_af!(pin, af_type, Flex::set_low));
        PwmPin {
            pin,
            phantom: PhantomData,
        }
    }
}

/// A single channel of a pwm, obtained from [`SimplePwm::split`],
/// [`SimplePwm::channel`], [`SimplePwm::ch1`], etc.
///
/// It is not possible to change the pwm frequency because
/// the frequency configuration is shared with all four channels.
pub struct SimplePwmChannel<'d, T: GeneralInstance4Channel> {
    timer: ManuallyDrop<Timer<'d, T>>,
    channel: Channel,
    pin: Option<Flex<'d>>,
}

// TODO: check for RMW races
impl<'d, T: GeneralInstance4Channel> SimplePwmChannel<'d, T> {
    /// Enable the given channel.
    pub fn enable(&mut self) {
        self.timer.enable_channel(self.channel, true);
    }

    /// Disable the given channel.
    pub fn disable(&mut self) {
        self.timer.enable_channel(self.channel, false);
    }

    /// Check whether given channel is enabled
    pub fn is_enabled(&self) -> bool {
        self.timer.get_channel_enable_state(self.channel)
    }

    /// Get the frequency of the PWM channel.
    pub fn get_frequency(&self) -> Hertz {
        self.timer.get_frequency()
    }

    /// Get max duty value.
    ///
    /// This value depends on the configured frequency and the timer's clock rate from RCC.
    pub fn max_duty_cycle(&self) -> u32 {
        self.timer.get_max_compare_value().into() + 1
    }

    /// Set the duty for a given channel.
    ///
    /// The value ranges from 0 for 0% duty, to [`max_duty_cycle`](Self::max_duty_cycle) for 100% duty, both included.
    pub fn set_duty_cycle(&mut self, duty: u32) {
        assert!(duty <= (*self).max_duty_cycle());
        self.timer.set_compare_value(self.channel, unwrap!(duty.try_into()))
    }

    /// Set the duty cycle to 0%, or always inactive.
    pub fn set_duty_cycle_fully_off(&mut self) {
        self.set_duty_cycle(0);
    }

    /// Set the duty cycle to 100%, or always active.
    pub fn set_duty_cycle_fully_on(&mut self) {
        self.set_duty_cycle((*self).max_duty_cycle());
    }

    /// Set the duty cycle to `num / denom`.
    ///
    /// The caller is responsible for ensuring that `num` is less than or equal to `denom`,
    /// and that `denom` is not zero.
    pub fn set_duty_cycle_fraction(&mut self, num: u32, denom: u32) {
        assert!(denom != 0);
        assert!(num <= denom);
        let duty = num * self.max_duty_cycle() / denom;

        // This is safe because we know that `num <= denom`, so `duty <= self.max_duty_cycle()` (u16)
        #[allow(clippy::cast_possible_truncation)]
        self.set_duty_cycle(unwrap!(duty.try_into()));
    }

    /// Set the duty cycle to `percent / 100`
    ///
    /// The caller is responsible for ensuring that `percent` is less than or equal to 100.
    pub fn set_duty_cycle_percent(&mut self, percent: u8) {
        self.set_duty_cycle_fraction(percent as u32, 100)
    }

    /// Get the duty for a given channel.
    ///
    /// The value ranges from 0 for 0% duty, to [`max_duty_cycle`](Self::max_duty_cycle) for 100% duty, both included.
    pub fn current_duty_cycle(&self) -> u16 {
        unwrap!(self.timer.get_compare_value(self.channel).try_into())
    }

    /// Set the output polarity for a given channel.
    pub fn set_polarity(&mut self, polarity: OutputPolarity) {
        self.timer.set_output_polarity(self.channel, polarity);
    }

    /// Set the output compare mode for a given channel.
    pub fn set_output_compare_mode(&mut self, mode: OutputCompareMode) {
        self.timer.set_output_compare_mode(self.channel, mode);
    }

    /// Enable/disable OCREF clear for this channel.
    pub fn set_output_compare_clear_enable(&mut self, enable: bool) {
        self.timer.set_output_compare_clear_enable(self.channel, enable);
    }

    /// Convert this PWM channel into a ring-buffered PWM channel.
    ///
    /// This allows continuous PWM waveform generation using a DMA ring buffer.
    /// The ring buffer enables dynamic updates to the PWM duty cycle without blocking.
    ///
    /// # Arguments
    /// * `tx_dma` - The DMA channel to use for transferring duty cycle values
    /// * `dma_buf` - The buffer to use as a ring buffer (must be non-empty and <= 65535 elements)
    ///
    /// # Panics
    /// Panics if `dma_buf` is empty or longer than 65535 elements.
    pub fn into_ring_buffered_channel<W: Word + Into<T::Word>, D: super::UpDma<T>>(
        mut self,
        tx_dma: Peri<'d, D>,
        dma_buf: &'d mut [W],
        #[cfg(any(gpdma, lpdma))] slot: &mut crate::dma::LinearTableSlot<1>,
        irq: impl crate::interrupt::typelevel::Binding<D::Interrupt, crate::dma::InterruptHandler<D>> + 'd,
    ) -> RingBufferedPwmChannel<'d, T, W> {
        assert!(!dma_buf.is_empty() && dma_buf.len() <= 0xFFFF);

        self.timer.clamp_compare_value::<W>(self.channel);
        self.timer.enable_update_dma(true);

        RingBufferedPwmChannel::new(
            unsafe { self.timer.clone_unchecked() },
            self.channel,
            self.timer.setup_ring_buffer(
                tx_dma,
                irq,
                self.channel,
                dma_buf,
                #[cfg(any(gpdma, lpdma))]
                slot,
            ),
            self.pin,
        )
    }
}

/// A group of four [`SimplePwmChannel`]s, obtained from [`SimplePwm::split`].
pub struct SimplePwmChannels<'d, T: GeneralInstance4Channel> {
    /// Channel 1
    pub ch1: SimplePwmChannel<'d, T>,
    /// Channel 2
    pub ch2: SimplePwmChannel<'d, T>,
    /// Channel 3
    pub ch3: SimplePwmChannel<'d, T>,
    /// Channel 4
    pub ch4: SimplePwmChannel<'d, T>,
}

struct SavedPwmState<T: GeneralInstance4Channel> {
    cr1: regs::Cr1Gp16,
    psc: u16,
    arr: T::Word,
    ccmr: [regs::CcmrOutputGp16; 2],
    ccer: regs::CcerGp16,
    ccr: [T::Word; 4],
}

/// Simple PWM driver.
pub struct SimplePwm<'d, T: GeneralInstance4Channel> {
    inner: ManuallyDrop<Timer<'d, T>>,
    ch1: Option<Flex<'d>>,
    ch2: Option<Flex<'d>>,
    ch3: Option<Flex<'d>>,
    ch4: Option<Flex<'d>>,
    wake_guard: MaybeWakeGuard,
    saved_state: Option<SavedPwmState<T>>,
    stopped: bool,
}

impl<'d, T: GeneralInstance4Channel> Drop for SimplePwm<'d, T> {
    fn drop(&mut self) {
        if !self.stopped {
            unsafe { ManuallyDrop::drop(&mut self.inner) };
        }
    }
}

impl<'d, T: GeneralInstance4Channel> SimplePwm<'d, T> {
    /// Create a new simple PWM driver.
    #[allow(unused)]
    pub fn new<#[cfg(afio)] A>(
        tim: Peri<'d, T>,
        ch1: Option<if_afio!(PwmPin<'d, T, Ch1, A>)>,
        ch2: Option<if_afio!(PwmPin<'d, T, Ch2, A>)>,
        ch3: Option<if_afio!(PwmPin<'d, T, Ch3, A>)>,
        ch4: Option<if_afio!(PwmPin<'d, T, Ch4, A>)>,
        freq: Hertz,
        counting_mode: CountingMode,
    ) -> Self {
        Self::new_inner(
            tim,
            ch1.map(|pin| pin.pin),
            ch2.map(|pin| pin.pin),
            ch3.map(|pin| pin.pin),
            ch4.map(|pin| pin.pin),
            freq,
            counting_mode,
        )
    }

    fn new_inner(
        tim: Peri<'d, T>,
        ch1: Option<Flex<'d>>,
        ch2: Option<Flex<'d>>,
        ch3: Option<Flex<'d>>,
        ch4: Option<Flex<'d>>,
        freq: Hertz,
        counting_mode: CountingMode,
    ) -> Self {
        let mut wake_guard: MaybeWakeGuard = T::RCC_INFO.wake_guard().into();
        wake_guard.enable();

        let mut this = Self {
            inner: ManuallyDrop::new(Timer::new(tim)),
            ch1,
            ch2,
            ch3,
            ch4,
            wake_guard,
            saved_state: None,
            stopped: false,
        };

        this.inner.set_counting_mode(counting_mode);
        this.set_frequency(freq);
        this.inner.enable_outputs(); // Required for advanced timers, see GeneralInstance4Channel for details

        [Channel::Ch1, Channel::Ch2, Channel::Ch3, Channel::Ch4]
            .iter()
            .for_each(|&channel| {
                this.inner.set_output_compare_mode(channel, OutputCompareMode::PwmMode1);

                this.inner.set_output_compare_preload(channel, true);
            });
        this.inner.set_autoreload_preload(true);

        // Generate update event so pre-load registers are written to the shadow registers
        this.inner.generate_update_event();
        this.inner.start();

        this
    }

    /// Stop the timer, gate its RCC clock, and release the low-power Stop blocker.
    ///
    /// Snapshots the timer configuration (counting mode, prescaler, auto-reload,
    /// output-compare modes, channel enables/polarity, and duty cycles) so
    /// [`Self::resume`] can transparently restore it if a deep low-power mode
    /// (such as Stop 2 on STM32WBA/U5) resets the timer register bank.
    pub fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;

        let gp16 = self.inner.regs_gp16();
        let mut cr1 = gp16.cr1().read();
        if cr1.arpe() {
            cr1.set_cen(false);

            self.saved_state = Some(SavedPwmState {
                cr1,
                psc: gp16.psc().read(),
                arr: self.inner.get_max_compare_value(),
                ccmr: [gp16.ccmr_output(0).read(), gp16.ccmr_output(1).read()],
                ccer: gp16.ccer().read(),
                ccr: [
                    self.inner.get_compare_value(Channel::Ch1),
                    self.inner.get_compare_value(Channel::Ch2),
                    self.inner.get_compare_value(Channel::Ch3),
                    self.inner.get_compare_value(Channel::Ch4),
                ],
            });
        }

        self.inner.stop();
        crate::rcc::disable::<T>();
        self.wake_guard.disable();
    }

    /// Re-acquire the low-power Stop blocker, re-enable the timer RCC clock, and resume the timer.
    ///
    /// If the timer register bank was reset during Stop (for example in Stop 2),
    /// restores the configuration snapshot captured by [`Self::stop`] before
    /// starting the counter again.
    pub fn resume(&mut self) {
        if !self.stopped {
            return;
        }
        self.stopped = false;

        self.wake_guard.enable();
        critical_section::with(|cs| crate::rcc::enable_with_cs::<T>(cs));

        let gp16 = self.inner.regs_gp16();
        // `SimplePwm` always enables ARPE at construction; reset clears it.
        if !gp16.cr1().read().arpe() {
            if let Some(saved) = self.saved_state.take() {
                gp16.psc().write_value(saved.psc);
                self.inner.set_max_compare_value(saved.arr);
                gp16.ccmr_output(0).write_value(saved.ccmr[0]);
                gp16.ccmr_output(1).write_value(saved.ccmr[1]);
                self.inner.set_compare_value(Channel::Ch1, saved.ccr[0]);
                self.inner.set_compare_value(Channel::Ch2, saved.ccr[1]);
                self.inner.set_compare_value(Channel::Ch3, saved.ccr[2]);
                self.inner.set_compare_value(Channel::Ch4, saved.ccr[3]);
                gp16.ccer().write_value(saved.ccer);
                gp16.cr1().write_value(saved.cr1);
                self.inner.generate_update_event();
            }
        } else {
            self.saved_state = None;
        }

        self.inner.enable_outputs();
        self.inner.start();
    }

    /// Get a single channel
    ///
    /// If you need to use multiple channels, use [`Self::split`].
    pub fn channel(&mut self, channel: Channel) -> SimplePwmChannel<'_, T> {
        SimplePwmChannel {
            timer: unsafe { self.inner.clone_unchecked() },
            channel,
            pin: None,
        }
    }

    /// Channel 1
    ///
    /// This is just a convenience wrapper around [`Self::channel`].
    ///
    /// If you need to use multiple channels, use [`Self::split`].
    pub fn ch1(&mut self) -> SimplePwmChannel<'_, T> {
        self.channel(Channel::Ch1)
    }

    /// Channel 2
    ///
    /// This is just a convenience wrapper around [`Self::channel`].
    ///
    /// If you need to use multiple channels, use [`Self::split`].
    pub fn ch2(&mut self) -> SimplePwmChannel<'_, T> {
        self.channel(Channel::Ch2)
    }

    /// Channel 3
    ///
    /// This is just a convenience wrapper around [`Self::channel`].
    ///
    /// If you need to use multiple channels, use [`Self::split`].
    pub fn ch3(&mut self) -> SimplePwmChannel<'_, T> {
        self.channel(Channel::Ch3)
    }

    /// Channel 4
    ///
    /// This is just a convenience wrapper around [`Self::channel`].
    ///
    /// If you need to use multiple channels, use [`Self::split`].
    pub fn ch4(&mut self) -> SimplePwmChannel<'_, T> {
        self.channel(Channel::Ch4)
    }

    /// Splits a [`SimplePwm`] into four pwm channels.
    ///
    /// This returns all four channels, including channels that
    /// aren't configured with a [`PwmPin`].
    // TODO: I hate the name "split"
    pub fn split(mut self) -> SimplePwmChannels<'static, T>
    where
        // must be static because the timer will never be dropped/disabled
        'd: 'static,
    {
        if self.stopped {
            self.resume();
        }

        // Without this, `SimplePwm::drop` would drop the timer (and disable its clock).
        let mut this = ManuallyDrop::new(self);
        let timer = unsafe { core::ptr::read(&this.inner) };
        let ch1 = this.ch1.take();
        let ch2 = this.ch2.take();
        let ch3 = this.ch3.take();
        let ch4 = this.ch4.take();
        unsafe {
            core::ptr::drop_in_place(&raw mut this.saved_state);
            core::ptr::drop_in_place(&raw mut this.wake_guard);
        }

        let ch = |channel, pin| SimplePwmChannel {
            timer: unsafe { timer.clone_unchecked() },
            channel,
            pin,
        };

        SimplePwmChannels {
            ch1: ch(Channel::Ch1, ch1),
            ch2: ch(Channel::Ch2, ch2),
            ch3: ch(Channel::Ch3, ch3),
            ch4: ch(Channel::Ch4, ch4),
        }
    }

    /// Set PWM frequency.
    ///
    /// In the edge-aligned mode, the timer will wrap-around at the same frequency as is being set
    /// In the center-aligned mode, its the frequency of the timer counting both up and down,
    /// so wrap-around frequency is effectively halved.
    ///
    /// The actual frequency may differ from the requested value due to hardware
    /// limitations. The timer will round towards a longer period (slower).
    ///
    /// Note: that the frequency will not be applied in the timer until an update event
    /// occurs.
    pub fn set_frequency(&mut self, freq: Hertz) {
        self.inner.set_frequency(freq, RoundTo::Slower);
    }

    /// Get the PWM driver frequency.
    pub fn get_frequency(&self) -> Hertz {
        self.inner.get_frequency()
    }

    /// Set PWM period in milliseconds.
    ///
    /// In the edge-aligned mode, the timer will wrap-around in given period.
    /// In the center-aligned mode, given period includes counting both up and down.
    ///
    /// The actual period may differ from the requested value due to hardware
    /// limitations. The timer will round towards a longer period (slower).
    ///
    /// Note: that the period will not be applied in the timer until an update event
    /// occurs.
    pub fn set_period_ms(&mut self, ms: u32) {
        self.inner.set_period_ms(ms, RoundTo::Slower);
    }

    /// Set PWM period in microseconds.
    ///
    /// In the edge-aligned mode, the timer will wrap-around in given period.
    /// In the center-aligned mode, given period includes counting both up and down.
    ///
    /// The actual period may differ from the requested value due to hardware
    /// limitations. The timer will round towards a longer period (slower).
    ///
    /// Note: that the period will not be applied in the timer until an update event
    /// occurs.
    pub fn set_period_us(&mut self, us: u32) {
        self.inner.set_period_us(us, RoundTo::Slower);
    }

    /// Set PWM period in seconds.
    ///
    /// In the edge-aligned mode, the timer will wrap-around in given period.
    /// In the center-aligned mode, given period includes counting both up and down.
    ///
    /// The actual period may differ from the requested value due to hardware
    /// limitations. The timer will round towards a longer period (slower).
    ///
    /// Note: that the period will not be applied in the timer until an update event
    /// occurs.
    pub fn set_period_secs(&mut self, secs: u32) {
        self.inner.set_period_secs(secs, RoundTo::Slower);
    }

    /// Set PWM period using an `embassy_time::Duration`.
    ///
    /// In the edge-aligned mode, the timer will wrap-around in given period.
    /// In the center-aligned mode, given period includes counting both up and down.
    ///
    /// The actual period may differ from the requested value due to hardware
    /// limitations. The timer will round towards a longer period (slower).
    ///
    /// Note: that the period will not be applied in the timer until an update event
    /// occurs.
    #[cfg(feature = "time")]
    pub fn set_period(&mut self, period: embassy_time::Duration) {
        self.inner.set_period(period, RoundTo::Slower);
    }

    /// Get max duty value.
    ///
    /// This value depends on the configured frequency and the timer's clock rate from RCC.
    pub fn max_duty_cycle(&self) -> u32 {
        self.inner.get_max_compare_value().into() + 1
    }

    #[cfg(timer_v2)]
    /// Configure timer dithering mode and ARR fractional nibble.
    pub fn set_dithering(&mut self, config: DitheringConfig) {
        self.inner.set_dithering(config);
    }

    #[cfg(timer_v2)]
    /// Set CCR fractional nibble for one channel.
    pub fn set_channel_dither(&mut self, channel: Channel, dither: u8) {
        self.inner.set_compare_dither_value(channel, dither);
    }

    /// Generate a sequence of PWM waveform
    ///
    /// Note:
    /// The DMA channel provided does not need to correspond to the requested channel.
    pub async fn waveform<C: TimerChannel, W: Word + Into<T::Word>, D: super::Dma<T, C>>(
        &mut self,
        dma: Peri<'_, D>,
        irq: impl crate::interrupt::typelevel::Binding<D::Interrupt, crate::dma::InterruptHandler<D>> + '_,
        channel: Channel,
        duty: &[W],
    ) {
        self.inner.enable_channel(channel, true);
        self.inner.enable_channel(C::CHANNEL, true);
        self.inner.clamp_compare_value::<W>(channel);
        self.inner.set_cc_dma_selection(Ccds::OnUpdate);
        self.inner.set_cc_dma_enable_state(C::CHANNEL, true);
        self.inner.setup_channel_update_dma(dma, irq, channel, duty).await;
        self.inner.set_cc_dma_enable_state(C::CHANNEL, false);
    }

    /// Generate a sequence of PWM waveform
    ///
    /// Note:
    /// You will need to provide corresponding `TIMx_UP` DMA channel to use this method.
    /// Also be aware that embassy timers use one of timers internally. It is possible to
    /// switch this timer by using `time-driver-timX` feature.
    pub async fn waveform_up<W: Word + Into<T::Word>, D: super::UpDma<T>>(
        &mut self,
        dma: Peri<'_, D>,
        irq: impl crate::interrupt::typelevel::Binding<D::Interrupt, crate::dma::InterruptHandler<D>> + '_,
        channel: Channel,
        duty: &[W],
    ) {
        self.inner.enable_channel(channel, true);
        self.inner.clamp_compare_value::<W>(channel);
        self.inner.enable_update_dma(true);
        self.inner.setup_update_dma(dma, irq, channel, duty).await;
        self.inner.enable_update_dma(false);
    }

    /// Generate a multichannel sequence of PWM waveforms using DMA triggered by timer update events.
    ///
    /// This method utilizes the timer's DMA burst transfer capability to update multiple CCRx registers
    /// in sequence on each update event (UEV). The data is written via the DMAR register using the
    /// DMA base address (DBA) and burst length (DBL) configured in the DCR register.
    ///
    /// The `duty` buffer must be structured as a flattened 2D array in row-major order, where each row
    /// represents a single update event and each column corresponds to a specific timer channel (starting
    /// from `starting_channel` up to and including `ending_channel`).
    ///
    /// For example, if using channels 1 through 4, a buffer of 4 update steps might look like:
    ///
    /// ```rust,ignore
    /// let dma_buf: [u16; 16] = [
    ///     ch1_duty_1, ch2_duty_1, ch3_duty_1, ch4_duty_1, // update 1
    ///     ch1_duty_2, ch2_duty_2, ch3_duty_2, ch4_duty_2, // update 2
    ///     ch1_duty_3, ch2_duty_3, ch3_duty_3, ch4_duty_3, // update 3
    ///     ch1_duty_4, ch2_duty_4, ch3_duty_4, ch4_duty_4, // update 4
    /// ];
    /// ```
    ///
    /// Each group of `N` values (where `N` is number of channels) is transferred on one update event,
    /// updating the duty cycles of all selected channels simultaneously.
    ///
    /// Note:
    /// You will need to provide corresponding `TIMx_UP` DMA channel to use this method.
    /// Also be aware that embassy timers use one of timers internally. It is possible to
    /// switch this timer by using `time-driver-timX` feature.
    ///
    pub async fn waveform_up_multi_channel<W: Word + Into<T::Word>, D: super::UpDma<T>>(
        &mut self,
        dma: Peri<'_, D>,
        irq: impl crate::interrupt::typelevel::Binding<D::Interrupt, crate::dma::InterruptHandler<D>> + '_,
        starting_channel: Channel,
        ending_channel: Channel,
        duty: &[W],
    ) {
        [Channel::Ch1, Channel::Ch2, Channel::Ch3, Channel::Ch4]
            .iter()
            .filter(|ch| ch.index() >= starting_channel.index())
            .filter(|ch| ch.index() <= ending_channel.index())
            .for_each(|ch| {
                self.inner.enable_channel(*ch, true);
                self.inner.clamp_compare_value::<W>(*ch);
            });
        self.inner.enable_update_dma(true);
        self.inner
            .setup_update_dma_burst(dma, irq, starting_channel, ending_channel, duty)
            .await;
        self.inner.enable_update_dma(false);
    }
}

impl<'d, T: GeneralInstance4Channel> embedded_hal_1::pwm::ErrorType for SimplePwmChannel<'d, T> {
    type Error = core::convert::Infallible;
}

impl<'d, T: GeneralInstance4Channel> embedded_hal_1::pwm::SetDutyCycle for SimplePwmChannel<'d, T> {
    fn max_duty_cycle(&self) -> u16 {
        unwrap!(self.max_duty_cycle().try_into())
    }

    fn set_duty_cycle(&mut self, duty: u16) -> Result<(), Self::Error> {
        self.set_duty_cycle(duty.into());
        Ok(())
    }

    fn set_duty_cycle_fully_off(&mut self) -> Result<(), Self::Error> {
        self.set_duty_cycle_fully_off();
        Ok(())
    }

    fn set_duty_cycle_fully_on(&mut self) -> Result<(), Self::Error> {
        self.set_duty_cycle_fully_on();
        Ok(())
    }

    fn set_duty_cycle_fraction(&mut self, num: u16, denom: u16) -> Result<(), Self::Error> {
        self.set_duty_cycle_fraction(num.into(), denom.into());
        Ok(())
    }

    fn set_duty_cycle_percent(&mut self, percent: u8) -> Result<(), Self::Error> {
        self.set_duty_cycle_percent(percent);
        Ok(())
    }
}

impl<'d, T: GeneralInstance4Channel> embedded_hal_02::Pwm for SimplePwm<'d, T> {
    type Channel = Channel;
    type Time = Hertz;
    type Duty = u32;

    fn disable(&mut self, channel: Self::Channel) {
        self.inner.enable_channel(channel, false);
    }

    fn enable(&mut self, channel: Self::Channel) {
        self.inner.enable_channel(channel, true);
    }

    fn get_period(&self) -> Self::Time {
        self.inner.get_frequency()
    }

    fn get_duty(&self, channel: Self::Channel) -> Self::Duty {
        self.inner.get_compare_value(channel).into()
    }

    fn get_max_duty(&self) -> Self::Duty {
        self.inner.get_max_compare_value().into() + 1
    }

    fn set_duty(&mut self, channel: Self::Channel, duty: Self::Duty) {
        assert!(duty <= self.max_duty_cycle());
        self.inner.set_compare_value(channel, unwrap!(duty.try_into()))
    }

    fn set_period<P>(&mut self, period: P)
    where
        P: Into<Self::Time>,
    {
        self.inner.set_frequency(period.into(), RoundTo::Slower);
    }
}
