use core::marker::PhantomData;

use embassy_futures::select::{Either, select};
use embassy_hal_internal::PeripheralType;
use embassy_usb_driver::{
    Bus as _, EndpointAddress, EndpointAllocError, EndpointConfig, EndpointDisabledError, EndpointError, Event,
    Unsupported,
};
use embassy_usb_synopsys_otg::otg_v1::Otg;
use embassy_usb_synopsys_otg::otg_v1::vals::Dspd;
use embassy_usb_synopsys_otg::{
    Bus as OtgBus, Driver as OtgDriver, OtgInstance, PhyType, State, on_interrupt as on_interrupt_impl,
};
pub use embassy_usb_synopsys_otg::{Config, Endpoint, In, Out};

use crate::exti::ExtiInput;
use crate::gpio::{AfType, OutputType, Speed};
use crate::interrupt::typelevel::Interrupt;
use crate::mode::Async;
use crate::rcc::{self, RccPeripheral};
use crate::{Peri, interrupt};

/// Interrupt handler.
pub struct InterruptHandler<T: Instance> {
    _marker: PhantomData<T>,
}

impl<T: Instance> interrupt::typelevel::Handler<T::Interrupt> for InterruptHandler<T> {
    unsafe fn on_interrupt() {
        #[cfg(all(feature = "low-power", stm32l4))]
        clear_wakeup_exti::<T>();
        let r = T::regs();
        on_interrupt_impl(r, &T::state());
    }
}

#[cfg(all(feature = "low-power", feature = "rt", any(stm32f4, stm32f7)))]
foreach_interrupt! {
    (USB_OTG_FS, otg, $block:ident, WKUP, $irq:ident) => {
        #[interrupt]
        #[allow(non_snake_case)]
        unsafe fn $irq() {
            clear_wakeup_exti::<crate::peripherals::USB_OTG_FS>();
        }
    };
    (USB_OTG_HS, otg, $block:ident, WKUP, $irq:ident) => {
        #[interrupt]
        #[allow(non_snake_case)]
        unsafe fn $irq() {
            clear_wakeup_exti::<crate::peripherals::USB_OTG_HS>();
        }
    };
}

#[cfg(all(feature = "low-power", any(all(feature = "rt", any(stm32f4, stm32f7)), stm32l4)))]
fn clear_wakeup_exti<T: Instance>() {
    if let Some(line) = wakeup_exti_line::<T>() {
        crate::pac::EXTI.pr(0).write(|w| w.set_line(line, true));
    }
}

macro_rules! config_ulpi_pins {
    ($($pin:ident),*) => {
                critical_section::with(|_| {
            $(
                set_as_af!($pin, AfType::output(OutputType::PushPull, Speed::VeryHigh)).persist();
            )*
        })
    };
}

// From `synopsys-usb-otg` crate:
// This calculation doesn't correspond to one in a Reference Manual.
// In fact, the required number of words is higher than indicated in RM.
// The following numbers are pessimistic and were figured out empirically.
const RX_FIFO_EXTRA_SIZE_WORDS: u16 = 30;

/// VBUS detection strategy for [`Driver`].
///
/// Defaults to `()`, which assumes VBUS is always present with zero runtime or code-size overhead.
/// Calling [`Driver::with_vbus`] switches the driver to `ExtiInput<'d, Async>`.
pub trait VbusDetect: Sized {
    #[doc(hidden)]
    fn poll_bus<'a, 'd: 'a, T: Instance>(
        bus: &'a mut Bus<'d, T, Self>,
    ) -> impl core::future::Future<Output = Event> + 'a;
    #[doc(hidden)]
    fn enable_bus<'a, 'd: 'a, T: Instance>(
        bus: &'a mut Bus<'d, T, Self>,
    ) -> impl core::future::Future<Output = ()> + 'a;
    #[doc(hidden)]
    fn control_data_out<'a, 'b, 'd: 'a>(
        &'a mut self,
        inner: &'a mut OtgBus<'d>,
        buf: &'b mut [u8],
    ) -> impl core::future::Future<Output = Result<usize, EndpointError>> + use<'a, 'b, 'd, Self>;
    #[doc(hidden)]
    fn control_data_in<'a, 'b, 'd: 'a>(
        &'a mut self,
        inner: &'a mut OtgBus<'d>,
        data: &'b [u8],
        needs_zlp: bool,
    ) -> impl core::future::Future<Output = Result<(), EndpointDisabledError>> + use<'a, 'b, 'd, Self>;
    #[doc(hidden)]
    fn control_accept<'a, 'd: 'a>(
        &'a mut self,
        inner: &'a mut OtgBus<'d>,
    ) -> impl core::future::Future<Output = ()> + 'a;
    #[doc(hidden)]
    fn control_accept_set_address<'a, 'd: 'a>(
        &'a mut self,
        inner: &'a mut OtgBus<'d>,
        addr: u8,
    ) -> impl core::future::Future<Output = ()> + 'a;
}

impl VbusDetect for () {
    fn poll_bus<'a, 'd: 'a, T: Instance>(
        bus: &'a mut Bus<'d, T, Self>,
    ) -> impl core::future::Future<Output = Event> + 'a {
        if !bus.inited {
            bus.init();
        }
        #[cfg(feature = "low-power")]
        return async move {
            let event = bus.inner.poll().await;
            bus.handle_event(&event);
            event
        };
        #[cfg(not(feature = "low-power"))]
        bus.inner.poll()
    }

    fn enable_bus<'a, 'd: 'a, T: Instance>(
        bus: &'a mut Bus<'d, T, Self>,
    ) -> impl core::future::Future<Output = ()> + 'a {
        if !bus.inited {
            bus.init();
        }
        #[cfg(feature = "low-power")]
        bus.enter_active();
        bus.inner.enable()
    }

    fn control_data_out<'a, 'b, 'd: 'a>(
        &'a mut self,
        inner: &'a mut OtgBus<'d>,
        buf: &'b mut [u8],
    ) -> impl core::future::Future<Output = Result<usize, EndpointError>> + use<'a, 'b, 'd> {
        inner.control_data_out(buf)
    }

    fn control_data_in<'a, 'b, 'd: 'a>(
        &'a mut self,
        inner: &'a mut OtgBus<'d>,
        data: &'b [u8],
        needs_zlp: bool,
    ) -> impl core::future::Future<Output = Result<(), EndpointDisabledError>> + use<'a, 'b, 'd> {
        inner.control_data_in(data, needs_zlp)
    }

    fn control_accept<'a, 'd: 'a>(
        &'a mut self,
        inner: &'a mut OtgBus<'d>,
    ) -> impl core::future::Future<Output = ()> + 'a {
        inner.control_accept()
    }

    fn control_accept_set_address<'a, 'd: 'a>(
        &'a mut self,
        inner: &'a mut OtgBus<'d>,
        addr: u8,
    ) -> impl core::future::Future<Output = ()> + 'a {
        inner.control_accept_set_address(addr)
    }
}

impl VbusDetect for ExtiInput<'_, Async> {
    async fn poll_bus<'a, 'd: 'a, T: Instance>(bus: &'a mut Bus<'d, T, Self>) -> Event {
        if !bus.power_present {
            Bus::disable(bus);
            if bus.vbus.is_low() {
                bus.vbus.wait_for_high().await;
            }
            bus.power_present = true;
            bus.init();
            bus.inner.init_device();
            trace!("VBUS detected");
            return Event::PowerDetected;
        }

        if bus.vbus.is_low() {
            return bus.handle_vbus_removed();
        }

        match select(bus.inner.poll(), bus.vbus.wait_for_low()).await {
            Either::First(event) => {
                #[cfg(feature = "low-power")]
                bus.handle_event(&event);
                event
            }
            Either::Second(()) => bus.handle_vbus_removed(),
        }
    }

    async fn enable_bus<'a, 'd: 'a, T: Instance>(bus: &'a mut Bus<'d, T, Self>) {
        if bus.power_present {
            if !bus.inited {
                bus.init();
            }
            #[cfg(feature = "low-power")]
            bus.enter_active();
            bus.inner.enable().await;
        }
    }

    async fn control_data_out<'a, 'b, 'd: 'a>(
        &'a mut self,
        inner: &'a mut OtgBus<'d>,
        buf: &'b mut [u8],
    ) -> Result<usize, EndpointError> {
        match select(inner.control_data_out(buf), self.wait_for_low()).await {
            Either::First(r) => r,
            Either::Second(()) => Err(EndpointError::Disabled),
        }
    }

    async fn control_data_in<'a, 'b, 'd: 'a>(
        &'a mut self,
        inner: &'a mut OtgBus<'d>,
        data: &'b [u8],
        needs_zlp: bool,
    ) -> Result<(), EndpointDisabledError> {
        match select(inner.control_data_in(data, needs_zlp), self.wait_for_low()).await {
            Either::First(r) => r,
            Either::Second(()) => Err(EndpointDisabledError),
        }
    }

    async fn control_accept<'a, 'd: 'a>(&'a mut self, inner: &'a mut OtgBus<'d>) {
        let _ = select(inner.control_accept(), self.wait_for_low()).await;
    }

    async fn control_accept_set_address<'a, 'd: 'a>(&'a mut self, inner: &'a mut OtgBus<'d>, addr: u8) {
        let _ = select(inner.control_accept_set_address(addr), self.wait_for_low()).await;
    }
}

/// USB driver.
pub struct Driver<'d, T: Instance, V: VbusDetect = ()> {
    phantom: PhantomData<&'d mut T>,
    inner: OtgDriver<'d>,
    vbus: V,
}

impl<'d, T: Instance> Driver<'d, T, ()> {
    fn new_inner(phy_type: PhyType, ep_out_buffer: &'d mut [u8], config: Config) -> Self {
        let instance = OtgInstance {
            regs: T::regs(),
            state: T::state(),
            fifo_depth_words: T::FIFO_DEPTH_WORDS,
            tx_fifo_count: T::state().endpoint_count() as u8,
            extra_rx_fifo_words: RX_FIFO_EXTRA_SIZE_WORDS,
            phy_type,
            hclk_gating: true,
            calculate_trdt_fn: calculate_trdt::<T>,
        };

        Self {
            inner: OtgDriver::new(ep_out_buffer, instance, config),
            vbus: (),
            phantom: PhantomData,
        }
    }

    /// Initializes USB OTG peripheral with internal Full-Speed PHY.
    ///
    /// # Arguments
    ///
    /// * `ep_out_buffer` - An internal buffer used to temporarily store received packets.
    /// Must be large enough to fit all OUT endpoint max packet sizes.
    /// Endpoint allocation will fail if it is too small.
    pub fn new_fs(
        _peri: Peri<'d, T>,
        dp: Peri<'d, impl DpPin<T>>,
        dm: Peri<'d, impl DmPin<T>>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        ep_out_buffer: &'d mut [u8],
        config: Config,
    ) -> Self {
        #[cfg(usb_alternate_function)]
        {
            set_as_af!(dp, AfType::output(OutputType::PushPull, Speed::VeryHigh)).persist();
            set_as_af!(dm, AfType::output(OutputType::PushPull, Speed::VeryHigh)).persist();
        }
        #[cfg(not(usb_alternate_function))]
        let _ = (dp, dm);

        Self::new_inner(PhyType::InternalFullSpeed, ep_out_buffer, config)
    }

    /// Initializes USB OTG peripheral with internal High-Speed PHY.
    ///
    /// # Arguments
    ///
    /// * `ep_out_buffer` - An internal buffer used to temporarily store received packets.
    /// Must be large enough to fit all OUT endpoint max packet sizes.
    /// Endpoint allocation will fail if it is too small.
    pub fn new_hs(
        _peri: Peri<'d, T>,
        dp: Peri<'d, impl DpPin<T>>,
        dm: Peri<'d, impl DmPin<T>>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        ep_out_buffer: &'d mut [u8],
        config: Config,
    ) -> Self {
        #[cfg(usb_alternate_function)]
        {
            set_as_af!(dp, AfType::output(OutputType::PushPull, Speed::VeryHigh)).persist();
            set_as_af!(dm, AfType::output(OutputType::PushPull, Speed::VeryHigh)).persist();
        }
        #[cfg(not(usb_alternate_function))]
        let _ = (dp, dm);

        Self::new_inner(PhyType::InternalHighSpeed, ep_out_buffer, config)
    }

    /// Initializes USB OTG peripheral with internal High-Speed PHY, on chips where that PHY
    /// drives dedicated package pins instead of GPIO alternate functions.
    ///
    /// On the STM32N6 the integrated UTMI+ PHY is wired to the `OTGx_HSDP` / `OTGx_HSDM`
    /// balls (RM0486 Rev 4, Figure 982, p. 3763), which are not GPIOs and therefore have no
    /// [`DpPin`] / [`DmPin`] implementations — there is nothing to hand over here.
    /// For chips whose internal High-Speed PHY *is* reached through GPIO alternate functions
    /// (STM32U5, STM32H7RS, ...), use [`Driver::new_hs`] and pass the two pins.
    ///
    /// # Arguments
    ///
    /// * `ep_out_buffer` - An internal buffer used to temporarily store received packets.
    /// Must be large enough to fit all OUT endpoint max packet sizes.
    /// Endpoint allocation will fail if it is too small.
    pub fn new_hs_dedicated_pins(
        _peri: Peri<'d, T>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        ep_out_buffer: &'d mut [u8],
        config: Config,
    ) -> Self {
        assert!(T::HIGH_SPEED, "Peripheral is not capable of high-speed USB");

        Self::new_inner(PhyType::InternalHighSpeed, ep_out_buffer, config)
    }

    /// Initializes USB OTG peripheral with external Full-speed PHY (usually, a High-speed PHY in Full-speed mode).
    ///
    /// # Arguments
    ///
    /// * `ep_out_buffer` - An internal buffer used to temporarily store received packets.
    /// Must be large enough to fit all OUT endpoint max packet sizes.
    /// Endpoint allocation will fail if it is too small.
    pub fn new_fs_ulpi(
        _peri: Peri<'d, T>,
        ulpi_clk: Peri<'d, impl UlpiClkPin<T>>,
        ulpi_dir: Peri<'d, impl UlpiDirPin<T>>,
        ulpi_nxt: Peri<'d, impl UlpiNxtPin<T>>,
        ulpi_stp: Peri<'d, impl UlpiStpPin<T>>,
        ulpi_d0: Peri<'d, impl UlpiD0Pin<T>>,
        ulpi_d1: Peri<'d, impl UlpiD1Pin<T>>,
        ulpi_d2: Peri<'d, impl UlpiD2Pin<T>>,
        ulpi_d3: Peri<'d, impl UlpiD3Pin<T>>,
        ulpi_d4: Peri<'d, impl UlpiD4Pin<T>>,
        ulpi_d5: Peri<'d, impl UlpiD5Pin<T>>,
        ulpi_d6: Peri<'d, impl UlpiD6Pin<T>>,
        ulpi_d7: Peri<'d, impl UlpiD7Pin<T>>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        ep_out_buffer: &'d mut [u8],
        config: Config,
    ) -> Self {
        config_ulpi_pins!(
            ulpi_clk, ulpi_dir, ulpi_nxt, ulpi_stp, ulpi_d0, ulpi_d1, ulpi_d2, ulpi_d3, ulpi_d4, ulpi_d5, ulpi_d6,
            ulpi_d7
        );

        Self::new_inner(PhyType::ExternalFullSpeed, ep_out_buffer, config)
    }

    /// Initializes USB OTG peripheral with external High-Speed PHY.
    ///
    /// # Arguments
    ///
    /// * `ep_out_buffer` - An internal buffer used to temporarily store received packets.
    /// Must be large enough to fit all OUT endpoint max packet sizes.
    /// Endpoint allocation will fail if it is too small.
    pub fn new_hs_ulpi(
        _peri: Peri<'d, T>,
        ulpi_clk: Peri<'d, impl UlpiClkPin<T>>,
        ulpi_dir: Peri<'d, impl UlpiDirPin<T>>,
        ulpi_nxt: Peri<'d, impl UlpiNxtPin<T>>,
        ulpi_stp: Peri<'d, impl UlpiStpPin<T>>,
        ulpi_d0: Peri<'d, impl UlpiD0Pin<T>>,
        ulpi_d1: Peri<'d, impl UlpiD1Pin<T>>,
        ulpi_d2: Peri<'d, impl UlpiD2Pin<T>>,
        ulpi_d3: Peri<'d, impl UlpiD3Pin<T>>,
        ulpi_d4: Peri<'d, impl UlpiD4Pin<T>>,
        ulpi_d5: Peri<'d, impl UlpiD5Pin<T>>,
        ulpi_d6: Peri<'d, impl UlpiD6Pin<T>>,
        ulpi_d7: Peri<'d, impl UlpiD7Pin<T>>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        ep_out_buffer: &'d mut [u8],
        config: Config,
    ) -> Self {
        assert!(T::HIGH_SPEED == true, "Peripheral is not capable of high-speed USB");

        config_ulpi_pins!(
            ulpi_clk, ulpi_dir, ulpi_nxt, ulpi_stp, ulpi_d0, ulpi_d1, ulpi_d2, ulpi_d3, ulpi_d4, ulpi_d5, ulpi_d6,
            ulpi_d7
        );

        Self::new_inner(PhyType::ExternalHighSpeed, ep_out_buffer, config)
    }

    /// Attach an external VBUS sense pin (`ExtiInput`) to power down the OTG peripheral
    /// while disconnected.
    ///
    /// While `vbus` is low, OTG clocks, PHY power, and Stop blockers are released so the
    /// chip can enter deep Stop modes (e.g. Stop 2). When `vbus` goes high, the core is
    /// initialized and `Event::PowerDetected` is emitted; when `vbus` goes low, active
    /// transfers are aborted, OTG is powered down, and `Event::PowerRemoved` is emitted.
    pub fn with_vbus(self, vbus: ExtiInput<'d, Async>) -> Driver<'d, T, ExtiInput<'d, Async>> {
        Driver {
            phantom: self.phantom,
            inner: self.inner,
            vbus,
        }
    }
}

impl<'d, T: Instance, V: VbusDetect + 'd> embassy_usb_driver::Driver<'d> for Driver<'d, T, V> {
    type EndpointOut = Endpoint<'d, Out>;
    type EndpointIn = Endpoint<'d, In>;
    type Bus = Bus<'d, T, V>;

    fn alloc_endpoint_in(&mut self, config: &EndpointConfig) -> Result<Self::EndpointIn, EndpointAllocError> {
        self.inner.alloc_endpoint_in(config)
    }

    fn alloc_endpoint_out(&mut self, config: &EndpointConfig) -> Result<Self::EndpointOut, EndpointAllocError> {
        self.inner.alloc_endpoint_out(config)
    }

    fn start(self, control_max_packet_size: u16) -> Self::Bus {
        let bus = self.inner.start(control_max_packet_size);

        Bus {
            phantom: PhantomData,
            inner: bus,
            inited: false,
            vbus: self.vbus,
            power_present: false,
            active_wake_guard: crate::rcc::WakeGuard::no_stop().into(),
        }
    }
}

#[cfg(feature = "low-power")]
fn supports_stop1_suspend<T: Instance>(phy_type: PhyType) -> bool {
    phy_type.internal() && (cfg!(any(stm32f4, stm32f7, stm32l4)) || (cfg!(stm32u5) && !T::HIGH_SPEED))
}

#[cfg(feature = "low-power")]
#[cfg(any(stm32f4, stm32f7, stm32l4))]
fn wakeup_exti_line<T: Instance>() -> Option<usize> {
    #[cfg(any(stm32f4, stm32f7))]
    return Some(if T::HIGH_SPEED { 20 } else { 18 });
    #[cfg(stm32l4)]
    return Some(17);
}

#[cfg(feature = "low-power")]
fn set_wakeup_line<T: Instance>(enable: bool) {
    #[cfg(any(stm32f4, stm32f7, stm32l4))]
    if let Some(line) = wakeup_exti_line::<T>() {
        critical_section::with(|_| {
            use crate::pac::EXTI;

            if enable {
                #[cfg(any(stm32f4, stm32f7))]
                EXTI.rtsr(0).modify(|w| w.set_line(line, true));
                EXTI.pr(0).write(|w| w.set_line(line, true));
            }
            EXTI.imr(0).modify(|w| w.set_line(line, enable));
            if !enable {
                EXTI.pr(0).write(|w| w.set_line(line, true));
            }
        });
    }

    #[cfg(any(stm32f4, stm32f7))]
    foreach_interrupt! {
        (USB_OTG_FS, otg, $block:ident, WKUP, $irq:ident) => {
            if !T::HIGH_SPEED {
                if enable {
                    crate::interrupt::typelevel::$irq::unpend();
                    unsafe { crate::interrupt::typelevel::$irq::enable() };
                } else {
                    crate::interrupt::typelevel::$irq::disable();
                }
            }
        };
        (USB_OTG_HS, otg, $block:ident, WKUP, $irq:ident) => {
            if T::HIGH_SPEED {
                if enable {
                    crate::interrupt::typelevel::$irq::unpend();
                    unsafe { crate::interrupt::typelevel::$irq::enable() };
                } else {
                    crate::interrupt::typelevel::$irq::disable();
                }
            }
        };
    }
    let _ = enable;
}

/// USB bus.
pub struct Bus<'d, T: Instance, V: VbusDetect = ()> {
    phantom: PhantomData<&'d mut T>,
    inner: OtgBus<'d>,
    inited: bool,
    vbus: V,
    power_present: bool,
    active_wake_guard: crate::rcc::MaybeWakeGuard,
}

impl<'d, T: Instance, V: VbusDetect> Bus<'d, T, V> {
    #[cfg(feature = "low-power")]
    fn enter_active(&mut self) {
        set_wakeup_line::<T>(false);
        self.active_wake_guard.enable();
    }

    #[cfg(feature = "low-power")]
    fn enter_suspend(&mut self) {
        if supports_stop1_suspend::<T>(self.inner.phy_type()) {
            set_wakeup_line::<T>(true);
            self.active_wake_guard.disable();
        }
    }

    #[cfg(feature = "low-power")]
    fn handle_event(&mut self, event: &Event) {
        match event {
            Event::Suspend => self.enter_suspend(),
            Event::Resume | Event::Reset(_) => self.enter_active(),
            _ => {}
        }
    }

    fn handle_vbus_removed(&mut self) -> Event {
        self.power_present = false;
        self.inner.deinit_device();
        Bus::disable(self);
        trace!("VBUS removed");
        Event::PowerRemoved
    }

    fn init(&mut self) {
        #[cfg(feature = "low-power")]
        self.enter_active();
        super::common_init::<T>();

        // Enable ULPI clock if external PHY is used
        let phy_type = self.inner.phy_type();
        let _ulpien = !phy_type.internal();

        #[cfg(any(stm32f2, rcc_f4_f407, rcc_f4_f429, rcc_f4_f446, stm32f7))]
        if T::HIGH_SPEED {
            critical_section::with(|_| {
                let rcc = crate::pac::RCC;
                rcc.ahb1enr().modify(|w| w.set_usb_otg_hs_ulpien(_ulpien));
                rcc.ahb1lpenr().modify(|w| w.set_usb_otg_hs_ulpilpen(_ulpien));
            });
        }

        #[cfg(stm32h7)]
        critical_section::with(|_| {
            let rcc = crate::pac::RCC;
            if T::HIGH_SPEED {
                rcc.ahb1enr().modify(|w| w.set_usb_otg_hs_ulpien(_ulpien));
                rcc.ahb1lpenr().modify(|w| w.set_usb_otg_hs_ulpilpen(_ulpien));
            }
            // Only the RM0399/RM0433 parts have the second (full-speed) OTG.
            #[cfg(any(rcc_h7, rcc_h7rm0433))]
            if !T::HIGH_SPEED {
                rcc.ahb1enr().modify(|w| w.set_usb_otg_fs_ulpien(_ulpien));
                rcc.ahb1lpenr().modify(|w| w.set_usb_otg_fs_ulpilpen(_ulpien));
            }
        });

        #[cfg(stm32h7rs)]
        critical_section::with(|_| {
            let rcc = crate::pac::RCC;
            rcc.ahb1enr().modify(|w| {
                w.set_usbphycen(true);
                w.set_usb_otg_hsen(true);
            });
            rcc.ahb1lpenr().modify(|w| {
                w.set_usbphyclpen(true);
                w.set_usb_otg_hslpen(true);
            });
        });

        // Bring up the PHY that feeds OTG_HS. The core clock is already on: `common_init`
        // enabled and reset the instance just above, which sets `USB_OTG_HSEN`.
        #[cfg(any(all(stm32u5, peri_usb_otg_hs), all(stm32wba, peri_usb_otg_hs)))]
        otghs_phy_enable();

        let r = T::regs();
        let core_id = r.cid().read().0;
        trace!("Core id {:08x}", core_id);

        // Wait for AHB ready.
        while !r.grstctl().read().ahbidl() {}

        // Configure as device.
        self.inner.configure_as_device();

        // Configuring Vbus sense and SOF output
        match core_id {
            0x0000_1200 | 0x0000_1100 | 0x0000_1000 => self.inner.config_v1(),
            0x0000_2000 | 0x0000_2100 | 0x0000_2300 | 0x0000_3000 | 0x0000_3100 => self.inner.config_v2v3(),
            0x0000_5000 | 0x0000_6100 => self.inner.config_v5(),
            _ => unimplemented!("Unknown USB core id {:X}", core_id),
        }

        self.inited = true;
    }

    fn disable(&mut self) {
        #[cfg(feature = "low-power")]
        set_wakeup_line::<T>(false);
        self.active_wake_guard.disable();

        if !self.inited {
            return;
        }

        T::Interrupt::disable();

        #[cfg(any(all(stm32wba, peri_usb_otg_hs), all(stm32u5, peri_usb_otg_hs)))]
        if T::HIGH_SPEED {
            debug!("disabling OTG clocks");
            crate::pac::SYSCFG.otghsphycr().modify(|w| w.set_en(false));
            critical_section::with(|_| {
                #[cfg(stm32wba)]
                crate::pac::RCC.ahb2enr().modify(|w| w.set_usb_otg_hs_phyen(false));
                #[cfg(stm32u5)]
                crate::pac::RCC.ahb2enr1().modify(|w| w.set_usb_otg_hs_phyen(false));
                crate::pac::PWR.vosr().modify(|w| {
                    w.set_usbboosten(false);
                    w.set_usbpwren(false);
                    #[cfg(stm32wba)]
                    w.set_vdd11usbdis(true);
                });
            });
        }

        rcc::disable::<T>();
        self.inited = false;

        #[cfg(stm32l4)]
        crate::pac::PWR.cr2().modify(|w| w.set_usv(false));
        // Cannot disable PWR, because other peripherals might be using it
    }
}

impl<'d, T: Instance, V: VbusDetect> embassy_usb_driver::Bus for Bus<'d, T, V> {
    fn poll(&mut self) -> impl core::future::Future<Output = Event> {
        V::poll_bus(self)
    }

    fn control_max_packet_size(&self) -> usize {
        self.inner.control_max_packet_size()
    }

    fn control_data_out<'s, 'b>(
        &'s mut self,
        buf: &'b mut [u8],
    ) -> impl core::future::Future<Output = Result<usize, EndpointError>> + use<'s, 'b, 'd, T, V> {
        self.vbus.control_data_out(&mut self.inner, buf)
    }

    fn control_data_in<'s, 'b>(
        &'s mut self,
        data: &'b [u8],
        needs_zlp: bool,
    ) -> impl core::future::Future<Output = Result<(), EndpointDisabledError>> + use<'s, 'b, 'd, T, V> {
        self.vbus.control_data_in(&mut self.inner, data, needs_zlp)
    }

    fn control_accept(&mut self) -> impl core::future::Future<Output = ()> {
        self.vbus.control_accept(&mut self.inner)
    }

    fn control_reject(&mut self) -> impl core::future::Future<Output = ()> {
        self.inner.control_reject()
    }

    fn control_accept_set_address(&mut self, addr: u8) -> impl core::future::Future<Output = ()> {
        self.vbus.control_accept_set_address(&mut self.inner, addr)
    }

    fn endpoint_set_stalled(
        &mut self,
        ep_addr: EndpointAddress,
        stalled: bool,
    ) -> impl core::future::Future<Output = ()> {
        self.inner.endpoint_set_stalled(ep_addr, stalled)
    }

    fn endpoint_is_stalled(&mut self, ep_addr: EndpointAddress) -> bool {
        self.inner.endpoint_is_stalled(ep_addr)
    }

    fn endpoint_set_enabled(
        &mut self,
        ep_addr: EndpointAddress,
        enabled: bool,
    ) -> impl core::future::Future<Output = ()> {
        self.inner.endpoint_set_enabled(ep_addr, enabled)
    }

    fn endpoint_is_enabled(&mut self, ep_addr: EndpointAddress) -> bool {
        self.inner.endpoint_is_enabled(ep_addr)
    }

    fn enable(&mut self) -> impl core::future::Future<Output = ()> {
        V::enable_bus(self)
    }

    async fn disable(&mut self) {
        self.inner.disable().await;
        Bus::disable(self);
    }

    fn remote_wakeup(&mut self) -> impl core::future::Future<Output = Result<(), Unsupported>> {
        #[cfg(feature = "low-power")]
        self.enter_active();
        self.inner.remote_wakeup()
    }
}

impl<'d, T: Instance, V: VbusDetect> Drop for Bus<'d, T, V> {
    fn drop(&mut self) {
        Bus::disable(self);
    }
}

pub(super) trait SealedInstance {
    const HIGH_SPEED: bool;
    const FIFO_DEPTH_WORDS: u16;

    fn regs() -> Otg;
    fn state() -> State<'static>;

    /// Bring up the PHY that feeds this instance, if it needs a bring-up of its own.
    ///
    /// Called by `common_init` before the OTG core is enabled and reset. Empty for every
    /// family whose PHY is handled by the core's own clock/power gating.
    fn phy_init() {}
}

/// STM32N6: map the PHY reference clock to `USBPHYC_CR.FSEL`.
///
/// The integrated High-Speed PHY only accepts these three frequencies
/// (RM0486 Rev 4, `USBPHYC_CR.FSEL`, p. 3929).
#[cfg(stm32n6)]
pub(super) fn fsel_from_freq(freq: crate::time::Hertz) -> crate::pac::usbphyc::vals::Fsel {
    use crate::pac::usbphyc::vals::Fsel;

    match freq.0 {
        19_200_000 => Fsel::Mhz19_2,
        20_000_000 => Fsel::Mhz20,
        24_000_000 => Fsel::Mhz24,
        _ => panic!(
            "USB HS PHY reference clock should be 19.2, 20 or 24 MHz but is {} Hz. Please double-check your RCC settings.",
            freq.0
        ),
    }
}

/// `SYSCFG_OTGHSPHYTUNER2.COMPDISTUNE`: OTG_HS PHY disconnect threshold.
///
/// The PAC exposes this as a raw 3-bit value because ST's SVD does not enumerate it, and only
/// two of the codes are defined (RM0456 §15.3.13, RM0515 §15.3.13). The HAL names them
/// `SYSCFG_OTG_HS_PHY_DISCONNECT_5_9PERCENT` and `SYSCFG_OTG_HS_PHY_DISCONNECT_0PERCENT`.
/// `ZeroPercent` is never written, but it is named so the encoding stays visible.
#[cfg(any(all(stm32u5, peri_usb_otg_hs), all(stm32wba, peri_usb_otg_hs)))]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u8)]
#[allow(dead_code)]
enum Compdistune {
    /// +5.9%, the value ST recommends.
    Plus5_9Percent = 0b010,
    /// 0%, the reset value on U59x/5Ax and WBA.
    ZeroPercent = 0b001,
}

/// `SYSCFG_OTGHSPHYTUNER2.SQRXTUNE`: OTG_HS PHY squelch threshold.
///
/// Only two of the codes are defined (RM0456 §15.3.13, RM0515 §15.3.13); the HAL names them
/// `SYSCFG_OTG_HS_PHY_SQUELCH_15PERCENT` and `SYSCFG_OTG_HS_PHY_SQUELCH_0PERCENT`. See
/// [`Compdistune`] for why the reset value is named even though it is never written.
#[cfg(any(all(stm32u5, peri_usb_otg_hs), all(stm32wba, peri_usb_otg_hs)))]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u8)]
#[allow(dead_code)]
enum Sqrxtune {
    /// +15%, the value ST recommends.
    Plus15Percent = 0b000,
    /// 0%, the reset value on U59x/5Ax, U5Fx/5Gx and WBA.
    ZeroPercent = 0b011,
}

/// Enable the OTG_HS PHY, with the disconnect and squelch thresholds ST recommends.
///
/// The core's own clock is not touched here: `common_init` enables and resets the instance
/// through `rcc::enable_and_reset`, which sets `USB_OTG_HSEN`. The PHY has a separate kernel
/// clock gate (`USB_OTG_HS_PHYEN`) that nothing else opens, so it is opened here first
/// (RM0456 §15.2.3 step 1, RM0515 §15.2.2 step 1).
///
/// Both manuals require the thresholds to be adjusted before `SYSCFG_OTGHSPHYCR.EN` is set,
/// so those writes must stay in that order. Enabling the PHY with its reset thresholds gives
/// 0% on both fields instead of +5.9% and +15%.
#[cfg(any(all(stm32u5, peri_usb_otg_hs), all(stm32wba, peri_usb_otg_hs)))]
fn otghs_phy_enable() {
    critical_section::with(|_| {
        #[cfg(stm32u5)]
        crate::pac::RCC.ahb2enr1().modify(|w| w.set_usb_otg_hs_phyen(true));
        #[cfg(stm32wba)]
        crate::pac::RCC.ahb2enr().modify(|w| w.set_usb_otg_hs_phyen(true));
    });

    crate::pac::SYSCFG.otghsphytuner2().modify(|w| {
        w.set_compdistune(Compdistune::Plus5_9Percent as u8);
        w.set_sqrxtune(Sqrxtune::Plus15Percent as u8);
    });

    crate::pac::SYSCFG.otghsphycr().modify(|w| {
        w.set_en(true);
    });
}

/// USB instance trait.
#[allow(private_bounds)]
pub trait Instance: SealedInstance + PeripheralType + RccPeripheral + 'static {
    /// Interrupt for this USB instance.
    type Interrupt: interrupt::typelevel::Interrupt;
}

// Internal PHY pins
pin_trait!(DpPin, Instance);
pin_trait!(DmPin, Instance);

// External PHY pins
pin_trait!(UlpiClkPin, Instance);
pin_trait!(UlpiDirPin, Instance);
pin_trait!(UlpiNxtPin, Instance);
pin_trait!(UlpiStpPin, Instance);
pin_trait!(UlpiD0Pin, Instance);
pin_trait!(UlpiD1Pin, Instance);
pin_trait!(UlpiD2Pin, Instance);
pin_trait!(UlpiD3Pin, Instance);
pin_trait!(UlpiD4Pin, Instance);
pin_trait!(UlpiD5Pin, Instance);
pin_trait!(UlpiD6Pin, Instance);
pin_trait!(UlpiD7Pin, Instance);

foreach_interrupt!(
    (USB_OTG_FS, otg, $block:ident, GLOBAL, $irq:ident) => {
        impl crate::peripherals::USB_OTG_FS {
            cfg_select! {
                any(
                    stm32f1,
                    stm32f2,
                    stm32f401,
                    stm32f405,
                    stm32f407,
                    stm32f411,
                    stm32f415,
                    stm32f417,
                    stm32f427,
                    stm32f429,
                    stm32f437,
                    stm32f439,
                ) => {
                    const ENDPOINT_COUNT: usize = 4;
                    #[cfg(feature = "usb-host")]
                    const HOST_CHANNEL_COUNT: usize = 8;
                }
                any(
                    stm32f412,
                    stm32f413,
                    stm32f423,
                    stm32f446,
                    stm32f469,
                    stm32f479,
                    stm32f7,
                    stm32l4,
                    stm32u5,
                    stm32wba,
                    stm32h7rs,
                ) => {
                    const ENDPOINT_COUNT: usize = 6;
                    #[cfg(feature = "usb-host")]
                    const HOST_CHANNEL_COUNT: usize = 12;
                }
                stm32g0x1 => {
                    const ENDPOINT_COUNT: usize = 8;
                    #[cfg(feature = "usb-host")]
                    const HOST_CHANNEL_COUNT: usize = 8;
                }
                stm32h7 => {
                    const ENDPOINT_COUNT: usize = 9;
                    #[cfg(feature = "usb-host")]
                    const HOST_CHANNEL_COUNT: usize = 16;
                }
                _ => {
                    compile_error!("USB_OTG_FS peripheral is not supported by this chip.");
                }
            }
        }

        impl SealedInstance for crate::peripherals::USB_OTG_FS {
            const HIGH_SPEED: bool = false;

            cfg_select! {
                any(
                    stm32f1,
                    stm32f2,
                    stm32f401,
                    stm32f405,
                    stm32f407,
                    stm32f411,
                    stm32f415,
                    stm32f417,
                    stm32f427,
                    stm32f429,
                    stm32f437,
                    stm32f439,
                    stm32f412,
                    stm32f413,
                    stm32f423,
                    stm32f446,
                    stm32f469,
                    stm32f479,
                    stm32f7,
                    stm32l4,
                    stm32u5,
                    stm32wba,
                    stm32h7rs,
                ) => {
                    const FIFO_DEPTH_WORDS: u16 = 320;
                }
                stm32g0x1 => {
                    const FIFO_DEPTH_WORDS: u16 = 512;
                }
                stm32h7 => {
                    const FIFO_DEPTH_WORDS: u16 = 1024;
                }
                _ => {
                    compile_error!("USB_OTG_FS peripheral is not supported by this chip.");
                }
            }

            fn regs() -> Otg {
                unsafe { Otg::from_ptr(crate::pac::USB_OTG_FS.as_ptr()) }
            }

            fn state() -> State<'static> {
                use embassy_usb_synopsys_otg::StateStorage;
                use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;

                const EP_COUNT: usize = crate::peripherals::USB_OTG_FS::ENDPOINT_COUNT;
                static STATE: StateStorage<EP_COUNT> = StateStorage::new(CriticalSectionRawMutex::new());
                STATE.as_state()
            }
        }

        impl Instance for crate::peripherals::USB_OTG_FS {
            type Interrupt = crate::interrupt::typelevel::$irq;
        }
    };

    (USB_OTG_HS, otg, $block:ident, GLOBAL, $irq:ident) => {
        impl crate::peripherals::USB_OTG_HS {
            cfg_select! {
                any(
                    stm32f2,
                    stm32f405,
                    stm32f407,
                    stm32f415,
                    stm32f417,
                    stm32f427,
                    stm32f429,
                    stm32f437,
                    stm32f439,
                ) => {
                    const ENDPOINT_COUNT: usize = 6;
                    #[cfg(feature = "usb-host")]
                    const HOST_CHANNEL_COUNT: usize = 12;
                }
                any(
                    stm32f446,
                    stm32f469,
                    stm32f479,
                    stm32f7,
                    stm32h7, stm32h7rs,
                ) => {
                    const ENDPOINT_COUNT: usize = 9;
                    #[cfg(feature = "usb-host")]
                    const HOST_CHANNEL_COUNT: usize = 16;
                }
                any(stm32u5, stm32wba) => {
                    const ENDPOINT_COUNT: usize = 9;
                    #[cfg(feature = "usb-host")]
                    const HOST_CHANNEL_COUNT: usize = 16;
                }
                _ => {
                    compile_error!("USB_OTG_HS peripheral is not supported by this chip.");
                }
            }
        }

        impl SealedInstance for crate::peripherals::USB_OTG_HS {
            const HIGH_SPEED: bool = true;

            cfg_select! {
                any(
                    stm32f2,
                    stm32f405,
                    stm32f407,
                    stm32f415,
                    stm32f417,
                    stm32f427,
                    stm32f429,
                    stm32f437,
                    stm32f439,
                ) => {
                    const FIFO_DEPTH_WORDS: u16 = 1024;
                }
                any(
                    stm32f446,
                    stm32f469,
                    stm32f479,
                    stm32f7,
                    stm32h7, stm32h7rs,
                ) => {
                    const FIFO_DEPTH_WORDS: u16 = 1024;
                }
                any(stm32u5, stm32wba) => {
                    const FIFO_DEPTH_WORDS: u16 = 1024;
                }
                _ => {
                    compile_error!("USB_OTG_HS peripheral is not supported by this chip.");
                }
            }

            fn regs() -> Otg {
                // OTG HS registers are a superset of FS registers
                unsafe { Otg::from_ptr(crate::pac::USB_OTG_HS.as_ptr()) }
            }

            fn state() -> State<'static> {
                use embassy_usb_synopsys_otg::StateStorage;
                use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;

                const EP_COUNT: usize = crate::peripherals::USB_OTG_HS::ENDPOINT_COUNT;
                static STATE: StateStorage<EP_COUNT> = StateStorage::new(CriticalSectionRawMutex::new());
                STATE.as_state()
            }
        }

        impl Instance for crate::peripherals::USB_OTG_HS {
            type Interrupt = crate::interrupt::typelevel::$irq;
        }
    };

    (USB1_OTG_HS, otg, $block:ident, GLOBAL, $irq:ident) => {
        impl crate::peripherals::USB1_OTG_HS {
            cfg_select! {
                stm32n6 => {
                    // RM0486 Rev 4, §73.3 Table 736, p. 3762: 9 bidirectional device
                    // endpoints including EP0, and 4 KB of dedicated SRAM = 1024 words.
                    const ENDPOINT_COUNT: usize = 9;
                }
                _ => {
                    compile_error!("USB1_OTG_HS peripheral is not supported by this chip.");
                }
            }
        }

        impl SealedInstance for crate::peripherals::USB1_OTG_HS {
            const HIGH_SPEED: bool = true;

            cfg_select! {
                stm32n6 => {
                    const FIFO_DEPTH_WORDS: u16 = 1024;
                }
                _ => {
                    compile_error!("USB1_OTG_HS peripheral is not supported by this chip.");
                }
            }

            fn regs() -> Otg {
                unsafe { Otg::from_ptr(crate::pac::USB1_OTG_HS.as_ptr()) }
            }

            fn state() -> State<'static> {
                use embassy_usb_synopsys_otg::StateStorage;
                use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;

                const EP_COUNT: usize = crate::peripherals::USB1_OTG_HS::ENDPOINT_COUNT;
                static STATE: StateStorage<EP_COUNT> = StateStorage::new(CriticalSectionRawMutex::new());
                STATE.as_state()
            }

            fn phy_init() {
                let fsel = fsel_from_freq(<Self as crate::rcc::SealedRccPeripheral>::frequency());
                let rcc = crate::pac::RCC;

                // The sequence of ST's own NUCLEO-N657X0-Q USB device example
                // (STM32CubeN6, Ux_Device_CDC_ACM, `HAL_PCD_MspInit` + `RESET_USB_MACRO`).
                // On silicon, USBPHYC_CR is only reachable with the OTG1 core clocked
                // and with the USBPHYC block itself out of reset: touching it with
                // OTG1EN off, or with bit 23 of AHB5RSTR held, stalls the bus and drops
                // the debug port until a power cycle. Bit 23 is OTG1PHYCTLRST in the
                // PAC and OTG1PHYCTLRST in ST's HAL: it resets the USBPHYC registers,
                // while OTGPHY1RST resets the PHY, which is what has to stay under reset
                // while it is programmed (RM0486 Rev 4, §74.4.4, p. 3928).
                //
                // Clocking by hand skips the RCC refcount. That is fine here: the PHY
                // is private to its OTG core, and `common_init` enables and resets the
                // core through `rcc::enable_and_reset` right after this.
                rcc.ahb5ensr().write(|w| {
                    w.set_otg1ens(true);
                    w.set_otgphy1ens(true);
                });
                rcc.ahb5rstsr().write(|w| {
                    w.set_otg1phyctlrsts(true);
                    w.set_otg1rsts(true);
                    w.set_otgphy1rsts(true);
                });
                rcc.ahb5rstcr().write(|w| w.set_otg1phyctlrstc(true));
                // "Required few clock cycles before accessing USB PHY Controller
                // Registers" (ST's example waits 1 ms).
                crate::wait::block_for_us(1000);
                // The trims (TRIM1CR / TRIM2CR) keep their reset values, which are the
                // recommended ones (RM0486 Rev 4, §74.5, pp. 3930-3934).
                crate::pac::OTG1PHYCTL.cr().modify(|w| w.set_fsel(fsel));
                rcc.ahb5rstcr().write(|w| w.set_otgphy1rstc(true));
                // "Required few clock cycles before Releasing Reset" (1 ms again).
                crate::wait::block_for_us(1000);
                rcc.ahb5rstcr().write(|w| w.set_otg1rstc(true));
            }
        }

        impl Instance for crate::peripherals::USB1_OTG_HS {
            type Interrupt = crate::interrupt::typelevel::$irq;
        }
    };

    (USB2_OTG_HS, otg, $block:ident, GLOBAL, $irq:ident) => {
        impl crate::peripherals::USB2_OTG_HS {
            cfg_select! {
                stm32n6 => {
                    // Second instance, identical to the first — RM0486 Rev 4,
                    // §73.3 Table 736, p. 3762.
                    const ENDPOINT_COUNT: usize = 9;
                }
                _ => {
                    compile_error!("USB2_OTG_HS peripheral is not supported by this chip.");
                }
            }
        }

        impl SealedInstance for crate::peripherals::USB2_OTG_HS {
            const HIGH_SPEED: bool = true;

            cfg_select! {
                stm32n6 => {
                    const FIFO_DEPTH_WORDS: u16 = 1024;
                }
                _ => {
                    compile_error!("USB2_OTG_HS peripheral is not supported by this chip.");
                }
            }

            fn regs() -> Otg {
                unsafe { Otg::from_ptr(crate::pac::USB2_OTG_HS.as_ptr()) }
            }

            fn state() -> State<'static> {
                use embassy_usb_synopsys_otg::StateStorage;
                use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;

                const EP_COUNT: usize = crate::peripherals::USB2_OTG_HS::ENDPOINT_COUNT;
                static STATE: StateStorage<EP_COUNT> = StateStorage::new(CriticalSectionRawMutex::new());
                STATE.as_state()
            }

            fn phy_init() {
                // Same sequence as USB1_OTG_HS above, on PHY2.
                let fsel = fsel_from_freq(<Self as crate::rcc::SealedRccPeripheral>::frequency());
                let rcc = crate::pac::RCC;

                rcc.ahb5ensr().write(|w| {
                    w.set_otg2ens(true);
                    w.set_otgphy2ens(true);
                });
                rcc.ahb5rstsr().write(|w| {
                    w.set_otg2phyctlrsts(true);
                    w.set_otg2rsts(true);
                    w.set_otgphy2rsts(true);
                });
                rcc.ahb5rstcr().write(|w| w.set_otg2phyctlrstc(true));
                crate::wait::block_for_us(1000);
                crate::pac::OTG2PHYCTL.cr().modify(|w| w.set_fsel(fsel));
                rcc.ahb5rstcr().write(|w| w.set_otgphy2rstc(true));
                crate::wait::block_for_us(1000);
                rcc.ahb5rstcr().write(|w| w.set_otg2rstc(true));
            }
        }

        impl Instance for crate::peripherals::USB2_OTG_HS {
            type Interrupt = crate::interrupt::typelevel::$irq;
        }
    };
);

// ======== USB Host Mode ========

#[cfg(feature = "usb-host")]
mod host_impl {
    use core::marker::PhantomData;

    use embassy_usb_synopsys_otg::PhyType;
    use embassy_usb_synopsys_otg::host::{
        HostState, OtgHost as OtgHostDriver, OtgHostInstance, on_host_interrupt as on_host_interrupt_impl,
    };

    use super::*;

    /// Per-instance host state, analogous to `SealedInstance::state()` for device mode.
    #[allow(private_bounds)]
    pub(super) trait SealedHostInstance: Instance {
        fn host_state() -> HostState<'static>;
    }

    foreach_interrupt!(
        (USB_OTG_FS, otg, $block:ident, GLOBAL, $irq:ident) => {
            impl SealedHostInstance for crate::peripherals::USB_OTG_FS {
                fn host_state() -> HostState<'static> {
                    use embassy_usb_synopsys_otg::host::HostStateStorage;
                    use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;

                    const CH_COUNT: usize = crate::peripherals::USB_OTG_FS::HOST_CHANNEL_COUNT;
                    static STATE: HostStateStorage<CH_COUNT> = HostStateStorage::new(CriticalSectionRawMutex::new());
                    STATE.as_host_state()
                }
            }
        };
        (USB_OTG_HS, otg, $block:ident, GLOBAL, $irq:ident) => {
            impl SealedHostInstance for crate::peripherals::USB_OTG_HS {
                fn host_state() -> HostState<'static> {
                    use embassy_usb_synopsys_otg::host::HostStateStorage;
                    use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;

                    const CH_COUNT: usize = crate::peripherals::USB_OTG_HS::HOST_CHANNEL_COUNT;
                    static STATE: HostStateStorage<CH_COUNT> = HostStateStorage::new(CriticalSectionRawMutex::new());
                    STATE.as_host_state()
                }
            }
        };
    );

    /// USB host interrupt handler.
    #[allow(private_bounds)]
    pub struct HostInterruptHandler<T: SealedHostInstance> {
        _marker: PhantomData<T>,
    }

    impl<T: SealedHostInstance> interrupt::typelevel::Handler<T::Interrupt> for HostInterruptHandler<T> {
        unsafe fn on_interrupt() {
            let r = T::regs();
            on_host_interrupt_impl(r, &T::host_state());
        }
    }

    /// USB host driver.
    #[allow(private_interfaces, private_bounds)]
    pub struct HostDriver<'d, T: SealedHostInstance> {
        phantom: PhantomData<&'d mut T>,
        inner: OtgHostDriver<'d>,
    }

    #[allow(private_bounds)]
    impl<'d, T: SealedHostInstance> HostDriver<'d, T> {
        /// Initializes USB OTG peripheral in host mode with internal Full-Speed PHY.
        pub fn new_fs_host(
            _peri: crate::Peri<'d, T>,
            dp: crate::Peri<'d, impl DpPin<T>>,
            dm: crate::Peri<'d, impl DmPin<T>>,
            _irq: impl interrupt::typelevel::Binding<T::Interrupt, HostInterruptHandler<T>> + 'd,
        ) -> Self {
            #[cfg(usb_alternate_function)]
            {
                set_as_af!(dp, AfType::output(OutputType::PushPull, Speed::VeryHigh)).persist();
                set_as_af!(dm, AfType::output(OutputType::PushPull, Speed::VeryHigh)).persist();
            }
            #[cfg(not(usb_alternate_function))]
            let _ = (dp, dm);

            super::super::common_init::<T>();

            // The ULPI clock has to be disabled for an internal PHY.
            // Left enabled, the OTG_HS core waits on an absent external ULPI PHY
            // and never enters host mode, so no downstream device is ever detected.
            #[cfg(any(stm32f2, rcc_f4_f407, rcc_f4_f429, rcc_f4_f446, stm32f7))]
            if T::HIGH_SPEED {
                critical_section::with(|_| {
                    let rcc = crate::pac::RCC;
                    rcc.ahb1enr().modify(|w| w.set_usb_otg_hs_ulpien(false));
                    rcc.ahb1lpenr().modify(|w| w.set_usb_otg_hs_ulpilpen(false));
                });
            }

            #[cfg(stm32h7)]
            critical_section::with(|_| {
                let rcc = crate::pac::RCC;
                if T::HIGH_SPEED {
                    rcc.ahb1enr().modify(|w| w.set_usb_otg_hs_ulpien(false));
                    rcc.ahb1lpenr().modify(|w| w.set_usb_otg_hs_ulpilpen(false));
                }
                // Only the RM0399/RM0433 parts have the second (full-speed) OTG.
                #[cfg(any(rcc_h7, rcc_h7rm0433))]
                if !T::HIGH_SPEED {
                    rcc.ahb1enr().modify(|w| w.set_usb_otg_fs_ulpien(false));
                    rcc.ahb1lpenr().modify(|w| w.set_usb_otg_fs_ulpilpen(false));
                }
            });

            let instance = OtgHostInstance {
                regs: T::regs(),
                state: T::host_state(),
                fifo_depth_words: T::FIFO_DEPTH_WORDS,
                phy_type: PhyType::InternalFullSpeed,
            };

            Self {
                inner: OtgHostDriver::new(instance),
                phantom: PhantomData,
            }
        }

        /// Initializes USB OTG peripheral in host mode with internal High-Speed PHY.
        pub fn new_hs_host(
            _peri: crate::Peri<'d, T>,
            dp: crate::Peri<'d, impl DpPin<T>>,
            dm: crate::Peri<'d, impl DmPin<T>>,
            _irq: impl interrupt::typelevel::Binding<T::Interrupt, HostInterruptHandler<T>> + 'd,
        ) -> Self {
            #[cfg(usb_alternate_function)]
            {
                set_as_af!(dp, AfType::output(OutputType::PushPull, Speed::VeryHigh)).persist();
                set_as_af!(dm, AfType::output(OutputType::PushPull, Speed::VeryHigh)).persist();
            }
            #[cfg(not(usb_alternate_function))]
            let _ = (dp, dm);

            super::super::common_init::<T>();

            // Same PHY bring-up as the device path, for the internal HS PHY.
            #[cfg(any(all(stm32u5, peri_usb_otg_hs), all(stm32wba, peri_usb_otg_hs)))]
            otghs_phy_enable();

            let instance = OtgHostInstance {
                regs: T::regs(),
                state: T::host_state(),
                fifo_depth_words: T::FIFO_DEPTH_WORDS,
                phy_type: PhyType::InternalHighSpeed,
            };

            Self {
                inner: OtgHostDriver::new(instance),
                phantom: PhantomData,
            }
        }
    }

    #[allow(private_bounds)]
    impl<'d, T: SealedHostInstance> embassy_usb_driver::host::UsbHostController<'d> for HostDriver<'d, T> {
        type Allocator = <OtgHostDriver<'d> as embassy_usb_driver::host::UsbHostController<'d>>::Allocator;

        fn allocator(&self) -> Self::Allocator {
            self.inner.allocator()
        }

        async fn wait_for_device_event(&mut self) -> embassy_usb_driver::host::DeviceEvent {
            self.inner.wait_for_device_event().await
        }

        async fn bus_reset(&mut self) {
            self.inner.bus_reset().await
        }
    }
}

#[cfg(feature = "usb-host")]
pub use host_impl::*;

fn calculate_trdt<T: Instance>(speed: Dspd) -> u8 {
    let ahb_freq = T::bus_frequency().0;
    match speed {
        Dspd::HIGH_SPEED => {
            // From RM0431 (F72xx), RM0090 (F429), RM0390 (F446)
            if ahb_freq >= 30_000_000 || cfg!(stm32h7rs) {
                0x9
            } else {
                panic!("AHB frequency is too low")
            }
        }
        Dspd::FULL_SPEED_EXTERNAL | Dspd::FULL_SPEED_INTERNAL => {
            // From RM0431 (F72xx), RM0090 (F429)
            match ahb_freq {
                0..=14_199_999 => panic!("AHB frequency is too low"),
                14_200_000..=14_999_999 => 0xF,
                15_000_000..=15_999_999 => 0xE,
                16_000_000..=17_199_999 => 0xD,
                17_200_000..=18_499_999 => 0xC,
                18_500_000..=19_999_999 => 0xB,
                20_000_000..=21_799_999 => 0xA,
                21_800_000..=23_999_999 => 0x9,
                24_000_000..=27_499_999 => 0x8,
                27_500_000..=31_999_999 => 0x7, // 27.7..32 in code from CubeIDE
                32_000_000..=u32::MAX => 0x6,
            }
        }
        _ => unimplemented!(),
    }
}
