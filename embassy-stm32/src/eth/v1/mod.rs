// The v1c ethernet driver was ported to embassy from the awesome stm32-eth project (https://github.com/stm32-rs/stm32-eth).

mod descriptors;

use core::marker::PhantomData;
use core::sync::atomic::{Ordering, fence};

use embassy_hal_internal::Peri;

#[cfg(feature = "ptp")]
mod ptp;

#[cfg(feature = "ptp")]
pub use ptp::{PtpClock, PtpClockConfig, PtpSubsecondIncrement, PtpTimeProvider};

pub(crate) use self::descriptors::{RDes, RDesInfo, TDes};
use super::ring::{RDesRing, TDesRing};
use super::*;
#[cfg(eth_v1a)]
use crate::gpio::Pull;
use crate::gpio::{AfType, Flex, OutputType, Speed};
use crate::interrupt;
use crate::interrupt::InterruptExt;
#[cfg(eth_v1a)]
use crate::pac::AFIO;
#[cfg(any(eth_v1b, eth_v1c))]
use crate::pac::SYSCFG;
use crate::pac::eth::vals::{Dm, Fes, Ifg, Pbl, Rps, Rsf, Tps, Tsf};
use crate::pac::{ETH, RCC};
use crate::rcc::{MaybeWakeGuard, PowerMode};

/// Interrupt handler.
pub struct InterruptHandler<T: Instance> {
    _marker: PhantomData<T>,
}

impl<T: Instance> interrupt::typelevel::Handler<T::Interrupt> for InterruptHandler<T> {
    unsafe fn on_interrupt() {
        WAKER.wake();

        // TODO: Check and clear more flags
        let dma = ETH.ethernet_dma();

        dma.dmasr().modify(|w| {
            w.set_ts(true);
            w.set_rs(true);
            w.set_nis(true);
        });
        // Delay two peripheral's clock
        dma.dmasr().read();
        dma.dmasr().read();
    }
}

/// Ethernet driver.
pub struct Ethernet<'d, T: Instance, P: Phy> {
    _peri: Peri<'d, T>,
    pub(crate) wake_guard: MaybeWakeGuard,
    pub(crate) link_status: LinkStatus,
    pub(crate) tx: TDesRing<'d>,
    pub(crate) rx: RDesRing<'d>,

    _pins: Pins<'d>,
    pub(crate) phy: P,
    pub(crate) mac_addr: [u8; 6],
    #[cfg(feature = "ptp")]
    ptp_clock_taken: bool,
}

/// Pins of ethernet driver.
enum Pins<'d> {
    #[allow(unused)]
    Rmii([Flex<'d>; 7]),
    #[allow(unused)]
    Mii([Flex<'d>; 12]),
}

#[cfg(eth_v1a)]
macro_rules! config_in_pins {
    ($($pin:ident),*) => {
        let ($($pin,)*) = critical_section::with(|_| {
            ($(
                // TODO properly create a set_as_input function
                set_as_af!($pin, AfType::input(Pull::None)),
            )*)
        });
    }
}

#[cfg(eth_v1a)]
macro_rules! config_af_pins {
    ($($pin:ident),*) => {
        let ($($pin,)*) = critical_section::with(|_| {
            ($(
                set_as_af!($pin, AfType::output(OutputType::PushPull, Speed::VeryHigh)),
            )*)
        });
    };
}

#[cfg(any(eth_v1b, eth_v1c))]
macro_rules! config_pins {
    ($($pin:ident),*) => {
        let ($($pin,)*) = critical_section::with(|_| {
            ($(
                set_as_af!($pin, AfType::output(OutputType::PushPull, Speed::VeryHigh)),
            )*)
        });
    };
}

impl<'d, T: Instance, SMA: sma::Instance> Ethernet<'d, T, GenericPhy<Sma<'d, SMA>>> {
    /// Create a new RMII ethernet driver using 7 pins.
    ///
    /// This function uses a [`GenericPhy::new_auto`] as PHY, created using the
    /// provided [`SMA`](sma::Instance), and MDIO and MDC pins.
    ///
    /// See [`Ethernet::new_with_phy`] for creating an RMII ethernet
    /// river with a non-standard PHY.
    ///
    /// Returns [`crate::eth::Error`] if DMA reset or PHY initialization times out,
    /// or if no PHY is found. DMA remains inactive on error.
    ///
    /// safety: the returned instance is not leak-safe
    pub fn new<const TX: usize, const RX: usize, #[cfg(afio)] A>(
        queue: &'d mut PacketQueue<TX, RX>,
        peri: Peri<'d, T>,
        ref_clk: Peri<'d, if_afio!(impl RefClkPin<T, A>)>,
        crs: Peri<'d, if_afio!(impl CRSPin<T, A>)>,
        rx_d0: Peri<'d, if_afio!(impl RXD0Pin<T, A>)>,
        rx_d1: Peri<'d, if_afio!(impl RXD1Pin<T, A>)>,
        tx_d0: Peri<'d, if_afio!(impl TXD0Pin<T, A>)>,
        tx_d1: Peri<'d, if_afio!(impl TXD1Pin<T, A>)>,
        tx_en: Peri<'d, if_afio!(impl TXEnPin<T, A>)>,
        mac_addr: [u8; 6],
        sma: Peri<'d, SMA>,
        mdio: Peri<'d, if_afio!(impl MDIOPin<SMA, A>)>,
        mdc: Peri<'d, if_afio!(impl MDCPin<SMA, A>)>,
        irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
    ) -> Result<Self, crate::eth::Error> {
        let sma = Sma::new(sma, mdio, mdc);
        let phy = GenericPhy::new_auto(sma);

        Self::new_with_phy(
            queue, peri, ref_clk, crs, rx_d0, rx_d1, tx_d0, tx_d1, tx_en, irq, mac_addr, phy,
        )
    }

    /// Create a new MII ethernet driver using 14 pins.
    ///
    /// This function uses a [`GenericPhy::new_auto`] as PHY, created using the
    /// provided [`SMA`](sma::Instance), and MDIO and MDC pins.
    ///
    /// See [`Ethernet::new_mii_with_phy`] for creating an RMII ethernet
    /// river with a non-standard PHY.
    /// Returns [`crate::eth::Error`] if DMA reset or PHY initialization times out,
    /// or if no PHY is found. DMA remains inactive on error.
    ///
    pub fn new_mii<const TX: usize, const RX: usize, #[cfg(afio)] A>(
        queue: &'d mut PacketQueue<TX, RX>,
        peri: Peri<'d, T>,
        rx_clk: Peri<'d, if_afio!(impl RXClkPin<T, A>)>,
        tx_clk: Peri<'d, if_afio!(impl TXClkPin<T, A>)>,
        rxdv: Peri<'d, if_afio!(impl RXDVPin<T, A>)>,
        rx_d0: Peri<'d, if_afio!(impl RXD0Pin<T, A>)>,
        rx_d1: Peri<'d, if_afio!(impl RXD1Pin<T, A>)>,
        rx_d2: Peri<'d, if_afio!(impl RXD2Pin<T, A>)>,
        rx_d3: Peri<'d, if_afio!(impl RXD3Pin<T, A>)>,
        tx_d0: Peri<'d, if_afio!(impl TXD0Pin<T, A>)>,
        tx_d1: Peri<'d, if_afio!(impl TXD1Pin<T, A>)>,
        tx_d2: Peri<'d, if_afio!(impl TXD2Pin<T, A>)>,
        tx_d3: Peri<'d, if_afio!(impl TXD3Pin<T, A>)>,
        tx_en: Peri<'d, if_afio!(impl TXEnPin<T, A>)>,
        mac_addr: [u8; 6],
        sma: Peri<'d, SMA>,
        mdio: Peri<'d, if_afio!(impl MDIOPin<SMA, A>)>,
        mdc: Peri<'d, if_afio!(impl MDCPin<SMA, A>)>,
        irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
    ) -> Result<Self, crate::eth::Error> {
        let sma = Sma::new(sma, mdio, mdc);
        let phy = GenericPhy::new_auto(sma);

        Self::new_mii_with_phy(
            queue, peri, rx_clk, tx_clk, rxdv, rx_d0, rx_d1, rx_d2, rx_d3, tx_d0, tx_d1, tx_d2, tx_d3, tx_en, irq,
            mac_addr, phy,
        )
    }
}

impl<'d, T: Instance, P: Phy> Ethernet<'d, T, P> {
    /// Returns [`crate::eth::Error`] if DMA reset or PHY initialization fails.
    /// DMA remains inactive on error.
    ///
    /// safety: the returned instance is not leak-safe
    pub fn new_with_phy<const TX: usize, const RX: usize, #[cfg(afio)] A>(
        queue: &'d mut PacketQueue<TX, RX>,
        peri: Peri<'d, T>,
        ref_clk: Peri<'d, if_afio!(impl RefClkPin<T, A>)>,
        crs: Peri<'d, if_afio!(impl CRSPin<T, A>)>,
        rx_d0: Peri<'d, if_afio!(impl RXD0Pin<T, A>)>,
        rx_d1: Peri<'d, if_afio!(impl RXD1Pin<T, A>)>,
        tx_d0: Peri<'d, if_afio!(impl TXD0Pin<T, A>)>,
        tx_d1: Peri<'d, if_afio!(impl TXD1Pin<T, A>)>,
        tx_en: Peri<'d, if_afio!(impl TXEnPin<T, A>)>,
        irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        mac_addr: [u8; 6],
        phy: P,
    ) -> Result<Self, crate::eth::Error> {
        #[cfg(eth_v1a)]
        config_in_pins!(ref_clk, rx_d0, rx_d1);
        #[cfg(eth_v1a)]
        config_af_pins!(tx_d0, tx_d1, tx_en);
        #[cfg(eth_v1a)]
        let crs = Flex::new(crs);

        #[cfg(any(eth_v1b, eth_v1c))]
        config_pins!(ref_clk, crs, rx_d0, rx_d1, tx_d0, tx_d1, tx_en);

        let pins = Pins::Rmii([ref_clk, crs, rx_d0, rx_d1, tx_d0, tx_d1, tx_en]);

        Self::new_inner(queue, peri, irq, pins, phy, mac_addr, true)
    }

    fn new_inner<const TX: usize, const RX: usize>(
        queue: &'d mut PacketQueue<TX, RX>,
        peri: Peri<'d, T>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        pins: Pins<'d>,
        phy: P,
        mac_addr: [u8; 6],
        rmii_mii_sel: bool,
    ) -> Result<Self, crate::eth::Error> {
        // Enable the necessary Clocks
        #[cfg(eth_v1a)]
        critical_section::with(|_| {
            RCC.apb2enr().modify(|w| w.set_afioen(true));

            // Select (R)MII (Reduced Media Independent Interface)
            // Must be done prior to enabling peripheral clock
            AFIO.mapr().modify(|w| {
                w.set_mii_rmii_sel(rmii_mii_sel);
                w.set_swj_cfg(crate::pac::afio::vals::SwjCfg::NoOp);
            });

            RCC.ahbenr().modify(|w| {
                w.set_ethen(true);
                w.set_ethtxen(true);
                w.set_ethrxen(true);
            });
        });

        #[cfg(any(eth_v1b, eth_v1c))]
        critical_section::with(|_| {
            RCC.ahb1enr().modify(|w| {
                w.set_ethen(true);
                w.set_ethtxen(true);
                w.set_ethrxen(true);
            });

            // (R)MII ((Reduced) Media Independent Interface)
            SYSCFG.pmc().modify(|w| w.set_mii_rmii_sel(rmii_mii_sel));
        });

        let dma = T::regs().ethernet_dma();
        let mac = T::regs().ethernet_mac();

        // Reset and wait
        // Do not attach descriptors if the hardware never completes reset.
        dma.dmabmr().modify(|w| w.set_sr(true));
        if !crate::eth::wait_for(|| !dma.dmabmr().read().sr(), crate::eth::MAC_RESET_TIMEOUT_US) {
            return Err(crate::eth::Error::DmaResetTimeout);
        }

        #[cfg(any(eth_v1b, eth_v1c))]
        // === Enable Enhanced Descriptor Format FIRST (before any descriptor setup) ===
        // This must be set before the DMA starts fetching descriptors.
        // It changes descriptor size from 4 words (16 bytes) to 8 words (32 bytes).
        dma.dmabmr().modify(|w| w.set_edfe(true));

        mac.maccr().modify(|w| {
            w.set_ifg(Ifg::Ifg96); // inter frame gap 96 bit times
            // Strip padding and FCS from received frames.
            #[cfg(any(eth_v1b, eth_v1c))]
            {
                w.set_apcs(true);
                w.set_cstf(true);
            }
            // This MAC has no CSTF. Rather than have the FCS stripped off some frames and
            // not others, leave stripping off entirely and take the FCS off the length in
            // software, in `RDesRing::pop_packet`.
            #[cfg(eth_v1a)]
            w.set_apcs(false);
            w.set_fes(Fes::Fes100); // fast ethernet speed
            w.set_dm(Dm::FullDuplex); // full duplex
            #[cfg(any(eth_v1b, eth_v1c))]
            w.set_ipco(true); // === Enable IPv4/TCP/UDP checksum offload ===
            // TODO: Carrier sense ? ECRSFD
        });

        // Set the mac to pass all multicast packets
        mac.macffr().modify(|w| {
            w.set_pam(true);
        });

        // Note: Writing to LR triggers synchronisation of both LR and HR into the MAC core,
        // so the LR write must happen after the HR write.
        mac.maca0hr()
            .modify(|w| w.set_maca0h(u16::from(mac_addr[4]) | (u16::from(mac_addr[5]) << 8)));
        mac.maca0lr().write(|w| {
            w.set_maca0l(
                u32::from(mac_addr[0])
                    | (u32::from(mac_addr[1]) << 8)
                    | (u32::from(mac_addr[2]) << 16)
                    | (u32::from(mac_addr[3]) << 24),
            )
        });

        // pause time
        mac.macfcr().modify(|w| w.set_pt(0x100));

        // Transfer and Forward, Receive and Forward
        dma.dmaomr().modify(|w| {
            w.set_tsf(Tsf::StoreForward);
            w.set_rsf(Rsf::StoreForward);
        });

        dma.dmabmr().modify(|w| {
            w.set_pbl(Pbl::Pbl32) // programmable burst length - 32 ?
        });

        // TODO MTU size setting not found for v1 ethernet, check if correct
        // PHY initialization uses MDIO but must finish before DMA owns queue descriptors.
        let mut phy = phy;
        phy.phy_reset()?;
        phy.phy_init()?;

        let this = Self {
            _peri: peri,
            _pins: pins,
            phy,
            mac_addr,
            wake_guard: MaybeWakeGuard::new(PowerMode::Sleep),
            link_status: LinkStatus::Down,
            tx: TDesRing::new(
                &mut queue.tx_desc,
                &mut queue.tx_buf,
                #[cfg(feature = "ptp")]
                queue.tx_timestamps.as_mut_view(),
            ),
            rx: RDesRing::new(&mut queue.rx_desc, &mut queue.rx_buf),
            #[cfg(feature = "ptp")]
            ptp_clock_taken: false,
        };

        fence(Ordering::SeqCst);

        let dma = T::regs().ethernet_dma();

        dma.dmaomr().modify(|w| {
            w.set_ftf(true); // flush transmit fifo (queue)
            w.set_st(true); // start transmitting channel
            w.set_sr(true); // start receiving channel
        });

        ETH.ethernet_dma().dmarpdr().write(|w| w.set_rpd(0));

        // Enable interrupts
        dma.dmaier().modify(|w| {
            w.set_nise(true);
            w.set_rie(true);
            w.set_tie(true);
        });

        interrupt::ETH.unpend();
        unsafe { interrupt::ETH.enable() };

        Ok(this)
    }

    /// Create a new MII ethernet driver using 12 pins.
    ///
    /// Returns [`crate::eth::Error`] if DMA reset or PHY initialization fails.
    /// DMA remains inactive on error.
    pub fn new_mii_with_phy<const TX: usize, const RX: usize, #[cfg(afio)] A>(
        queue: &'d mut PacketQueue<TX, RX>,
        peri: Peri<'d, T>,
        rx_clk: Peri<'d, if_afio!(impl RXClkPin<T, A>)>,
        tx_clk: Peri<'d, if_afio!(impl TXClkPin<T, A>)>,
        rxdv: Peri<'d, if_afio!(impl RXDVPin<T, A>)>,
        rx_d0: Peri<'d, if_afio!(impl RXD0Pin<T, A>)>,
        rx_d1: Peri<'d, if_afio!(impl RXD1Pin<T, A>)>,
        rx_d2: Peri<'d, if_afio!(impl RXD2Pin<T, A>)>,
        rx_d3: Peri<'d, if_afio!(impl RXD3Pin<T, A>)>,
        tx_d0: Peri<'d, if_afio!(impl TXD0Pin<T, A>)>,
        tx_d1: Peri<'d, if_afio!(impl TXD1Pin<T, A>)>,
        tx_d2: Peri<'d, if_afio!(impl TXD2Pin<T, A>)>,
        tx_d3: Peri<'d, if_afio!(impl TXD3Pin<T, A>)>,
        tx_en: Peri<'d, if_afio!(impl TXEnPin<T, A>)>,
        irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        mac_addr: [u8; 6],
        phy: P,
    ) -> Result<Self, crate::eth::Error> {
        #[cfg(eth_v1a)]
        config_in_pins!(rx_clk, tx_clk, rx_d0, rx_d1, rx_d2, rx_d3, rxdv);
        #[cfg(eth_v1a)]
        config_af_pins!(tx_d0, tx_d1, tx_d2, tx_d3, tx_en);

        #[cfg(any(eth_v1b, eth_v1c))]
        config_pins!(
            rx_clk, tx_clk, rxdv, rx_d0, rx_d1, rx_d2, rx_d3, tx_d0, tx_d1, tx_d2, tx_d3, tx_en
        );

        let pins = Pins::Mii([
            rx_clk, tx_clk, rxdv, rx_d0, rx_d1, rx_d2, rx_d3, tx_d0, tx_d1, tx_d2, tx_d3, tx_en,
        ]);

        Self::new_inner(queue, peri, irq, pins, phy, mac_addr, false)
    }

    /// Start the Ethernet MAC PTP clock.
    #[cfg(feature = "ptp")]
    pub fn start_ptp(&mut self, config: PtpClockConfig) -> PtpClock<T> {
        if self.ptp_clock_taken {
            panic!("Ethernet PTP clock already started");
        }

        let clock = PtpClock::start(config);
        self.ptp_clock_taken = true;
        clock
    }
}

impl From<LinkSpeed> for Fes {
    fn from(value: LinkSpeed) -> Self {
        match value {
            LinkSpeed::Mbps10 => Self::Fes10,
            LinkSpeed::Mbps100 => Self::Fes100,
        }
    }
}

impl From<LinkDuplex> for Dm {
    fn from(value: LinkDuplex) -> Self {
        match value {
            LinkDuplex::Half => Self::HalfDuplex,
            LinkDuplex::Full => Self::FullDuplex,
        }
    }
}

impl<'d, T: Instance, P: Phy> Ethernet<'d, T, P> {
    pub(crate) fn set_link_mode(&mut self, link_mode: LinkMode) {
        T::regs().ethernet_mac().maccr().modify(|w| {
            w.set_dm(link_mode.duplex.into());
            w.set_fes(link_mode.speed.into());
        });
    }

    pub(crate) fn set_link_down(&mut self) {
        T::regs().ethernet_mac().maccr().modify(|w| {
            w.set_re(false);
            w.set_te(false);
        });

        // flush stale frames
        let dma = T::regs().ethernet_dma();
        dma.dmaomr().modify(|w| w.set_ftf(true));
        if !crate::eth::wait_for(|| !dma.dmaomr().read().ftf(), crate::eth::DMA_STOP_TIMEOUT_US) {
            warn!("Ethernet TX FIFO flush timed out");
        }
    }

    pub(crate) fn set_link_up(&mut self) {
        T::regs().ethernet_mac().maccr().modify(|w| {
            w.set_re(true);
            w.set_te(true);
        });
    }
}

impl<'d, T: Instance, P: Phy> Drop for Ethernet<'d, T, P> {
    fn drop(&mut self) {
        let dma = T::regs().ethernet_dma();

        // Disable the TX DMA and wait for any previous transmissions to be completed.
        // The DMA stops only after the frame in progress has been sent.
        dma.dmaomr().modify(|w| w.set_st(false));
        if !crate::eth::wait_for(
            || dma.dmasr().read().tps() == Tps::Stopped,
            crate::eth::DMA_STOP_TIMEOUT_US,
        ) {
            // Returning would release descriptors that the stalled DMA might still access.
            panic!("Ethernet TX DMA failed to stop");
        }

        // Disable MAC transmitter and receiver
        self.set_link_down();

        // Stop the RX DMA. Frames still queued are discarded, and waiting for them to drain
        // would never finish when the RX ring is full and the DMA is suspended.
        dma.dmaomr().modify(|w| w.set_sr(false));
        if !crate::eth::wait_for(
            || dma.dmasr().read().rps() == Rps::Stopped,
            crate::eth::DMA_STOP_TIMEOUT_US,
        ) {
            // Returning would release descriptors that the stalled DMA might still access.
            panic!("Ethernet RX DMA failed to stop");
        }
    }
}
