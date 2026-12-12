//! NFC tag emulator driver.
//!
//! This driver implements support for emulating an ISO14443-3 card. Anticollision and selection
//! are handled automatically in hardware, then the driver lets you receive and reply to
//! raw ISO14443-3 frames in software.
//!
//! Higher layers such as ISO14443-4 aka ISO-DEP and ISO7816 must be handled on top
//! in software.

#![macro_use]

use core::future::poll_fn;
use core::sync::atomic::{Ordering, compiler_fence};
use core::task::Poll;

use embassy_sync::waitqueue::AtomicWaker;
pub use vals::{Bitframesdd as SddPat, Discardmode as DiscardMode};

use crate::interrupt::InterruptExt;
use crate::pac::NFCT;
use crate::pac::nfct::vals;
use crate::peripherals::NFCT;
use crate::util::slice_in_ram;
use crate::{Peri, interrupt, pac};

/// NFCID1 (aka UID) of different sizes.
#[derive(Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub enum NfcId {
    /// 4-byte UID.
    SingleSize([u8; 4]),
    /// 7-byte UID.
    DoubleSize([u8; 7]),
    /// 10-byte UID.
    TripleSize([u8; 10]),
}

/// The protocol field to be sent in the `SEL_RES` response byte (b6-b7).
#[derive(Default, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub enum SelResProtocol {
    /// Configured for Type 2 Tag platform.
    #[default]
    Type2 = 0,
    /// Configured for Type 4A Tag platform, compliant with ISO/IEC_14443.
    Type4A = 1,
    /// Configured for the NFC-DEP Protocol.
    NfcDep = 2,
    /// Configured for the NFC-DEP Protocol and Type 4A Tag platform.
    NfcDepAndType4A = 3,
}

/// Config for the `NFCT` peripheral driver.
#[derive(Clone)]
pub struct Config {
    /// NFCID1 to use during autocollision.
    pub nfcid1: NfcId,
    /// SDD pattern to be sent in `SENS_RES`.
    pub sdd_pat: SddPat,
    /// Platform config to be sent in `SEL_RES`.
    pub plat_conf: u8,
    /// Protocol to be sent in the `SEL_RES` response.
    pub protocol: SelResProtocol,
}

/// Interrupt handler.
pub struct InterruptHandler {
    _private: (),
}

impl interrupt::typelevel::Handler<interrupt::typelevel::NFCT> for InterruptHandler {
    unsafe fn on_interrupt() {
        trace!("irq");
        pac::NFCT.inten().write(|w| w.0 = 0);
        WAKER.wake();
    }
}

static WAKER: AtomicWaker = AtomicWaker::new();

/// NFC error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub enum Error {
    /// Rx Error received while waiting for frame
    RxError,
    /// Rx buffer was overrun, increase your buffer size to resolve this
    RxOverrun,
    /// Lost field.
    Deactivated,
    /// Collision
    Collision,
    /// The buffer is not in data RAM. It's most likely in flash, and nRF's DMA cannot access flash.
    BufferNotInRAM,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::RxError => f.write_str("rx error received while waiting for frame"),
            Self::RxOverrun => f.write_str("rx buffer was overrun"),
            Self::Deactivated => f.write_str("lost field: deactivated"),
            Self::Collision => f.write_str("collision"),
            Self::BufferNotInRAM => {
                f.write_str("buffer not in RAM: buffer is likely in flash which nRF DMA cannot access")
            }
        }
    }
}

impl core::error::Error for Error {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Off,
    Selected { from_halt: bool },
    Halted,
}

/// NFC tag emulator driver.
pub struct NfcT<'d> {
    _p: Peri<'d, NFCT>,
    rx_buf: [u8; 256],
    tx_buf: [u8; 256],
    state: State,
}

impl<'d> NfcT<'d> {
    /// Create an Nfc Tag driver
    ///
    /// With the `nfc-pins-as-gpio` feature the NFC pins are GPIOs, and the
    /// NFCT receives nothing on them.
    pub fn new(
        _p: Peri<'d, NFCT>,
        _irq: impl interrupt::typelevel::Binding<interrupt::typelevel::NFCT, InterruptHandler> + 'd,
        config: &Config,
    ) -> Self {
        let r = pac::NFCT;

        // Power-cycle the peripheral through its undocumented POWER register
        // at 0xFFC (the workaround of nRF52 erratum 141). On the nRF54L the
        // address reads 0 and writing it has no effect.
        #[cfg(not(feature = "_nrf54l"))]
        unsafe {
            let reset = (r.as_ptr() as *mut u32).add(0xFFC / 4);
            reset.write_volatile(0);
            reset.read_volatile();
            reset.write_volatile(1);
        }

        // On the nRF54L the NFC pads are switched in the peripheral rather
        // than in UICR. They are on after reset, but a bootloader may have
        // turned them off; with `nfc-pins-as-gpio` they stay GPIOs, as
        // `embassy_nrf::init` set them.
        #[cfg(all(feature = "_nrf54l", not(feature = "nfc-pins-as-gpio")))]
        r.padconfig().write(|w| w.set_enable(true));

        let nfcid_size = match &config.nfcid1 {
            NfcId::SingleSize(bytes) => {
                r.nfcid1().last().write(|w| w.0 = u32::from_be_bytes(*bytes));

                vals::Nfcidsize::Nfcid1single
            }
            NfcId::DoubleSize(bytes) => {
                let (bytes, chunk) = bytes.split_last_chunk::<4>().unwrap();
                r.nfcid1().last().write(|w| w.0 = u32::from_be_bytes(*chunk));

                let mut chunk = [0u8; 4];
                chunk[1..].copy_from_slice(bytes);
                r.nfcid1().secondlast().write(|w| w.0 = u32::from_be_bytes(chunk));

                vals::Nfcidsize::Nfcid1double
            }
            NfcId::TripleSize(bytes) => {
                let (bytes, chunk) = bytes.split_last_chunk::<4>().unwrap();
                r.nfcid1().last().write(|w| w.0 = u32::from_be_bytes(*chunk));

                let (bytes, chunk2) = bytes.split_last_chunk::<3>().unwrap();
                let mut chunk = [0u8; 4];
                chunk[1..].copy_from_slice(chunk2);
                r.nfcid1().secondlast().write(|w| w.0 = u32::from_be_bytes(chunk));

                let mut chunk = [0u8; 4];
                chunk[1..].copy_from_slice(bytes);
                r.nfcid1().thirdlast().write(|w| w.0 = u32::from_be_bytes(chunk));

                vals::Nfcidsize::Nfcid1triple
            }
        };

        r.sensres().write(|w| {
            w.set_nfcidsize(nfcid_size);
            w.set_bitframesdd(config.sdd_pat);
            w.set_platfconfig(config.plat_conf & 0xF);
        });

        r.selres().write(|w| {
            w.set_protocol(config.protocol as u8);
        });

        // errata
        #[cfg(feature = "nrf52832")]
        unsafe {
            // Errata 57 nrf52832 only
            //(0x40005610 as *mut u32).write_volatile(0x00000005);
            //(0x40005688 as *mut u32).write_volatile(0x00000001);
            //(0x40005618 as *mut u32).write_volatile(0x00000000);
            //(0x40005614 as *mut u32).write_volatile(0x0000003F);

            // Errata 98
            (0x4000568C as *mut u32).write_volatile(0x00038148);
        }

        r.inten().write(|w| w.0 = 0);

        interrupt::NFCT.unpend();
        unsafe { interrupt::NFCT.enable() };

        // clear all shorts
        r.shorts().write(|_| {});

        let res = Self {
            _p,
            tx_buf: [0u8; 256],
            rx_buf: [0u8; 256],
            state: State::Off,
        };

        assert!(slice_in_ram(&res.tx_buf), "TX Buf not in ram");
        assert!(slice_in_ram(&res.rx_buf), "RX Buf not in ram");

        res
    }

    fn set_autocolres(enabled: bool) {
        #[cfg(not(feature = "nrf52832"))]
        pac::NFCT
            .autocolresconfig()
            .write(|w| w.0 = if enabled { 0b10 } else { 0b11 });
        // nrf52832 has AUTOCOLRESCONFIG at an undocumented address, see nrfx:
        // https://github.com/nordicsemi/nrfx/blob/5822caf07442042310103c391dd91cbcaaaa1beb/drivers/src/nrfx_nfct.c#L979-L999
        #[cfg(feature = "nrf52832")]
        unsafe {
            let autocolresconfig = 0x4000559C as *mut u32;
            let value = autocolresconfig.read_volatile();
            autocolresconfig.write_volatile(if enabled { value & !1 } else { value | 1 });
        }
    }

    fn anticollision_config() {
        let r = pac::NFCT;

        // enable autocoll
        Self::set_autocolres(true);

        // framedelaymax=4096 is needed to make it work with phones from
        // a certain company named after some fruit.
        r.framedelaymin().write(|w| w.set_framedelaymin(1152));
        r.framedelaymax().write(|w| w.set_framedelaymax(4096));
        r.framedelaymode().write(|w| {
            w.set_framedelaymode(vals::Framedelaymode::WindowGrid);
        });
    }

    /// Wait for a reader to select us.
    ///
    /// The ISO14443-3 sense, anticollision and select procedure is handled in hardware.
    ///
    /// While waiting, the card is in the state ISO14443-3 requires after the previous session:
    /// - First activation, or the field was lost since → IDLE (answers REQA and WUPA)
    /// - Else, if [`halt`](Self::halt) was called → HALT (answers only WUPA)
    /// - Else, if the previous session started with a WUPA from HALT → HALT
    /// - Else → IDLE
    ///
    /// When this returns, loop calling [`receive`](Self::receive) and responding with
    /// [`transmit`](Self::transmit).
    pub async fn activate(&mut self) {
        let r = pac::NFCT;
        loop {
            if self.state == State::Off || r.events_fieldlost().read() != 0 {
                r.events_fieldlost().write_value(0);
                r.events_fielddetected().write_value(0);
                r.tasks_sense().write_value(1);

                Self::anticollision_config();

                info!("waiting for field");
                poll_fn(|cx| {
                    WAKER.register(cx.waker());

                    if r.events_fielddetected().read() != 0 {
                        r.events_fielddetected().write_value(0);
                        return Poll::Ready(());
                    }

                    r.inten().write(|w| {
                        w.set_fielddetected(true);
                    });
                    Poll::Pending
                })
                .await;

                #[cfg(feature = "time")]
                embassy_time::Timer::after_millis(1).await; // workaround errata 190

                r.events_selected().write_value(0);
                r.tasks_activate().write_value(1);
            } else if let State::Selected { from_halt } = self.state {
                Self::anticollision_config();

                r.events_selected().write_value(0);
                if from_halt {
                    r.tasks_gosleep().write_value(1);
                } else {
                    r.tasks_goidle().write_value(1);
                }
            }

            trace!("Waiting to be selected");
            poll_fn(|cx| {
                let r = pac::NFCT;

                WAKER.register(cx.waker());

                if r.events_selected().read() != 0 || r.events_fieldlost().read() != 0 {
                    return Poll::Ready(());
                }

                r.inten().write(|w| {
                    w.set_selected(true);
                    w.set_fieldlost(true);
                });
                Poll::Pending
            })
            .await;
            if r.events_fieldlost().read() != 0 {
                continue;
            }

            #[cfg(not(feature = "nrf52832"))]
            let from_halt = r.sleepstate().read().sleepstate() == vals::Sleepstate::SleepA;
            // nrf52832 has SLEEPSTATE at an undocumented address, see nrfx:
            // https://github.com/nordicsemi/nrfx/blob/5822caf07442042310103c391dd91cbcaaaa1beb/drivers/src/nrfx_nfct.c#L839
            #[cfg(feature = "nrf52832")]
            let from_halt = unsafe { (0x40005420 as *const u32).read_volatile() } & 1 != 0;

            // disable autocoll
            Self::set_autocolres(false);

            // once anticoll is done, set framedelaymax to the maximum possible.
            // this gives the firmware as much time as possible to reply.
            // higher layer still has to reply faster than the FWT it specifies in the iso14443-4 ATS,
            // but that's not our concern.
            //
            // nrf52832 field is 16bit instead of 20bit. this seems to force a too short timeout, maybe it's a SVD bug?
            #[cfg(not(feature = "nrf52832"))]
            r.framedelaymax().write(|w| w.set_framedelaymax(0xF_FFFF));
            #[cfg(feature = "nrf52832")]
            r.framedelaymax().write(|w| w.set_framedelaymax(0xFFFF));

            self.state = State::Selected { from_halt };
            return;
        }
    }

    /// End the session and put the card in HALT: it answers only WUPA until the field
    /// is reset.
    ///
    /// Call this after a HLTA received before ISO14443-4 activation (RATS), or after
    /// transmitting the S(DESELECT) response. After this, `receive` and `transmit`
    /// return [`Error::Deactivated`]; call [`activate`](Self::activate) again.
    pub fn halt(&mut self) {
        let r = pac::NFCT;
        if !matches!(self.state, State::Selected { .. }) || r.events_fieldlost().read() != 0 {
            return;
        }

        Self::anticollision_config();

        r.events_selected().write_value(0);
        r.tasks_gosleep().write_value(1);
        self.state = State::Halted;
    }

    /// Transmit an ISO14443-3 frame to the reader.
    ///
    /// You must call this only after receiving a frame with [`receive`](Self::receive),
    /// and only once. Higher-layer protocols usually define timeouts, so calling this
    /// too late can cause things to fail.
    ///
    /// This will fail with [`Error::Deactivated`] if we have been deselected due to either
    /// the field being switched off or due to the ISO14443 state machine. When this happens,
    /// you must stop calling [`receive`](Self::receive) and [`transmit`](Self::transmit), reset
    /// all protocol state, and go back to calling [`activate`](Self::activate).
    pub async fn transmit(&mut self, buf: &[u8]) -> Result<(), Error> {
        let r = pac::NFCT;

        if !matches!(self.state, State::Selected { .. }) {
            return Err(Error::Deactivated);
        }

        //Setup DMA
        self.tx_buf[..buf.len()].copy_from_slice(buf);
        r.packetptr().write_value(self.tx_buf.as_ptr() as u32);
        r.maxlen().write(|w| w.0 = buf.len() as _);

        // Set packet length
        r.txd().amount().write(|w| {
            w.set_txdatabits(0);
            w.set_txdatabytes(buf.len() as _);
        });

        r.txd().frameconfig().write(|w| {
            w.set_crcmodetx(true);
            w.set_discardmode(DiscardMode::DiscardEnd);
            w.set_parity(true);
            w.set_sof(true);
        });

        r.events_error().write_value(0);
        r.events_txframeend().write_value(0);
        r.errorstatus().write(|w| w.0 = 0xffff_ffff);

        // Start starttx task
        compiler_fence(Ordering::SeqCst);
        r.tasks_starttx().write_value(1);

        poll_fn(move |cx| {
            trace!("polling tx");
            let r = pac::NFCT;
            WAKER.register(cx.waker());

            if r.events_fieldlost().read() != 0 {
                return Poll::Ready(Err(Error::Deactivated));
            }

            if r.events_txframeend().read() != 0 {
                trace!("Txframend hit, should be finished transmitting");
                return Poll::Ready(Ok(()));
            }

            if r.events_error().read() != 0 {
                trace!("Got error?");
                let errs = r.errorstatus().read();
                r.errorstatus().write(|w| w.0 = 0xFFFF_FFFF);
                trace!("errors: {:08x}", errs.0);
                r.events_error().write_value(0);
                return Poll::Ready(Err(Error::RxError));
            }

            r.inten().write(|w| {
                w.set_txframeend(true);
                w.set_error(true);
                w.set_fieldlost(true);
            });

            Poll::Pending
        })
        .await
    }

    /// Receive an ISO14443-3 frame from the reader.
    ///
    /// After calling this, you must send back a response with [`transmit`](Self::transmit),
    /// and only once. Higher-layer protocols usually define timeouts, so calling this
    /// too late can cause things to fail.
    pub async fn receive(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        let r = pac::NFCT;

        if !matches!(self.state, State::Selected { .. }) {
            return Err(Error::Deactivated);
        }

        r.rxd().frameconfig().write(|w| {
            w.set_crcmoderx(true);
            w.set_parity(true);
            w.set_sof(true);
        });

        //Setup DMA
        r.packetptr().write_value(self.rx_buf.as_mut_ptr() as u32);
        r.maxlen().write(|w| w.0 = self.rx_buf.len() as _);

        // Reset and enable the end event
        r.events_rxframeend().write_value(0);
        r.events_rxerror().write_value(0);

        // Start enablerxdata only after configs are finished writing
        compiler_fence(Ordering::SeqCst);
        r.tasks_enablerxdata().write_value(1);

        poll_fn(move |cx| {
            trace!("polling rx");
            let r = pac::NFCT;
            WAKER.register(cx.waker());

            if r.events_fieldlost().read() != 0 {
                return Poll::Ready(Err(Error::Deactivated));
            }

            if r.events_rxerror().read() != 0 {
                trace!("RXerror got in recv frame, should be back in idle state");
                r.events_rxerror().write_value(0);
                let errs = r.framestatus().rx().read();
                r.framestatus().rx().write(|w| w.0 = 0xFFFF_FFFF);
                trace!("errors: {:08x}", errs.0);
                return Poll::Ready(Err(Error::RxError));
            }

            if r.events_rxframeend().read() != 0 {
                trace!("RX Frameend got in recv frame, should have data");
                r.events_rxframeend().write_value(0);
                return Poll::Ready(Ok(()));
            }

            r.inten().write(|w| {
                w.set_rxframeend(true);
                w.set_rxerror(true);
                w.set_fieldlost(true);
            });

            Poll::Pending
        })
        .await?;

        let n = r.rxd().amount().read().rxdatabytes() as usize - 2;
        buf[..n].copy_from_slice(&self.rx_buf[..n]);
        Ok(n)
    }
}

/// Wake the system if there if an NFC field close to the antenna
pub fn wake_on_nfc_sense() {
    NFCT.tasks_sense().write_value(0x01);
}
