//! Programmable logic array (PLAY)

use embassy_hal_internal::{Peri, PeripheralType};
use stm32_metapac::play::vals::{CkSel, FiltcfgEdgedet, InSel, OutSel};

use crate::gpio::{self, AfType, Flex};
use crate::rcc::{self, RccPeripheral};

/// Identity masks for every LUT input.
///
/// `A` is the first input to a LUT, `B` the second and so on.
///
/// Combine these identity functions to obtain the function you want, for example:
///
/// - `A | B` produces `f(a, b, c, d) = a | b`
/// - `A & B | C` produces `f(a, b, c, d) = a & b | c`
pub mod lut {
    // Set bit at addresses where the address itself has the input:th bit set
    const fn calc_mask(input: u8) -> u16 {
        let input_mask = 1 << input;
        let mut result = 0;
        let mut address = 0;
        while address < 16 {
            let is_set = (address & input_mask) != 0;
            result |= (is_set as u16) << address;
            address += 1;
        }
        result
    }

    /// Identity function for input a: `f(a, b, c, d) = a`
    ///
    /// Combine with the other identity functions to obtain the function you want
    /// See [super::lut] for more info
    pub const A: u16 = calc_mask(0);
    /// Identity function for input b: `f(a, b, c, d) = b`
    ///
    /// Combine with the other identity functions to obtain the function you want
    /// See [super::lut] for more info
    pub const B: u16 = calc_mask(1);
    /// Identity function for input c: `f(a, b, c, d) = c`
    ///
    /// Combine with the other identity functions to obtain the function you want
    /// See [super::lut] for more info
    pub const C: u16 = calc_mask(2);
    /// Identity function for input d: `f(a, b, c, d) = d`
    ///
    /// Combine with the other identity functions to obtain the function you want
    /// See [super::lut] for more info
    pub const D: u16 = calc_mask(3);
}

/// Builder for setting up a PLAY driver
pub struct Builder<'d, T: Instance> {
    play: Peri<'d, T>,
    input_cfgs: [Option<InputCfg<'d>>; 16],
    lut_cfgs: [Option<LutCfg>; 16],
    output_cfgs: [Option<OutCfg<'d>>; 16],
    needs_clock: bool,
}

/// Input configuration
#[derive(Copy, Clone)]
pub struct InputConfig {
    /// Minimum pulse width
    ///
    /// Pulses shorter than this many PLAY clock cycles are ignored, 0 disables the filter
    min_pulse_width: u8,

    // TODO: expose
    /// Edge detector mode
    edge_detection: FiltcfgEdgedet,
}

impl InputConfig {
    /// Not synchronized to the PLAY clock: only the direct output of LUTs using this input can be used
    pub fn direct_unfiltered() -> Self {
        Self {
            min_pulse_width: 0, // 0: Filter bypassed
            edge_detection: FiltcfgEdgedet::Bypassed,
        }
    }

    /// Synchronize the input to the PLAY clock and ignore pulses shorter than `cycles` clock cycles
    ///
    /// 0 disables both, same as [Self::direct_unfiltered]
    pub fn with_min_pulse_width(cycles: u8) -> Self {
        Self {
            min_pulse_width: cycles,
            edge_detection: FiltcfgEdgedet::Bypassed,
        }
    }

    fn is_synced(&self) -> bool {
        // If both edge detector and filter are bypassed, the input must only be used to drive purely combinatorial logic.
        self.min_pulse_width > 0 || !matches!(self.edge_detection, FiltcfgEdgedet::Bypassed)
    }
}

struct InputCfg<'d> {
    config: InputConfig,
    // RM0514 Rev 1 Table 202. PLAY1 logic array input n signal selection
    premux: u8,
    pin: Option<Flex<'d>>,
}

struct LutCfg {
    lut: u16,
    sel: [InSel; 4],
}

struct OutCfg<'d> {
    sel: OutSel,
    pin: Option<OutPinCfg<'d>>,
}

struct OutPinCfg<'d> {
    pin: Flex<'d>,
    af_num: u8,
    output_type: gpio::OutputType,
    speed: gpio::Speed,
}

impl<'d, T: Instance> Builder<'d, T> {
    /// Create a builder for setting up a PLAY driver
    pub fn new(play: Peri<'d, T>) -> Self {
        Self {
            play,
            input_cfgs: [const { None }; 16],
            lut_cfgs: [const { None }; 16],
            output_cfgs: [const { None }; 16],
            needs_clock: false,
        }
    }

    /// Configure an input pin
    pub fn input_pin<CH: PlayChannel>(
        &mut self,
        pin: Peri<'d, impl InputPin<T, CH>>,
        pull: gpio::Pull,
        config: InputConfig,
    ) -> Input {
        let n = CH::CHANNEL as usize;
        assert!(self.input_cfgs[n].is_none(), "PLAY input {} is already in use", n);

        self.needs_clock |= config.is_synced();

        self.input_cfgs[n] = Some(InputCfg {
            config,
            premux: 0, // 0 is external pin
            pin: new_pin!(pin, gpio::AfType::input(pull)),
        });

        Input {
            input: InputInner::Other(CH::CHANNEL.in_sel_pin()),
            is_synced: config.is_synced(),
        }
    }

    /// Set up output pin connected to lookup table's registered output
    ///
    /// Can also be used for internal connections
    ///
    /// Panics if the lookup table has unsynchronized inputs, see [InputConfig]
    pub fn output_pin_registered<CH: PlayChannel>(
        &mut self,
        lut: Lut,
        pin: Peri<'d, impl OutputPin<T, CH>>,
        output_type: gpio::OutputType,
        speed: gpio::Speed,
    ) {
        assert!(
            lut.is_synced,
            "A LUT with one or more unsynced inputs can only be used in direct mode"
        );
        self.needs_clock = true;
        self.output_pin(lut, pin, output_type, speed, true);
    }

    /// Set up output pin connected to lookup table's direct output
    ///
    /// Can also be used for internal connections
    pub fn output_pin_direct<CH: PlayChannel>(
        &mut self,
        lut: Lut,
        pin: Peri<'d, impl OutputPin<T, CH>>,
        output_type: gpio::OutputType,
        speed: gpio::Speed,
    ) {
        self.output_pin(lut, pin, output_type, speed, false);
    }

    fn output_pin<CH: PlayChannel>(
        &mut self,
        lut: Lut,
        pin: Peri<'d, impl OutputPin<T, CH>>,
        output_type: gpio::OutputType,
        speed: gpio::Speed,
        is_registered: bool,
    ) {
        let n = CH::CHANNEL as usize;
        assert!(self.output_cfgs[n].is_none(), "PLAY output {} is already in use", n);

        let sel = lut.lut_num.out_sel_lut(is_registered);

        let af_num = pin.af_num();
        let pin = Flex::new(pin);
        self.output_cfgs[n] = Some(OutCfg {
            sel,
            pin: Some(OutPinCfg {
                pin,
                af_num,
                output_type,
                speed,
            }),
        });
    }

    /// Set up an output without a pin, connected to lookup table's registered output
    ///
    /// Other peripherals can select it as a trigger or an input
    ///
    /// Panics if the lookup table has unsynchronized inputs, see [InputConfig]
    pub fn output_internal_registered(&mut self, lut: Lut, output_ch: Channel) {
        assert!(
            lut.is_synced,
            "A LUT with one or more unsynced inputs can only be used in direct mode"
        );
        self.needs_clock = true;
        self.output_internal(lut, output_ch, true);
    }

    /// Set up an output without a pin, connected to lookup table's direct output
    ///
    /// Other peripherals can select it as a trigger or an input
    pub fn output_internal_direct(&mut self, lut: Lut, output_ch: Channel) {
        self.output_internal(lut, output_ch, false);
    }

    fn output_internal(&mut self, lut: Lut, output_ch: Channel, is_registered: bool) {
        let n = output_ch as usize;
        assert!(self.output_cfgs[n].is_none(), "PLAY output {} is already in use", n);

        let sel = lut.lut_num.out_sel_lut(is_registered);
        self.output_cfgs[n] = Some(OutCfg { sel, pin: None });
    }

    /// Set up lookup table `lut_num`
    ///
    /// Use the constants in [lut] to construct the LUT function.
    ///
    /// For example:
    ///
    /// ```rust,ignore
    /// let a = ...;
    /// let b = ...;
    /// builder.lut(Channel::Ch0, a, b, Input::dont_care(), Input::dont_care(), lut::A | lut::B);
    /// ```
    ///
    /// would produce a LUT that computes: `f(a, b, c, d) = a | b`
    ///
    /// Use [Input::dont_care] for unused inputs and [Input::itself_direct]/[Input::itself_registered] for latches.
    ///
    /// # Chaining LUTs
    ///
    /// The 16 LUTs available in the PLAY peripheral are ordered in 4 rows and 4 columns.
    ///
    /// |   |   |   |   |
    /// |---|---|---|---|
    /// | 0 | 1 | 2 | 3 |
    /// | 4 | 5 | 6 | 7 |
    /// | 8 | 9 | 10| 11|
    /// | 12| 13| 14| 15|
    ///
    /// The **direct** output of a LUT can only be used as input to LUTs in a column further to the right. For example,
    /// LUT0 can be one of LUT13's inputs, but LUT1 can not be one of LUT0's inputs. This restriction does not apply to
    /// the registered outputs.
    ///
    /// Example with chained LUTs for computing `f(a, b, c, d, e) = ((a | b) & (c | d)) & !e`
    ///
    /// ```rust,ignore
    /// let lut0_out = builder.lut(Channel::Ch0, a, b, c, d, (lut::A | lut::B) & (lut::C | lut::D)).direct();
    /// builder.lut(Channel::Ch1, lut0_out, e, Input::dont_care(), Input::dont_care(), lut::A & !lut::B);
    /// ```
    pub fn lut(&mut self, lut_num: Channel, in_a: Input, in_b: Input, in_c: Input, in_d: Input, lut: u16) -> Lut {
        let mut resolve_input = |input: Input| {
            let dst = lut_num as u8;
            let (src, is_registered) = match input.input {
                InputInner::Itself { is_registered } => {
                    self.needs_clock |= is_registered;
                    return lut_num.in_sel_lut(is_registered);
                }
                InputInner::Lut { lut_num, is_registered } => {
                    self.needs_clock |= is_registered;
                    (lut_num, is_registered)
                }
                InputInner::Other(x) => return x,
            };

            // LUTs are structured in 4 rows and 4 columns. The first row is 0, 1, 2 and 3.
            // LUTs can only have another LUT's *direct* output as input if the input is left of the destination.
            let dst_col = dst % 4;
            let src_col = src as u8 % 4;
            assert!(
                is_registered || src_col < dst_col,
                "the direct output of LUT{} can only go to LUTs to the right of it, not LUT{}",
                src as u8,
                dst
            );
            src.in_sel_lut(is_registered)
        };
        let is_itself_registered = |src: Input| match src.input {
            InputInner::Itself { is_registered } => is_registered,
            _ => false,
        };

        let has_unsynced_input = !in_a.is_synced || !in_b.is_synced || !in_c.is_synced || !in_d.is_synced;
        let uses_own_register = is_itself_registered(in_a)
            || is_itself_registered(in_b)
            || is_itself_registered(in_c)
            || is_itself_registered(in_d);
        assert!(
            !(has_unsynced_input && uses_own_register),
            "A LUT with unsynced inputs can not use its own registered output as an input"
        );

        let in_a = resolve_input(in_a);
        let in_b = resolve_input(in_b);
        let in_c = resolve_input(in_c);
        let in_d = resolve_input(in_d);

        assert!(
            self.lut_cfgs[lut_num as usize].is_none(),
            "PLAY LUT{} is already in use",
            lut_num as u8
        );
        self.lut_cfgs[lut_num as usize] = Some(LutCfg {
            sel: [in_a, in_b, in_c, in_d],
            lut,
        });

        Lut {
            lut_num,
            is_synced: !has_unsynced_input,
        }
    }

    /// Construct PLAY driver
    ///
    /// Panics if synchronized inputs or registered outputs are used and the PLAY clock is not running
    pub fn build(mut self) -> Play<'d, T> {
        rcc::enable_and_reset::<T>();
        if self.needs_clock {
            let _ = rcc::frequency::<T>(); // panic if the PLAY clock is off
        }

        T::regs().cfgcr().write(|w| w.set_unlock(true));
        for (out_idx, cfg) in self.output_cfgs.iter().enumerate() {
            if let Some(cfg) = cfg {
                T::regs().outcfg(out_idx).write(|w| w.set_sel(cfg.sel));
            }
        }

        for (input_idx, cfg) in self.input_cfgs.iter().enumerate() {
            let Some(input) = cfg else {
                continue;
            };
            T::regs().filtcfg(input_idx).write(|w| {
                w.set_width(input.config.min_pulse_width);
                w.set_edgedet(input.config.edge_detection);
                w.set_premuxsel(input.premux);
            });
        }

        // Iterate columns left to right
        // to ensure chained LUTs (direct mode) are configured with the sources
        // before their destination LUTs to prevent glitches
        for col in 0..4 {
            for row in 0..4 {
                let lut_idx = row * 4 + col;
                let Some(cfg) = &self.lut_cfgs[lut_idx] else {
                    continue;
                };
                T::regs().lecfg2(lut_idx).write(|w| {
                    w.set_ck_sel(CkSel::Always);

                    for (i, in_sel) in cfg.sel.into_iter().enumerate() {
                        w.set_in_sel(i, in_sel);
                    }
                });
                T::regs().lecfg1(lut_idx).write(|w| w.set_lut(cfg.lut));
            }
        }

        T::regs().cfgcr().write(|w| w.set_unlock(false));

        // Connect outputs by setting AF mode only once everything else is set up to avoid glitches
        for cfg in self.output_cfgs.iter_mut().flatten().filter_map(|cfg| cfg.pin.as_mut()) {
            cfg.pin
                .set_as_af_unchecked(cfg.af_num, AfType::output(cfg.output_type, cfg.speed));
        }

        let _inputs = self.input_cfgs.map(|c| c.and_then(|c| c.pin));
        let _outputs = self.output_cfgs.map(|c| c.and_then(|c| c.pin.map(|p| p.pin)));
        Play {
            _play: self.play,
            _inputs,
            _outputs,
        }
    }
}

/// Driver for PLAY peripheral
///
/// Created by [Builder::build].
pub struct Play<'d, T: Instance> {
    _play: Peri<'d, T>,
    _inputs: [Option<Flex<'d>>; 16],
    _outputs: [Option<Flex<'d>>; 16],
}

impl<'d, T: Instance> Play<'d, T> {
    /// Set all selected software inputs to 1
    ///
    /// Leave all other values as is. The change reaches the LUTs after a few PLAY clock cycles.
    ///
    /// Panics if the PLAY clock is not running
    pub fn set_sw_inputs(&mut self, sw_inputs: Channels) {
        self.wait_sw_inputs_writable();

        T::regs().swinset().write(|w| {
            for n in 0..16 {
                w.set_swin(n, sw_inputs.bits() & (1 << n) != 0);
            }
        });
    }

    /// Clear all selected software inputs to 0
    ///
    /// Leave all other values as is. The change reaches the LUTs after a few PLAY clock cycles.
    ///
    /// Panics if the PLAY clock is not running
    pub fn clear_sw_inputs(&mut self, sw_inputs: Channels) {
        self.wait_sw_inputs_writable();

        T::regs().swinclr().write(|w| {
            for n in 0..16 {
                w.set_swin(n, sw_inputs.bits() & (1 << n) != 0);
            }
        })
    }

    /// Wait until the software inputs can be written
    fn wait_sw_inputs_writable(&self) {
        let _ = rcc::frequency::<T>(); // panic if the PLAY clock is off

        // The hardware ignores writes while an earlier one is pending
        while T::regs().msr().read().swinwbfs() {}
    }

    /// Read status of registered outputs
    ///
    /// Use [Self::direct_outputs] for LUTs with unsynchronized inputs, their registered outputs are not reliable.
    ///
    /// Panics if the PLAY clock is not running
    pub fn registered_outputs(&self) -> Channels {
        let _ = rcc::frequency::<T>();

        let out = T::regs().osr().read();
        let mut res = Channels::empty();
        for n in 0..16 {
            res.set(Channels::from_bits_truncate(1 << n), out.leoutr(n));
        }
        res
    }

    /// Read status of direct outputs
    pub fn direct_outputs(&self) -> Channels {
        let out = T::regs().osr().read();
        let mut res = Channels::empty();
        for n in 0..16 {
            res.set(Channels::from_bits_truncate(1 << n), out.leoutd(n));
        }
        res
    }
}

impl<'d, T: Instance> Drop for Play<'d, T> {
    fn drop(&mut self) {
        rcc::disable::<T>();
    }
}

/// Lookup table input
///
/// See [Builder::input_pin] for how to create one from an external pin
#[derive(Copy, Clone)]
pub struct Input {
    input: InputInner,
    is_synced: bool,
}

#[derive(Copy, Clone)]
enum InputInner {
    /// The LUT to be configured will use itself as its input
    Itself { is_registered: bool },
    /// A LUT
    Lut { lut_num: Channel, is_registered: bool },
    /// The LUT to be configured will use another input (not a LUT)
    Other(InSel),
}

impl Input {
    /// When using this as an argument to [Builder::lut], the LUT will use its own direct output as input
    pub fn itself_direct() -> Self {
        Self {
            input: InputInner::Itself { is_registered: false },
            is_synced: true, // Does not *add* anything unsynced
        }
    }

    /// When using this as an argument to [Builder::lut], the LUT will use its own registered output as input
    pub fn itself_registered() -> Self {
        Self {
            input: InputInner::Itself { is_registered: true },
            is_synced: true,
        }
    }

    /// Create a new [Input] for when the input to a lookup table is not used
    pub fn dont_care() -> Input {
        Input::sw_input(Channel::Ch0)
    }

    /// Create a new [Input] connected to a software input
    pub fn sw_input(ch: Channel) -> Input {
        Input {
            input: InputInner::Other(ch.in_sel_sw()),
            is_synced: true,
        }
    }
}

/// Handle to a lookup table
///
/// Call [Lut::registered] or [Lut::direct] to convert into an [Input] when chaining lookup tables.
/// See [Builder::lut] for more info.
/// Can also be used for [Builder::output_pin_registered]/[Builder::output_pin_direct] when setting up an output pin.
#[derive(Copy, Clone)]
pub struct Lut {
    lut_num: Channel,
    /// Has only synced inputs
    is_synced: bool,
}

impl Lut {
    /// Get a handle to this lookup table's registered output
    ///
    /// Panics if the lookup table has unsynchronized inputs, see [InputConfig]
    pub fn registered(self) -> Input {
        assert!(
            self.is_synced,
            "A LUT with one or more unsynced inputs can only be used in direct mode"
        );
        Input {
            input: InputInner::Lut {
                lut_num: self.lut_num,
                is_registered: true,
            },
            is_synced: true,
        }
    }

    /// Get a handle to this lookup table's direct output
    pub fn direct(self) -> Input {
        Input {
            input: InputInner::Lut {
                lut_num: self.lut_num,
                is_registered: false,
            },
            is_synced: self.is_synced, // Synced if all inputs are
        }
    }
}

/// Enum for channels
#[derive(Copy, Clone)]
pub enum Channel {
    /// Channel 0
    Ch0,
    /// Channel 1
    Ch1,
    /// Channel 2
    Ch2,
    /// Channel 3
    Ch3,
    /// Channel 4
    Ch4,
    /// Channel 5
    Ch5,
    /// Channel 6
    Ch6,
    /// Channel 7
    Ch7,
    /// Channel 8
    Ch8,
    /// Channel 9
    Ch9,
    /// Channel 10
    Ch10,
    /// Channel 11
    Ch11,
    /// Channel 12
    Ch12,
    /// Channel 13
    Ch13,
    /// Channel 14
    Ch14,
    /// Channel 15
    Ch15,
}

impl Channel {
    /// Input pin as LUT input
    fn in_sel_pin(self) -> InSel {
        match self {
            Channel::Ch0 => InSel::In0,
            Channel::Ch1 => InSel::In1,
            Channel::Ch2 => InSel::In2,
            Channel::Ch3 => InSel::In3,
            Channel::Ch4 => InSel::In4,
            Channel::Ch5 => InSel::In5,
            Channel::Ch6 => InSel::In6,
            Channel::Ch7 => InSel::In7,
            Channel::Ch8 => InSel::In8,
            Channel::Ch9 => InSel::In9,
            Channel::Ch10 => InSel::In10,
            Channel::Ch11 => InSel::In11,
            Channel::Ch12 => InSel::In12,
            Channel::Ch13 => InSel::In13,
            Channel::Ch14 => InSel::In14,
            Channel::Ch15 => InSel::In15,
        }
    }

    /// Software input as LUT input
    fn in_sel_sw(self) -> InSel {
        match self {
            Channel::Ch0 => InSel::Swin0,
            Channel::Ch1 => InSel::Swin1,
            Channel::Ch2 => InSel::Swin2,
            Channel::Ch3 => InSel::Swin3,
            Channel::Ch4 => InSel::Swin4,
            Channel::Ch5 => InSel::Swin5,
            Channel::Ch6 => InSel::Swin6,
            Channel::Ch7 => InSel::Swin7,
            Channel::Ch8 => InSel::Swin8,
            Channel::Ch9 => InSel::Swin9,
            Channel::Ch10 => InSel::Swin10,
            Channel::Ch11 => InSel::Swin11,
            Channel::Ch12 => InSel::Swin12,
            Channel::Ch13 => InSel::Swin13,
            Channel::Ch14 => InSel::Swin14,
            Channel::Ch15 => InSel::Swin15,
        }
    }

    /// LUT output as LUT input
    fn in_sel_lut(self, is_registered: bool) -> InSel {
        match (is_registered, self) {
            (false, Channel::Ch0) => InSel::Leoutd0,
            (false, Channel::Ch1) => InSel::Leoutd1,
            (false, Channel::Ch2) => InSel::Leoutd2,
            (false, Channel::Ch3) => InSel::Leoutd3,
            (false, Channel::Ch4) => InSel::Leoutd4,
            (false, Channel::Ch5) => InSel::Leoutd5,
            (false, Channel::Ch6) => InSel::Leoutd6,
            (false, Channel::Ch7) => InSel::Leoutd7,
            (false, Channel::Ch8) => InSel::Leoutd8,
            (false, Channel::Ch9) => InSel::Leoutd9,
            (false, Channel::Ch10) => InSel::Leoutd10,
            (false, Channel::Ch11) => InSel::Leoutd11,
            (false, Channel::Ch12) => InSel::Leoutd12,
            (false, Channel::Ch13) => InSel::Leoutd13,
            (false, Channel::Ch14) => InSel::Leoutd14,
            (false, Channel::Ch15) => InSel::Leoutd15,

            (true, Channel::Ch0) => InSel::Leoutr0,
            (true, Channel::Ch1) => InSel::Leoutr1,
            (true, Channel::Ch2) => InSel::Leoutr2,
            (true, Channel::Ch3) => InSel::Leoutr3,
            (true, Channel::Ch4) => InSel::Leoutr4,
            (true, Channel::Ch5) => InSel::Leoutr5,
            (true, Channel::Ch6) => InSel::Leoutr6,
            (true, Channel::Ch7) => InSel::Leoutr7,
            (true, Channel::Ch8) => InSel::Leoutr8,
            (true, Channel::Ch9) => InSel::Leoutr9,
            (true, Channel::Ch10) => InSel::Leoutr10,
            (true, Channel::Ch11) => InSel::Leoutr11,
            (true, Channel::Ch12) => InSel::Leoutr12,
            (true, Channel::Ch13) => InSel::Leoutr13,
            (true, Channel::Ch14) => InSel::Leoutr14,
            (true, Channel::Ch15) => InSel::Leoutr15,
        }
    }

    /// LUT output as PLAY output
    fn out_sel_lut(self, is_registered: bool) -> OutSel {
        match (is_registered, self) {
            (false, Channel::Ch0) => OutSel::Leoutd0,
            (false, Channel::Ch1) => OutSel::Leoutd1,
            (false, Channel::Ch2) => OutSel::Leoutd2,
            (false, Channel::Ch3) => OutSel::Leoutd3,
            (false, Channel::Ch4) => OutSel::Leoutd4,
            (false, Channel::Ch5) => OutSel::Leoutd5,
            (false, Channel::Ch6) => OutSel::Leoutd6,
            (false, Channel::Ch7) => OutSel::Leoutd7,
            (false, Channel::Ch8) => OutSel::Leoutd8,
            (false, Channel::Ch9) => OutSel::Leoutd9,
            (false, Channel::Ch10) => OutSel::Leoutd10,
            (false, Channel::Ch11) => OutSel::Leoutd11,
            (false, Channel::Ch12) => OutSel::Leoutd12,
            (false, Channel::Ch13) => OutSel::Leoutd13,
            (false, Channel::Ch14) => OutSel::Leoutd14,
            (false, Channel::Ch15) => OutSel::Leoutd15,

            (true, Channel::Ch0) => OutSel::Leoutr0,
            (true, Channel::Ch1) => OutSel::Leoutr1,
            (true, Channel::Ch2) => OutSel::Leoutr2,
            (true, Channel::Ch3) => OutSel::Leoutr3,
            (true, Channel::Ch4) => OutSel::Leoutr4,
            (true, Channel::Ch5) => OutSel::Leoutr5,
            (true, Channel::Ch6) => OutSel::Leoutr6,
            (true, Channel::Ch7) => OutSel::Leoutr7,
            (true, Channel::Ch8) => OutSel::Leoutr8,
            (true, Channel::Ch9) => OutSel::Leoutr9,
            (true, Channel::Ch10) => OutSel::Leoutr10,
            (true, Channel::Ch11) => OutSel::Leoutr11,
            (true, Channel::Ch12) => OutSel::Leoutr12,
            (true, Channel::Ch13) => OutSel::Leoutr13,
            (true, Channel::Ch14) => OutSel::Leoutr14,
            (true, Channel::Ch15) => OutSel::Leoutr15,
        }
    }
}

bitflags::bitflags! {
    /// Set of channels
    ///
    /// Used with [Play::set_sw_inputs]/[Play::clear_sw_inputs] and returned by [Play::registered_outputs]/[Play::direct_outputs]
    #[derive(Copy, Clone, Debug, PartialEq, Eq)]
    pub struct Channels: u16 {
        /// Channel 0
        const CH0 = 1 << 0;
        /// Channel 1
        const CH1 = 1 << 1;
        /// Channel 2
        const CH2 = 1 << 2;
        /// Channel 3
        const CH3 = 1 << 3;
        /// Channel 4
        const CH4 = 1 << 4;
        /// Channel 5
        const CH5 = 1 << 5;
        /// Channel 6
        const CH6 = 1 << 6;
        /// Channel 7
        const CH7 = 1 << 7;
        /// Channel 8
        const CH8 = 1 << 8;
        /// Channel 9
        const CH9 = 1 << 9;
        /// Channel 10
        const CH10 = 1 << 10;
        /// Channel 11
        const CH11 = 1 << 11;
        /// Channel 12
        const CH12 = 1 << 12;
        /// Channel 13
        const CH13 = 1 << 13;
        /// Channel 14
        const CH14 = 1 << 14;
        /// Channel 15
        const CH15 = 1 << 15;
    }
}

/// Trait for channels
#[allow(private_bounds)]
pub trait PlayChannel: SealedPlayChannel {}

trait SealedPlayChannel {
    const CHANNEL: Channel;
}

macro_rules! ch {
    ($($name:ident,)*) => {$(
        #[doc = concat!("Channel ", stringify!($name), " marker type")]
        pub enum $name{}
        impl PlayChannel for $name {}
        impl SealedPlayChannel for $name {
            const CHANNEL: Channel = Channel::$name;
        }
    )*};
}

ch! {
    Ch0,
    Ch1,
    Ch2,
    Ch3,
    Ch4,
    Ch5,
    Ch6,
    Ch7,
    Ch8,
    Ch9,
    Ch10,
    Ch11,
    Ch12,
    Ch13,
    Ch14,
    Ch15,
}

pin_trait!(InputPin, Instance, PlayChannel);
pin_trait!(OutputPin, Instance, PlayChannel);

trait SealedInstance {
    fn regs() -> crate::pac::play::Play;
}

/// PLAY instance trait.
#[allow(private_bounds)]
pub trait Instance: SealedInstance + PeripheralType + RccPeripheral + 'static {}

foreach_interrupt! {
    ($inst:ident, play, PLAY, GLOBAL, $irq:ident) => {
        impl SealedInstance for crate::peripherals::$inst {
            fn regs() -> crate::pac::play::Play {
                crate::pac::$inst
            }
        }

        impl Instance for crate::peripherals::$inst { }
    };
}
