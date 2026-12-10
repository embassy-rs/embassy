//! Pulse Width Modulation (PWM) driver.

#![macro_use]

use core::convert::Infallible;
use core::sync::atomic::{AtomicU8, AtomicU16, Ordering, compiler_fence};

use embassy_hal_internal::{Peri, PeripheralType};

use crate::gpio::{DISCONNECTED, Flex, Level, OutputDrive, PselBits};
use crate::pac::pwm::vals;
use crate::ppi::{Event, Task};
use crate::time::Hertz;
use crate::util::slice_in_ram_or;
use crate::{interrupt, pac};

/// SequencePwm allows you to offload the updating of a sequence of duty cycles
/// to up to four channels, as well as repeat that sequence n times.
pub struct SequencePwm<'d> {
    r: pac::pwm::Pwm,
    ch0: Option<Flex<'d>>,
    ch1: Option<Flex<'d>>,
    ch2: Option<Flex<'d>>,
    ch3: Option<Flex<'d>>,
}

/// PWM error
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub enum Error {
    /// Sequence is longer than `MAX_SEQUENCE_LEN`.
    SequenceTooLong,
    /// Min Sequence count is 1
    SequenceTimesAtLeastOne,
    /// EasyDMA can only read from data memory, read only buffers in flash will fail.
    BufferNotInRAM,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::SequenceTooLong => f.write_str("sequence too long"),
            Self::SequenceTimesAtLeastOne => f.write_str("sequence must play at least once"),
            Self::BufferNotInRAM => {
                f.write_str("buffer not in RAM: buffer is likely in flash which nRF DMA cannot access")
            }
        }
    }
}

impl core::error::Error for Error {}

/// The maximum number of words in a PWM sequence.
pub const MAX_SEQUENCE_LEN: usize =
    crate::util::easy_dma_max!(pac::pwm::regs::Maxcnt, set_maxcnt, maxcnt) / CNT_UNIT as usize;
/// The used pwm clock frequency
pub const PWM_CLK_HZ: u32 = 16_000_000;

impl<'d> SequencePwm<'d> {
    /// Create a new 1-channel PWM
    pub fn new_1ch<T: Instance>(
        pwm: Peri<'d, T>,
        ch0: Peri<'d, impl OutPin<T>>,
        config: Config,
    ) -> Result<Self, Error> {
        Self::new_inner(pwm, Some(Flex::new(ch0)), None, None, None, config)
    }

    /// Create a new 2-channel PWM
    pub fn new_2ch<T: Instance>(
        pwm: Peri<'d, T>,
        ch0: Peri<'d, impl OutPin<T>>,
        ch1: Peri<'d, impl OutPin<T>>,
        config: Config,
    ) -> Result<Self, Error> {
        Self::new_inner(pwm, Some(Flex::new(ch0)), Some(Flex::new(ch1)), None, None, config)
    }

    /// Create a new 3-channel PWM
    pub fn new_3ch<T: Instance>(
        pwm: Peri<'d, T>,
        ch0: Peri<'d, impl OutPin<T>>,
        ch1: Peri<'d, impl OutPin<T>>,
        ch2: Peri<'d, impl OutPin<T>>,
        config: Config,
    ) -> Result<Self, Error> {
        Self::new_inner(
            pwm,
            Some(Flex::new(ch0)),
            Some(Flex::new(ch1)),
            Some(Flex::new(ch2)),
            None,
            config,
        )
    }

    /// Create a new 4-channel PWM
    pub fn new_4ch<T: Instance>(
        pwm: Peri<'d, T>,
        ch0: Peri<'d, impl OutPin<T>>,
        ch1: Peri<'d, impl OutPin<T>>,
        ch2: Peri<'d, impl OutPin<T>>,
        ch3: Peri<'d, impl OutPin<T>>,
        config: Config,
    ) -> Result<Self, Error> {
        Self::new_inner(
            pwm,
            Some(Flex::new(ch0)),
            Some(Flex::new(ch1)),
            Some(Flex::new(ch2)),
            Some(Flex::new(ch3)),
            config,
        )
    }

    fn new_inner<T: Instance>(
        _pwm: Peri<'d, T>,
        mut ch0: Option<Flex<'d>>,
        mut ch1: Option<Flex<'d>>,
        mut ch2: Option<Flex<'d>>,
        mut ch3: Option<Flex<'d>>,
        config: Config,
    ) -> Result<Self, Error> {
        let r = T::regs();

        let channels = [
            (&mut ch0, config.ch0_drive, config.ch0_idle_level),
            (&mut ch1, config.ch1_drive, config.ch1_idle_level),
            (&mut ch2, config.ch2_drive, config.ch2_idle_level),
            (&mut ch3, config.ch3_drive, config.ch3_idle_level),
        ];
        for (i, (pin, drive, idle_level)) in channels.into_iter().enumerate() {
            if let Some(pin) = &mut *pin {
                pin.set_level(idle_level);
                pin.set_as_output(drive);
            }
            r.psel().out(i).write_value(pin.psel_bits());
        }

        // Disable all interrupts
        r.intenclr().write(|w| w.0 = 0xFFFF_FFFF);
        r.shorts().write(|_| ());
        r.events_stopped().write_value(0);
        r.events_loopsdone().write_value(0);
        r.events_seqend(0).write_value(0);
        r.events_seqend(1).write_value(0);
        r.events_pwmperiodend().write_value(0);
        r.events_seqstarted(0).write_value(0);
        r.events_seqstarted(1).write_value(0);

        r.decoder().write(|w| {
            w.set_load(vals::Load::from_bits(config.sequence_load as u8));
            w.set_mode(vals::Mode::RefreshCount);
        });

        r.mode().write(|w| match config.counter_mode {
            CounterMode::UpAndDown => w.set_updown(vals::Updown::UpAndDown),
            CounterMode::Up => w.set_updown(vals::Updown::Up),
        });
        r.prescaler()
            .write(|w| w.set_prescaler(vals::Prescaler::from_bits(config.prescaler as u8)));
        r.countertop().write(|w| w.set_countertop(config.max_duty));

        Ok(Self { r, ch0, ch1, ch2, ch3 })
    }

    /// Returns reference to `Stopped` event endpoint for PPI.
    #[inline(always)]
    pub fn event_stopped(&self) -> Event<'d> {
        Event::from_reg(self.r.events_stopped())
    }

    /// Returns reference to `LoopsDone` event endpoint for PPI.
    #[inline(always)]
    pub fn event_loops_done(&self) -> Event<'d> {
        Event::from_reg(self.r.events_loopsdone())
    }

    /// Returns reference to `PwmPeriodEnd` event endpoint for PPI.
    #[inline(always)]
    pub fn event_pwm_period_end(&self) -> Event<'d> {
        Event::from_reg(self.r.events_pwmperiodend())
    }

    /// Returns reference to `Seq0 End` event endpoint for PPI.
    #[inline(always)]
    pub fn event_seq_end(&self) -> Event<'d> {
        Event::from_reg(self.r.events_seqend(0))
    }

    /// Returns reference to `Seq1 End` event endpoint for PPI.
    #[inline(always)]
    pub fn event_seq1_end(&self) -> Event<'d> {
        Event::from_reg(self.r.events_seqend(1))
    }

    /// Returns reference to `Seq0 Started` event endpoint for PPI.
    #[inline(always)]
    pub fn event_seq0_started(&self) -> Event<'d> {
        Event::from_reg(self.r.events_seqstarted(0))
    }

    /// Returns reference to `Seq1 Started` event endpoint for PPI.
    #[inline(always)]
    pub fn event_seq1_started(&self) -> Event<'d> {
        Event::from_reg(self.r.events_seqstarted(1))
    }

    /// Returns reference to `Seq0 Start` task endpoint for PPI.
    /// # Safety
    ///
    /// Interacting with the sequence while it runs puts it in an unknown state
    #[inline(always)]
    pub unsafe fn task_start_seq0(&self) -> Task<'d> {
        Task::from_reg(self.r.tasks_dma().seq(0).start())
    }

    /// Returns reference to `Seq1 Started` task endpoint for PPI.
    /// # Safety
    ///
    /// Interacting with the sequence while it runs puts it in an unknown state
    #[inline(always)]
    pub unsafe fn task_start_seq1(&self) -> Task<'d> {
        Task::from_reg(self.r.tasks_dma().seq(1).start())
    }

    /// Returns reference to `NextStep` task endpoint for PPI.
    /// # Safety
    ///
    /// Interacting with the sequence while it runs puts it in an unknown state
    #[inline(always)]
    pub unsafe fn task_next_step(&self) -> Task<'d> {
        Task::from_reg(self.r.tasks_nextstep())
    }

    /// Returns reference to `Stop` task endpoint for PPI.
    /// # Safety
    ///
    /// Interacting with the sequence while it runs puts it in an unknown state
    #[inline(always)]
    pub unsafe fn task_stop(&self) -> Task<'d> {
        Task::from_reg(self.r.tasks_stop())
    }
}

impl<'a> Drop for SequencePwm<'a> {
    fn drop(&mut self) {
        if let Some(pin) = &mut self.ch0 {
            pin.set_low();
            pin.set_as_disconnected();
            self.r.psel().out(0).write_value(DISCONNECTED);
        }
        if let Some(pin) = &mut self.ch1 {
            pin.set_low();
            pin.set_as_disconnected();
            self.r.psel().out(1).write_value(DISCONNECTED);
        }
        if let Some(pin) = &mut self.ch2 {
            pin.set_low();
            pin.set_as_disconnected();
            self.r.psel().out(2).write_value(DISCONNECTED);
        }
        if let Some(pin) = &mut self.ch3 {
            pin.set_low();
            pin.set_as_disconnected();
            self.r.psel().out(3).write_value(DISCONNECTED);
        }

        self.r.enable().write(|w| w.set_enable(false));
    }
}

/// Configuration for the PWM as a whole.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub struct Config {
    /// Selects up mode or up-and-down mode for the counter
    pub counter_mode: CounterMode,
    /// Top value to be compared against buffer values
    pub max_duty: u16,
    /// Configuration for PWM_CLK
    pub prescaler: Prescaler,
    /// How a sequence is read from RAM and is spread to the compare register
    pub sequence_load: SequenceLoad,
    /// Drive strength for the channel 0 line.
    pub ch0_drive: OutputDrive,
    /// Drive strength for the channel 1 line.
    pub ch1_drive: OutputDrive,
    /// Drive strength for the channel 2 line.
    pub ch2_drive: OutputDrive,
    /// Drive strength for the channel 3 line.
    pub ch3_drive: OutputDrive,
    /// Output level for the channel 0 line when PWM if disabled.
    pub ch0_idle_level: Level,
    /// Output level for the channel 1 line when PWM if disabled.
    pub ch1_idle_level: Level,
    /// Output level for the channel 2 line when PWM if disabled.
    pub ch2_idle_level: Level,
    /// Output level for the channel 3 line when PWM if disabled.
    pub ch3_idle_level: Level,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            counter_mode: CounterMode::Up,
            max_duty: 1000,
            prescaler: Prescaler::Div16,
            sequence_load: SequenceLoad::Common,
            ch0_drive: OutputDrive::Standard,
            ch1_drive: OutputDrive::Standard,
            ch2_drive: OutputDrive::Standard,
            ch3_drive: OutputDrive::Standard,
            ch0_idle_level: Level::Low,
            ch1_idle_level: Level::Low,
            ch2_idle_level: Level::Low,
            ch3_idle_level: Level::Low,
        }
    }
}

/// Configuration for the simple PWM driver.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub struct SimpleConfig {
    /// Selects up mode or up-and-down mode for the counter
    pub counter_mode: CounterMode,
    /// Top value to be compared against buffer values
    pub max_duty: u16,
    /// Configuration for PWM_CLK
    pub prescaler: Prescaler,
    /// Drive strength for the channel 0 line.
    pub ch0_drive: OutputDrive,
    /// Drive strength for the channel 1 line.
    pub ch1_drive: OutputDrive,
    /// Drive strength for the channel 2 line.
    pub ch2_drive: OutputDrive,
    /// Drive strength for the channel 3 line.
    pub ch3_drive: OutputDrive,
    /// Output level for the channel 0 line when PWM if disabled.
    pub ch0_idle_level: Level,
    /// Output level for the channel 1 line when PWM if disabled.
    pub ch1_idle_level: Level,
    /// Output level for the channel 2 line when PWM if disabled.
    pub ch2_idle_level: Level,
    /// Output level for the channel 3 line when PWM if disabled.
    pub ch3_idle_level: Level,
}

impl Default for SimpleConfig {
    fn default() -> Self {
        Self {
            counter_mode: CounterMode::Up,
            max_duty: 1000,
            prescaler: Prescaler::Div16,
            ch0_drive: OutputDrive::Standard,
            ch1_drive: OutputDrive::Standard,
            ch2_drive: OutputDrive::Standard,
            ch3_drive: OutputDrive::Standard,
            ch0_idle_level: Level::Low,
            ch1_idle_level: Level::Low,
            ch2_idle_level: Level::Low,
            ch3_idle_level: Level::Low,
        }
    }
}

/// Configuration per sequence
#[non_exhaustive]
#[derive(Debug, Clone)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SequenceConfig {
    /// Number of PWM periods to delay between each sequence sample
    pub refresh: u32,
    /// Number of PWM periods after the sequence ends before starting the next sequence
    pub end_delay: u32,
}

impl Default for SequenceConfig {
    fn default() -> SequenceConfig {
        SequenceConfig {
            refresh: 0,
            end_delay: 0,
        }
    }
}

/// A composition of a sequence buffer and its configuration.
#[non_exhaustive]
#[derive(Debug, Clone)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Sequence<'s> {
    /// The words comprising the sequence. Must not exceed [`MAX_SEQUENCE_LEN`] words.
    pub words: &'s [u16],
    /// Configuration associated with the sequence.
    pub config: SequenceConfig,
}

impl<'s> Sequence<'s> {
    /// Create a new `Sequence`
    pub fn new(words: &'s [u16], config: SequenceConfig) -> Self {
        Self { words, config }
    }
}

/// A single sequence that can be started and stopped.
/// Takes one sequence along with its configuration.
#[non_exhaustive]
pub struct SingleSequencer<'d, 's> {
    sequencer: Sequencer<'d, 's>,
}

impl<'d, 's> SingleSequencer<'d, 's> {
    /// Create a new sequencer
    pub fn new(pwm: &'s mut SequencePwm<'d>, words: &'s [u16], config: SequenceConfig) -> Self {
        Self {
            sequencer: Sequencer::new(pwm, Sequence::new(words, config), None),
        }
    }

    /// Start or restart playback.
    #[inline(always)]
    pub fn start(&self, times: SingleSequenceMode) -> Result<(), Error> {
        let (start_seq, times) = match times {
            SingleSequenceMode::Times(n) if n == 1 => (StartSequence::One, SequenceMode::Loop(1)),
            SingleSequenceMode::Times(n) if n & 1 == 1 => (StartSequence::One, SequenceMode::Loop((n / 2) + 1)),
            SingleSequenceMode::Times(n) => (StartSequence::Zero, SequenceMode::Loop(n / 2)),
            SingleSequenceMode::Infinite => (StartSequence::Zero, SequenceMode::Infinite),
        };
        self.sequencer.start(start_seq, times)
    }

    /// Stop playback. Disables the peripheral. Does NOT clear the last duty
    /// cycle from the pin. Returns any sequences previously provided to
    /// `start` so that they may be further mutated.
    #[inline(always)]
    pub fn stop(&self) {
        self.sequencer.stop();
    }
}

/// A composition of sequences that can be started and stopped.
/// Takes at least one sequence along with its configuration.
/// Optionally takes a second sequence and its configuration.
/// In the case where no second sequence is provided then the first sequence
/// is used.
#[non_exhaustive]
pub struct Sequencer<'d, 's> {
    _pwm: &'s mut SequencePwm<'d>,
    sequence0: Sequence<'s>,
    sequence1: Option<Sequence<'s>>,
}

#[cfg(feature = "_nrf54l")]
fn pwmseq(r: pac::pwm::Pwm, n: usize) -> pac::pwm::PwmSeq {
    r.seq(n)
}

#[cfg(not(feature = "_nrf54l"))]
fn pwmseq(r: pac::pwm::Pwm, n: usize) -> pac::pwm::DmaSeq {
    r.dma().seq(n)
}

#[cfg(feature = "_nrf54l")]
const CNT_UNIT: u32 = 2;
#[cfg(not(feature = "_nrf54l"))]
const CNT_UNIT: u32 = 1;

impl<'d, 's> Sequencer<'d, 's> {
    /// Create a new double sequence. In the absence of sequence 1, sequence 0
    /// will be used twice in the one loop.
    pub fn new(pwm: &'s mut SequencePwm<'d>, sequence0: Sequence<'s>, sequence1: Option<Sequence<'s>>) -> Self {
        Sequencer {
            _pwm: pwm,
            sequence0,
            sequence1,
        }
    }

    /// Start or restart playback. The sequence mode applies to both sequences combined as one.
    #[inline(always)]
    pub fn start(&self, start_seq: StartSequence, times: SequenceMode) -> Result<(), Error> {
        let sequence0 = &self.sequence0;
        let alt_sequence = self.sequence1.as_ref().unwrap_or(&self.sequence0);

        slice_in_ram_or(sequence0.words, Error::BufferNotInRAM)?;
        slice_in_ram_or(alt_sequence.words, Error::BufferNotInRAM)?;

        if sequence0.words.len() > MAX_SEQUENCE_LEN || alt_sequence.words.len() > MAX_SEQUENCE_LEN {
            return Err(Error::SequenceTooLong);
        }

        if let SequenceMode::Loop(0) = times {
            return Err(Error::SequenceTimesAtLeastOne);
        }

        self.stop();

        let r = self._pwm.r;

        pwmseq(r, 0).refresh().write(|w| w.0 = sequence0.config.refresh);
        pwmseq(r, 0).enddelay().write(|w| w.0 = sequence0.config.end_delay);
        r.dma().seq(0).ptr().write_value(sequence0.words.as_ptr() as u32);
        r.dma()
            .seq(0)
            .maxcnt()
            .write(|w| w.0 = sequence0.words.len() as u32 * CNT_UNIT);

        pwmseq(r, 1).refresh().write(|w| w.0 = alt_sequence.config.refresh);
        pwmseq(r, 1).enddelay().write(|w| w.0 = alt_sequence.config.end_delay);
        r.dma().seq(1).ptr().write_value(alt_sequence.words.as_ptr() as u32);
        r.dma()
            .seq(1)
            .maxcnt()
            .write(|w| w.0 = alt_sequence.words.len() as u32 * CNT_UNIT);

        r.enable().write(|w| w.set_enable(true));

        // defensive before seqstart
        compiler_fence(Ordering::SeqCst);

        let seqstart_index = if start_seq == StartSequence::One { 1 } else { 0 };

        match times {
            SequenceMode::Loop(n) => {
                r.loop_().write(|w| w.set_cnt(vals::LoopCnt::from_bits(n)));
            }
            // to play infinitely, repeat the sequence one time, then have loops done self trigger seq0 again
            SequenceMode::Infinite => {
                r.loop_().write(|w| w.set_cnt(vals::LoopCnt::from_bits(1)));
                r.shorts().write(|w| w.set_loopsdone_dma_seq0_start(true));
            }
        }

        r.tasks_dma().seq(seqstart_index).start().write_value(1);

        Ok(())
    }

    /// Stop playback. Disables the peripheral. Does NOT clear the last duty
    /// cycle from the pin. Returns any sequences previously provided to
    /// `start` so that they may be further mutated.
    #[inline(always)]
    pub fn stop(&self) {
        let r = self._pwm.r;

        r.shorts().write(|_| ());

        compiler_fence(Ordering::SeqCst);

        r.tasks_stop().write_value(1);
        r.enable().write(|w| w.set_enable(false));
    }
}

impl<'d, 's> Drop for Sequencer<'d, 's> {
    fn drop(&mut self) {
        self.stop();
    }
}

/// How many times to run a single sequence
#[derive(Debug, Eq, PartialEq, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SingleSequenceMode {
    /// Run a single sequence n Times total.
    Times(u16),
    /// Repeat until `stop` is called.
    Infinite,
}

/// Which sequence to start a loop with
#[derive(Debug, Eq, PartialEq, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum StartSequence {
    /// Start with Sequence 0
    Zero,
    /// Start with Sequence 1
    One,
}

/// How many loops to run two sequences
#[derive(Debug, Eq, PartialEq, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SequenceMode {
    /// Run two sequences n loops i.e. (n * (seq0 + seq1.unwrap_or(seq0)))
    Loop(u16),
    /// Repeat until `stop` is called.
    Infinite,
}

/// PWM Base clock is system clock (16MHz) divided by prescaler
#[derive(Debug, Eq, PartialEq, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Prescaler {
    /// Divide by 1
    Div1,
    /// Divide by 2
    Div2,
    /// Divide by 4
    Div4,
    /// Divide by 8
    Div8,
    /// Divide by 16
    Div16,
    /// Divide by 32
    Div32,
    /// Divide by 64
    Div64,
    /// Divide by 128
    Div128,
}

/// How the sequence values are distributed across the channels
#[derive(Debug, Eq, PartialEq, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SequenceLoad {
    /// Provided sequence will be used across all channels
    Common,
    /// Provided sequence contains grouped values for each channel ex:
    /// [ch0_0_and_ch1_0, ch2_0_and_ch3_0, ... ch0_n_and_ch1_n, ch2_n_and_ch3_n]
    Grouped,
    /// Provided sequence contains individual values for each channel ex:
    /// [ch0_0, ch1_0, ch2_0, ch3_0... ch0_n, ch1_n, ch2_n, ch3_n]
    Individual,
    /// Similar to Individual mode, but only three channels are used. The fourth
    /// value is loaded into the pulse generator counter as its top value.
    Waveform,
}

/// Selects up mode or up-and-down mode for the counter
#[derive(Debug, Eq, PartialEq, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum CounterMode {
    /// Up counter (edge-aligned PWM duty cycle)
    Up,
    /// Up and down counter (center-aligned PWM duty cycle)
    UpAndDown,
}

/// Duty value and polarity for a single channel.
///
/// If the channel has inverted polarity, the output is set high as long as the counter is below the duty value.
#[repr(transparent)]
#[derive(Eq, PartialEq, Clone, Copy)]
pub struct DutyCycle {
    /// The raw duty cycle valuea.
    ///
    /// This has the duty cycle in the lower 15 bits.
    /// The highest bit indicates that the duty cycle has inverted polarity.
    raw: u16,
}

impl DutyCycle {
    /// Make a new duty value with normal polarity.
    ///
    /// The value is truncated to 15 bits.
    ///
    /// The output is set high if the counter is at or above the duty value.
    pub const fn normal(value: u16) -> Self {
        let raw = value & 0x7FFF;
        Self { raw }
    }

    /// Make a new duty cycle with inverted polarity.
    ///
    /// The value is truncated to 15 bits.
    ///
    /// The output is set high if the counter is below the duty value.
    pub const fn inverted(value: u16) -> Self {
        let raw = value | 0x8000;
        Self { raw }
    }

    /// Adjust the polarity of the duty cycle (returns a new object).
    #[must_use = "this function return a new object, it does not modify self"]
    pub const fn with_inverted(self, inverted_polarity: bool) -> Self {
        if inverted_polarity {
            Self::inverted(self.value())
        } else {
            Self::normal(self.value())
        }
    }

    /// Gets the 15-bit value of the duty cycle.
    pub const fn value(&self) -> u16 {
        self.raw & 0x7FFF
    }

    /// Checks if the duty period has inverted polarity.
    ///
    /// If the channel has inverted polarity, the output is set high as long as the counter is below the duty value.
    pub const fn is_inverted(&self) -> bool {
        self.raw & 0x8000 != 0
    }
}

impl core::fmt::Debug for DutyCycle {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        f.debug_struct("DutyCycle")
            .field("value", &self.value())
            .field("inverted", &self.is_inverted())
            .finish()
    }
}

#[cfg(feature = "defmt")]
impl defmt::Format for DutyCycle {
    fn format(&self, f: defmt::Formatter) {
        defmt::write!(
            f,
            "DutyCycle {{ value: {=u16}, inverted: {=bool} }}",
            self.value(),
            self.is_inverted(),
        );
    }
}

/// SimplePwm is the traditional pwm interface you're probably used to, allowing
/// to simply set a duty cycle across up to four channels.
///
/// Per-channel handles implementing [`embedded_hal_1::pwm::SetDutyCycle`] can be obtained with
/// [`ch0`](Self::ch0)..[`ch3`](Self::ch3) (borrowed) or [`split`](Self::split) (owned).
pub struct SimplePwm<'d> {
    r: pac::pwm::Pwm,
    state: &'static State,
    ch0: Option<Flex<'d>>,
    ch1: Option<Flex<'d>>,
    ch2: Option<Flex<'d>>,
    ch3: Option<Flex<'d>>,
}

/// A single channel of a [`SimplePwm`].
///
/// Obtained with [`SimplePwm::ch0`]..[`SimplePwm::ch3`] (borrowing the PWM) or
/// [`SimplePwm::split`] (owning the channel's pin), so channels can be handed to different tasks.
pub struct SimplePwmChannel<'d> {
    r: pac::pwm::Pwm,
    state: &'static State,
    index: usize,
    /// The channel's pin, owned only by channels obtained via [`SimplePwm::split`].
    pin: Option<Flex<'d>>,
    /// Whether this channel owns its share of the PWM and must tear it down on drop.
    is_owned: bool,
}

/// Per-instance PWM state.
///
/// The duty cycle buffer read by EasyDMA has to live in RAM and be shared between the
/// `SimplePwm` and its channel handles, so it lives here rather than in the driver struct.
pub(crate) struct State {
    duty: [AtomicU16; 4],
    /// Number of live owners (either the `SimplePwm`, or the channels it was split into).
    refcount: AtomicU8,
}

impl State {
    pub(crate) const fn new() -> Self {
        Self {
            duty: [const { AtomicU16::new(0) }; 4],
            refcount: AtomicU8::new(0),
        }
    }
}

/// Load the duty cycles from `state` into the PWM.
fn sync_duty_cycles_to_peripheral(r: pac::pwm::Pwm, state: &'static State) {
    // reload ptr in case it was changed
    r.dma().seq(0).ptr().write_value(state.duty.as_ptr() as u32);

    // defensive before seqstart
    compiler_fence(Ordering::SeqCst);

    r.events_seqend(0).write_value(0);

    // tasks_seqstart() doesn't exist in all svds so write its bit instead
    r.tasks_dma().seq(0).start().write_value(1);

    // defensive wait until waveform is loaded after seqstart so set_duty
    // can't be called again while dma is still reading
    if r.enable().read().enable() {
        while r.events_seqend(0).read() == 0 {}
    }
}

/// Disconnect the pin from the PWM. Dropping the `Flex` afterwards puts the pin into high z.
fn disconnect_pin(r: pac::pwm::Pwm, pin: &Option<Flex<'_>>, psel: usize) {
    if pin.is_some() {
        r.psel().out(psel).write_value(DISCONNECTED);
    }
}

impl<'d> SimplePwm<'d> {
    /// Create a new 1-channel PWM
    pub fn new_1ch<T: Instance>(pwm: Peri<'d, T>, ch0: Peri<'d, impl OutPin<T>>, config: SimpleConfig) -> Self {
        Self::new_inner(pwm, Some(Flex::new(ch0)), None, None, None, config)
    }

    /// Create a new 2-channel PWM
    pub fn new_2ch<T: Instance>(
        pwm: Peri<'d, T>,
        ch0: Peri<'d, impl OutPin<T>>,
        ch1: Peri<'d, impl OutPin<T>>,
        config: SimpleConfig,
    ) -> Self {
        Self::new_inner(pwm, Some(Flex::new(ch0)), Some(Flex::new(ch1)), None, None, config)
    }

    /// Create a new 3-channel PWM
    pub fn new_3ch<T: Instance>(
        pwm: Peri<'d, T>,
        ch0: Peri<'d, impl OutPin<T>>,
        ch1: Peri<'d, impl OutPin<T>>,
        ch2: Peri<'d, impl OutPin<T>>,
        config: SimpleConfig,
    ) -> Self {
        Self::new_inner(
            pwm,
            Some(Flex::new(ch0)),
            Some(Flex::new(ch1)),
            Some(Flex::new(ch2)),
            None,
            config,
        )
    }

    /// Create a new 4-channel PWM
    pub fn new_4ch<T: Instance>(
        pwm: Peri<'d, T>,
        ch0: Peri<'d, impl OutPin<T>>,
        ch1: Peri<'d, impl OutPin<T>>,
        ch2: Peri<'d, impl OutPin<T>>,
        ch3: Peri<'d, impl OutPin<T>>,
        config: SimpleConfig,
    ) -> Self {
        Self::new_inner(
            pwm,
            Some(Flex::new(ch0)),
            Some(Flex::new(ch1)),
            Some(Flex::new(ch2)),
            Some(Flex::new(ch3)),
            config,
        )
    }

    fn new_inner<T: Instance>(
        _pwm: Peri<'d, T>,
        mut ch0: Option<Flex<'d>>,
        mut ch1: Option<Flex<'d>>,
        mut ch2: Option<Flex<'d>>,
        mut ch3: Option<Flex<'d>>,
        config: SimpleConfig,
    ) -> Self {
        let r = T::regs();
        let state = T::state();

        let channels = [
            (&mut ch0, config.ch0_drive, config.ch0_idle_level),
            (&mut ch1, config.ch1_drive, config.ch1_idle_level),
            (&mut ch2, config.ch2_drive, config.ch2_idle_level),
            (&mut ch3, config.ch3_drive, config.ch3_idle_level),
        ];
        for (i, (pin, drive, idle_level)) in channels.into_iter().enumerate() {
            if let Some(pin) = &mut *pin {
                pin.set_level(idle_level);
                pin.set_as_output(drive);
            }
            r.psel().out(i).write_value(pin.psel_bits());
        }

        // Reset the shared state, this may be the second time the driver is created.
        for duty in &state.duty {
            duty.store(DutyCycle::normal(0).raw, Ordering::Relaxed);
        }
        state.refcount.store(1, Ordering::Relaxed);

        let pwm = Self {
            r,
            state,
            ch0,
            ch1,
            ch2,
            ch3,
        };

        // Disable all interrupts
        r.intenclr().write(|w| w.0 = 0xFFFF_FFFF);
        r.shorts().write(|_| ());

        // Enable
        r.enable().write(|w| w.set_enable(true));

        r.dma().seq(0).ptr().write_value(state.duty.as_ptr() as u32);
        r.dma().seq(0).maxcnt().write(|w| w.0 = 4 * CNT_UNIT);
        pwmseq(r, 0).refresh().write(|w| w.0 = 0);
        pwmseq(r, 0).enddelay().write(|w| w.0 = 0);

        r.decoder().write(|w| {
            w.set_load(vals::Load::Individual);
            w.set_mode(vals::Mode::RefreshCount);
        });
        r.mode().write(|w| match config.counter_mode {
            CounterMode::UpAndDown => w.set_updown(vals::Updown::UpAndDown),
            CounterMode::Up => w.set_updown(vals::Updown::Up),
        });
        r.prescaler()
            .write(|w| w.set_prescaler(vals::Prescaler::from_bits(config.prescaler as u8)));
        r.countertop().write(|w| w.set_countertop(config.max_duty));
        r.loop_().write(|w| w.set_cnt(vals::LoopCnt::Disabled));

        pwm
    }

    fn channel(&mut self, index: usize) -> SimplePwmChannel<'_> {
        SimplePwmChannel {
            r: self.r,
            state: self.state,
            index,
            pin: None,
            is_owned: false,
        }
    }

    /// Borrow channel 0.
    pub fn ch0(&mut self) -> SimplePwmChannel<'_> {
        self.channel(0)
    }

    /// Borrow channel 1.
    pub fn ch1(&mut self) -> SimplePwmChannel<'_> {
        self.channel(1)
    }

    /// Borrow channel 2.
    pub fn ch2(&mut self) -> SimplePwmChannel<'_> {
        self.channel(2)
    }

    /// Borrow channel 3.
    pub fn ch3(&mut self) -> SimplePwmChannel<'_> {
        self.channel(3)
    }

    /// Split the PWM into its channels, consuming the driver.
    ///
    /// A channel is returned for every pin the PWM was created with. The PWM is disabled
    /// once all the returned channels have been dropped.
    #[allow(clippy::type_complexity)]
    pub fn split(
        mut self,
    ) -> (
        Option<SimplePwmChannel<'d>>,
        Option<SimplePwmChannel<'d>>,
        Option<SimplePwmChannel<'d>>,
        Option<SimplePwmChannel<'d>>,
    ) {
        let r = self.r;
        let state = self.state;
        let pins = [self.ch0.take(), self.ch1.take(), self.ch2.take(), self.ch3.take()];
        // The channels take over ownership of the PWM, so `Drop` must not run for `self`.
        core::mem::forget(self);

        let count = pins.iter().filter(|p| p.is_some()).count();
        state.refcount.store(count as u8, Ordering::Relaxed);

        let channel = |index: usize, pin: Option<Flex<'d>>| {
            pin.map(|pin| SimplePwmChannel {
                r,
                state,
                index,
                pin: Some(pin),
                is_owned: true,
            })
        };
        let [ch0, ch1, ch2, ch3] = pins;
        (channel(0, ch0), channel(1, ch1), channel(2, ch2), channel(3, ch3))
    }

    /// Returns the enable state of the pwm counter
    #[inline(always)]
    pub fn is_enabled(&self) -> bool {
        self.r.enable().read().enable()
    }

    /// Enables the PWM generator.
    #[inline(always)]
    pub fn enable(&mut self) {
        self.r.enable().write(|w| w.set_enable(true));
    }

    /// Disables the PWM generator. Does NOT clear the last duty cycle from the pin.
    #[inline(always)]
    pub fn disable(&mut self) {
        self.r.enable().write(|w| w.set_enable(false));
    }

    /// Returns the current duty cycles of all channels.
    pub fn duties(&self) -> [DutyCycle; 4] {
        self.state.duty.each_ref().map(|d| DutyCycle {
            raw: d.load(Ordering::Relaxed),
        })
    }

    /// Sets the duty cycle (15 bit) and polarity for all PWM channels.
    ///
    /// You can safely set the duty cycle of disabled PWM channels.
    ///
    /// When using this function, a single DMA transfer sets all the duty cycles.
    /// If you call [`SimplePwmChannel::set_duty()`] multiple times,
    /// each duty cycle will be set by a separate DMA transfer.
    pub fn set_all_duties(&mut self, duty: [DutyCycle; 4]) {
        for (d, duty) in self.state.duty.iter().zip(duty) {
            d.store(duty.raw, Ordering::Relaxed);
        }
        sync_duty_cycles_to_peripheral(self.r, self.state);
    }

    /// Sets the PWM clock prescaler.
    #[inline(always)]
    pub fn set_prescaler(&mut self, div: Prescaler) {
        self.r
            .prescaler()
            .write(|w| w.set_prescaler(vals::Prescaler::from_bits(div as u8)));
    }

    /// Gets the PWM clock prescaler.
    #[inline(always)]
    pub fn prescaler(&self) -> Prescaler {
        match self.r.prescaler().read().prescaler().to_bits() {
            0 => Prescaler::Div1,
            1 => Prescaler::Div2,
            2 => Prescaler::Div4,
            3 => Prescaler::Div8,
            4 => Prescaler::Div16,
            5 => Prescaler::Div32,
            6 => Prescaler::Div64,
            7 => Prescaler::Div128,
            _ => unreachable!(),
        }
    }

    /// Sets the maximum duty cycle value.
    #[inline(always)]
    pub fn set_max_duty(&mut self, duty: u16) {
        self.r.countertop().write(|w| w.set_countertop(duty.min(32767u16)));
    }

    /// Returns the maximum duty cycle value.
    #[inline(always)]
    pub fn max_duty(&self) -> u16 {
        self.r.countertop().read().countertop()
    }

    /// Sets the PWM output frequency, by adjusting the maximum duty cycle value.
    ///
    /// The current prescaler limits the range of reachable frequencies: with `Div1`
    /// the lowest is about 489 Hz, with `Div128` about 3.8 Hz. Set the prescaler first
    /// for low frequencies.
    #[inline(always)]
    pub fn set_frequency(&mut self, freq: Hertz) {
        let clk = PWM_CLK_HZ >> (self.prescaler() as u8);
        let duty = clk / freq.0;
        self.set_max_duty(duty.min(32767) as u16);
    }

    /// Returns the PWM output frequency.
    #[inline(always)]
    pub fn frequency(&self) -> Hertz {
        let clk = PWM_CLK_HZ >> (self.prescaler() as u8);
        let max_duty = self.max_duty() as u32;
        Hertz(clk / max_duty)
    }

    /// Sets the PWM-Channel0 output drive strength
    #[inline(always)]
    pub fn set_ch0_drive(&mut self, drive: OutputDrive) {
        if let Some(pin) = &mut self.ch0 {
            pin.set_as_output(drive);
        }
    }

    /// Sets the PWM-Channel1 output drive strength
    #[inline(always)]
    pub fn set_ch1_drive(&mut self, drive: OutputDrive) {
        if let Some(pin) = &mut self.ch1 {
            pin.set_as_output(drive);
        }
    }

    /// Sets the PWM-Channel2 output drive strength
    #[inline(always)]
    pub fn set_ch2_drive(&mut self, drive: OutputDrive) {
        if let Some(pin) = &mut self.ch2 {
            pin.set_as_output(drive);
        }
    }

    /// Sets the PWM-Channel3 output drive strength
    #[inline(always)]
    pub fn set_ch3_drive(&mut self, drive: OutputDrive) {
        if let Some(pin) = &mut self.ch3 {
            pin.set_as_output(drive);
        }
    }

    /// Returns reference to `Seq0 Start` task endpoint for PPI.
    /// # Safety
    ///
    /// Interacting with the sequence while it runs puts it in an unknown state
    #[inline(always)]
    pub unsafe fn task_start_seq0(&self) -> Task<'d> {
        Task::from_reg(self.r.tasks_dma().seq(0).start())
    }

    /// Returns reference to `Seq1 Started` task endpoint for PPI.
    /// # Safety
    ///
    /// Interacting with the sequence while it runs puts it in an unknown state
    #[inline(always)]
    pub unsafe fn task_start_seq1(&self) -> Task<'d> {
        Task::from_reg(self.r.tasks_dma().seq(1).start())
    }

    /// Returns reference to `NextStep` task endpoint for PPI.
    /// # Safety
    ///
    /// Interacting with the sequence while it runs puts it in an unknown state
    #[inline(always)]
    pub unsafe fn task_next_step(&self) -> Task<'d> {
        Task::from_reg(self.r.tasks_nextstep())
    }

    /// Returns reference to `Stop` task endpoint for PPI.
    /// # Safety
    ///
    /// Interacting with the sequence while it runs puts it in an unknown state
    #[inline(always)]
    pub unsafe fn task_stop(&self) -> Task<'d> {
        Task::from_reg(self.r.tasks_stop())
    }
}

impl<'a> Drop for SimplePwm<'a> {
    fn drop(&mut self) {
        let r = self.r;

        self.disable();

        disconnect_pin(r, &self.ch0, 0);
        disconnect_pin(r, &self.ch1, 1);
        disconnect_pin(r, &self.ch2, 2);
        disconnect_pin(r, &self.ch3, 3);
    }
}

impl<'d> SimplePwmChannel<'d> {
    /// Returns the current duty cycle of the channel.
    pub fn duty(&self) -> DutyCycle {
        DutyCycle {
            raw: self.state.duty[self.index].load(Ordering::Relaxed),
        }
    }

    /// Sets the duty cycle (15 bit) and polarity of the channel.
    pub fn set_duty(&mut self, duty: DutyCycle) {
        self.state.duty[self.index].store(duty.raw, Ordering::Relaxed);
        sync_duty_cycles_to_peripheral(self.r, self.state);
    }

    /// Returns the maximum duty cycle value.
    pub fn max_duty_cycle(&self) -> u16 {
        self.r.countertop().read().countertop()
    }

    /// Sets the output drive strength of the channel's pin.
    ///
    /// Does nothing for a channel obtained via [`SimplePwm::ch0`]..[`SimplePwm::ch3`] whose
    /// pin is still owned by the [`SimplePwm`]; use [`SimplePwm::set_ch0_drive`] etc. instead.
    pub fn set_drive(&mut self, drive: OutputDrive) {
        if let Some(pin) = &mut self.pin {
            pin.set_as_output(drive);
        }
    }
}

impl<'d> Drop for SimplePwmChannel<'d> {
    fn drop(&mut self) {
        if !self.is_owned {
            return;
        }

        disconnect_pin(self.r, &self.pin, self.index);

        if self.state.refcount.fetch_sub(1, Ordering::Relaxed) == 1 {
            // Last owner: disable the PWM.
            self.r.enable().write(|w| w.set_enable(false));
        }
    }
}

impl<'d> embedded_hal_1::pwm::ErrorType for SimplePwmChannel<'d> {
    type Error = Infallible;
}

impl<'d> embedded_hal_1::pwm::SetDutyCycle for SimplePwmChannel<'d> {
    fn max_duty_cycle(&self) -> u16 {
        self.max_duty_cycle()
    }

    /// Sets the duty cycle, as the number of counter ticks the output is high per period.
    ///
    /// This uses the [`DutyCycle::inverted`] polarity so that `0` is fully off and
    /// [`max_duty_cycle`](Self::max_duty_cycle) is fully on.
    fn set_duty_cycle(&mut self, duty: u16) -> Result<(), Self::Error> {
        self.set_duty(DutyCycle::inverted(duty.min(self.max_duty_cycle())));
        Ok(())
    }
}

pub(crate) trait SealedInstance {
    fn regs() -> pac::pwm::Pwm;
    fn state() -> &'static State;
}

/// PWM peripheral instance.
#[allow(private_bounds)]
pub trait Instance: SealedInstance + PeripheralType + 'static {
    /// Interrupt for this peripheral.
    type Interrupt: interrupt::typelevel::Interrupt;
}

pin_trait!(
    /// PWM output pin trait.
    OutPin,
    Instance
);

macro_rules! impl_pwm {
    ($type:ident, $pac_type:ident, $irq:ident) => {
        impl crate::pwm::SealedInstance for peripherals::$type {
            fn regs() -> pac::pwm::Pwm {
                pac::$pac_type
            }
            fn state() -> &'static crate::pwm::State {
                static STATE: crate::pwm::State = crate::pwm::State::new();
                &STATE
            }
        }
        impl crate::pwm::Instance for peripherals::$type {
            type Interrupt = crate::interrupt::typelevel::$irq;
        }
    };
}
