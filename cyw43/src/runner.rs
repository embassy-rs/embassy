use core::mem;
use core::sync::atomic::AtomicBool;
use core::sync::atomic::Ordering::Relaxed;
use core::task::Poll;

use aligned::{A4, Aligned};
use embassy_futures::select::{Either, Either4, select, select4};
use embassy_net_driver_channel as ch;
use embassy_net_driver_channel::driver::LinkState;
use embassy_time::Duration;
use sdio::sdio::{CCCR_INT_ENABLE, CCCR_IO_ENABLE, CCCR_IO_READY};

use crate::chip::{
    check_device_core_is_up, chip_specific_socsram_init, disable_device_core, reset_core, reset_device_core,
};
use crate::consts::*;
use crate::events::{Event, Events, Status};
use crate::fmt::Bytes;
use crate::ioctl::{IoctlState, IoctlType, PendingIoctl};
pub use crate::spi::SpiBusCyw43;
use crate::structs::*;
use crate::util::{WriteBuffer, try_until};
use crate::{Chip, ChipId, Core, RX_BUF_ALIGN, RX_BUF_SIZE, WithContext, events};

/// `wsec_key` flag: the group key that transmits (brcmfmac's `BRCMF_PRIMARY_KEY`).
#[cfg(feature = "host-auth")]
const WSEC_KEY_PRIMARY: u32 = 1 << 1;

#[cfg(feature = "firmware-logs")]
struct LogState {
    addr: u32,
    last_idx: usize,
    buf: [u8; 256],
    buf_count: usize,
}

#[cfg(feature = "firmware-logs")]
impl Default for LogState {
    fn default() -> Self {
        Self {
            addr: Default::default(),
            last_idx: Default::default(),
            buf: [0; 256],
            buf_count: Default::default(),
        }
    }
}

pub(crate) enum BusType {
    Spi,
    Sdio,
}

pub(crate) trait SealedBus {
    const TYPE: BusType;

    async fn init<'a>(&mut self, bluetooth: bool) -> crate::Result<()>;
    async fn wlan_read(&mut self, buf: &mut Aligned<A4, [u8]>) -> crate::Result<()>;
    async fn wlan_write(&mut self, buf: &mut WriteBuffer) -> crate::Result<()>;
    async fn bp_read(&mut self, addr: u32, data: &mut [u8], buf: &mut Aligned<A4, [u8]>) -> crate::Result<()>;
    async fn bp_write(&mut self, addr: u32, data: &[u8], buf: &mut Aligned<A4, [u8]>) -> crate::Result<()>;
    async fn bp_read8(&mut self, addr: u32) -> u8;
    async fn bp_write8(&mut self, addr: u32, val: u8);
    async fn bp_read16(&mut self, addr: u32) -> u16;
    #[allow(unused)]
    async fn bp_write16(&mut self, addr: u32, val: u16);
    #[allow(unused)]
    async fn bp_read32(&mut self, addr: u32) -> u32;
    async fn bp_write32(&mut self, addr: u32, val: u32);
    async fn read8(&mut self, func: u8, addr: u32) -> u8;
    async fn write8(&mut self, func: u8, addr: u32, val: u8);
    async fn read16(&mut self, func: u8, addr: u32) -> u16;
    async fn write16(&mut self, func: u8, addr: u32, val: u16);
    async fn read32(&mut self, func: u8, addr: u32) -> u32;
    #[allow(unused)]
    async fn write32(&mut self, func: u8, addr: u32, val: u32);
    async fn wait_for_event(&mut self);

    fn bus_type(&self) -> BusType {
        Self::TYPE
    }
}

struct Reception {
    pub len: usize,
    pub offset: usize,
}

#[allow(private_bounds)]
pub trait Bus: SealedBus {}
impl<T: SealedBus> Bus for T {}

/// Driver communicating with the WiFi chip.
pub struct Runner<'a, BUS: Bus, CHIP: Chip> {
    ch: ch::Runner<'a>,
    bus: BUS,
    chip: CHIP,

    ioctl_state: &'a IoctlState,
    ioctl_id: u16,
    sdpcm_seq: u8,
    sdpcm_seq_max: u8,
    /// A valid SDPCM header has been received from the firmware, so the credit
    /// state reflects a real grant instead of the pre-init state. This must not
    /// be inferred from `sdpcm_seq_max == 0`: zero is a valid credit count once
    /// the 8-bit sequence space wraps.
    credit_initialized: bool,

    /// An ioctl sent by the runner itself is in flight: its response goes to
    /// `rx` and clears this flag, instead of going to `ioctl_state`.
    inline_ioctl_pending: bool,
    /// Generation of the last applied multicast filter list.
    mcast_gen: u32,
    /// Whether the firmware is set to receive all multicast ("allmulti").
    allmulti: bool,

    events: &'a Events,

    secure_network: &'a AtomicBool,
    join_ok: bool,
    key_exchange_ok: bool,
    auth_ok: bool,

    #[cfg(feature = "firmware-logs")]
    log: LogState,

    #[cfg(feature = "bluetooth")]
    pub(crate) bt: Option<crate::bluetooth::BtRunner<'a>>,

    /// The host-side WPA2 authenticator, once `Control` starts an access
    /// point with it, and what it asked for that is not done yet.
    #[cfg(feature = "host-auth")]
    auth: Option<crate::host_auth::Authenticator>,
    #[cfg(feature = "host-auth")]
    auth_actions: heapless::Deque<crate::host_auth::Action, 6>,
}

impl<'a, BUS: Bus, CHIP: Chip> Runner<'a, BUS, CHIP> {
    pub(crate) fn new(
        ch: ch::Runner<'a>,
        bus: BUS,
        chip: CHIP,
        ioctl_state: &'a IoctlState,
        events: &'a Events,
        secure_network: &'a AtomicBool,
        #[cfg(feature = "bluetooth")] bt: Option<crate::bluetooth::BtRunner<'a>>,
    ) -> Self {
        Self {
            ch,
            bus,
            chip,
            ioctl_state,
            ioctl_id: 0,
            sdpcm_seq: 0,
            // Start with no transmit credit: the firmware's startup SDPCM
            // exchange grants the first credit, and transmitting before it is
            // received races that exchange (the first control frame can be
            // silently dropped by the chip).
            sdpcm_seq_max: 0,
            credit_initialized: false,
            inline_ioctl_pending: false,
            mcast_gen: 0,
            allmulti: false,
            events,
            secure_network,
            join_ok: false,
            key_exchange_ok: false,
            auth_ok: false,
            #[cfg(feature = "firmware-logs")]
            log: LogState::default(),
            #[cfg(feature = "bluetooth")]
            bt,
            #[cfg(feature = "host-auth")]
            auth: None,
            #[cfg(feature = "host-auth")]
            auth_actions: heapless::Deque::new(),
        }
    }

    async fn verify_download(
        &mut self,
        label: &str,
        addr: u32,
        data: &[u8],
        buf: &mut Aligned<A4, [u8]>,
    ) -> crate::Result<()> {
        async fn bp_read_bytes<BUS: Bus, const N: usize>(
            bus: &mut BUS,
            addr: u32,
            buf: &mut Aligned<A4, [u8]>,
        ) -> crate::Result<Aligned<A4, [u8; N]>> {
            let mut data = Aligned([0; N]);
            bus.bp_read(addr, &mut data[..], buf).await?;
            Ok(data)
        }

        fn sample_checksum(data: &[u8]) -> u32 {
            data.iter()
                .fold(0u32, |acc, &b| acc.wrapping_mul(33).wrapping_add(u32::from(b)))
        }

        const SAMPLE_LEN: usize = 16;
        const CHECKSUM_LEN: usize = 64;

        if data.len() < SAMPLE_LEN {
            debug!("{} verify skipped: image too small ({} bytes)", label, data.len());
            return Ok(());
        }

        let mut offsets = [0usize; 4];
        let mut offset_count = 0usize;
        for candidate in [
            0usize,
            (data.len() / 3) & !3usize,
            ((data.len() * 2) / 3) & !3usize,
            (data.len() - SAMPLE_LEN) & !3usize,
        ] {
            if !offsets[..offset_count].contains(&candidate) {
                offsets[offset_count] = candidate;
                offset_count += 1;
            }
        }

        for &offset in &offsets[..offset_count] {
            let actual = bp_read_bytes::<BUS, SAMPLE_LEN>(&mut self.bus, addr + offset as u32, buf).await?;
            let expected = &data[offset..offset + SAMPLE_LEN];
            let ok = &actual[..] == expected;
            debug!(
                "{} sample @{:08x} checksum exp={:08x} got={:08x} match={}",
                label,
                addr + offset as u32,
                sample_checksum(expected),
                sample_checksum(&actual[..]),
                ok,
            );
            if !ok {
                return err!(
                    "{} expected: {:02x} actual: {:02x}",
                    label,
                    Bytes(expected),
                    Bytes(&actual[..])
                );
            }
        }

        let checksum_span = data.len().min(CHECKSUM_LEN);
        for &offset in &[
            0usize,
            ((data.len() / 2).saturating_sub(checksum_span / 2)) & !3usize,
            (data.len().saturating_sub(checksum_span)) & !3usize,
        ] {
            let mut actual: Aligned<A4, [u8; CHECKSUM_LEN]> = Aligned([0; CHECKSUM_LEN]);
            self.bus
                .bp_read(addr + offset as u32, &mut actual[..checksum_span], buf)
                .await?;
            let expected = &data[offset..offset + checksum_span];
            let actual = &actual[..checksum_span];
            let exp_sum = sample_checksum(expected);
            let got_sum = sample_checksum(actual);
            debug!(
                "{} chunk checksum @{:08x} len={} exp={:08x} got={:08x} match={}",
                label,
                addr + offset as u32,
                checksum_span,
                exp_sum,
                got_sum,
                exp_sum == got_sum,
            );

            if exp_sum != got_sum || actual != expected {
                return err!("{} chunk verify failed @{:08x}", label, addr + offset as u32);
            }
        }

        Ok(())
    }

    async fn write_reset_instruction(&mut self, wifi_fw: &[u8]) -> crate::Result<()> {
        if wifi_fw.len() < 4 {
            return err!("FW image too small to extract reset instruction");
        }

        // CR4-based chips boot firmware from ATCM, but still expect the first
        // reset instruction to be mirrored at backplane address 0. WHD's SDIO
        // path writes this word explicitly after the firmware download.
        let reset_instr = u32::from_le_bytes([wifi_fw[0], wifi_fw[1], wifi_fw[2], wifi_fw[3]]);
        self.bus.bp_write32(0, reset_instr).await;

        let reset_instr_rb = self.bus.bp_read32(0).await;
        debug!(
            "reset instruction @00000000 = {:08x} readback={:08x} match={}",
            reset_instr,
            reset_instr_rb,
            reset_instr_rb == reset_instr,
        );
        if reset_instr_rb != reset_instr {
            return err!("reset instruction write FAILED");
        }

        Ok(())
    }

    /// Enable all SDIO in-band interrupts required for CYW43439.
    /// This configures the SDIOD core, unmasks host-visible interrupt causes,
    /// enables per-function interrupt routing, and enables separated interrupt mode.
    async fn enable_sdio_interrupts(&mut self) {
        // 1. Enable separated interrupt routing (required for mailbox + SDPCM)
        self.bus
            .write8(FUNC_BUS, SDIOD_SEP_INT_CTL, SEP_INTR_CTL_EN | SEP_INTR_CTL_MASK)
            .await;

        // 2. Unmask all host-visible SDIOD interrupt sources
        //    (mailbox, F1 events, backplane events, errors)
        self.bus
            .write8(FUNC_BUS, SDIO_INT_HOST_MASK, SDIO_INT_HOST_MASK_ALL)
            .await;

        // 3. Unmask function-level interrupts (F1 = WLAN)
        self.bus
            .write8(FUNC_BUS, SDIO_FUNCTION_INT_MASK, SDIO_FUNC_INT_MASK_F1)
            .await;

        // 4. Enable SDIO CCCR interrupt signaling (F0 INT_ENABLE)
        //    Bit 0 = master interrupt enable
        self.bus.write8(FUNC_BUS, CCCR_INT_ENABLE, CCCR_INT_ENABLE_MASTER).await;
    }

    async fn read_chip_id_sdio(&mut self) -> u16 {
        // Disable the extra sdio pull-ups
        self.bus.write8(FUNC_BACKPLANE, SDIO_PULL_UP, 0).await;

        self.bus
            .write8(FUNC_BUS, CCCR_IO_ENABLE, SDIO_FUNC_ENABLE_1 as u8)
            .await;

        // Enable f1 and f2
        self.bus
            .write8(
                FUNC_BUS,
                CCCR_INT_ENABLE,
                (INTR_CTL_MASTER_EN | INTR_CTL_FUNC1_EN | INTR_CTL_FUNC2_EN) as u8,
            )
            .await;

        self.enable_sdio_interrupts().await;

        // TODO: remove this after investigation
        // The 43455's firmware takes F2 enabled before it runs as a reset, and traps
        // ("sdpcmd_dpc: Reset", then a null pointer): it's enabled after, see `init`.
        if !matches!(self.chip.id(), ChipId::C43455) {
            self.bus
                .write8(
                    FUNC_BUS,
                    CCCR_IO_ENABLE,
                    (SDIO_FUNC_ENABLE_1 | SDIO_FUNC_ENABLE_2) as u8,
                )
                .await;
        }

        // Enable f2 interrupt only
        self.bus
            .write8(
                FUNC_BUS,
                CCCR_INT_ENABLE,
                (INTR_CTL_MASTER_EN | INTR_CTL_FUNC2_EN) as u8,
            )
            .await;

        let _ = self.bus.read8(FUNC_BUS, CCCR_IO_READY).await;

        let reg = self.bus.read8(FUNC_BUS, SDIOD_CCCR_BRCM_CARDCAP).await;
        if reg & SDIOD_CCCR_BRCM_CARDCAP_SECURE_MODE as u8 != 0 {
            debug!("chip supports bootloader handshake");

            let devctrl = self.bus.read8(FUNC_BACKPLANE, SBSDIO_DEVICE_CTL).await;

            self.bus
                .write8(
                    FUNC_BACKPLANE,
                    SBSDIO_DEVICE_CTL,
                    devctrl | SBSDIO_DEVCTL_ADDR_RST as u8,
                )
                .await;

            let addr_low = self.bus.read8(FUNC_BACKPLANE, SBSDIO_FUNC1_SBADDRLOW).await as u32;
            let addr_mid = self.bus.read8(FUNC_BACKPLANE, SBSDIO_FUNC1_SBADDRMID).await as u32;
            let addr_high = self.bus.read8(FUNC_BACKPLANE, SBSDIO_FUNC1_SBADDRHIGH).await as u32;

            let reg_addr = ((addr_low << 8) | (addr_mid << 16) | (addr_high << 24)) + SDIO_CORE_CHIPID_REG;

            self.bus.write8(FUNC_BACKPLANE, SBSDIO_DEVICE_CTL, devctrl).await;

            self.bus.bp_read16(reg_addr).await
        } else {
            self.bus.bp_read16(CHIPCOMMON_BASE_ADDRESS).await
        }
    }

    async fn init_cyw43439(&mut self) -> crate::Result<()> {
        if matches!(self.bus.bus_type(), BusType::Sdio) {
            self.bus
                .write8(FUNC_BACKPLANE, SDIO_SLEEP_CSR, SBSDIO_SLPCSR_KEEP_WL_KS as u8)
                .await;

            self.bus
                .write8(FUNC_BACKPLANE, SDIO_SLEEP_CSR, SBSDIO_SLPCSR_KEEP_WL_KS as u8)
                .await;

            assert!(self.bus.read8(FUNC_BACKPLANE, SDIO_SLEEP_CSR).await & SBSDIO_SLPCSR_KEEP_WL_KS as u8 != 0);
        }

        // Some random configs related to sleep.
        // These aren't needed if we don't want to sleep the bus.
        // TODO do we need to sleep the bus to read the irq line, due to
        // being on the same pin as MOSI/MISO?

        /*
        let mut val = self.bus.read8(FUNC_BACKPLANE, REG_BACKPLANE_WAKEUP_CTRL).await;
        val |= 0x02; // WAKE_TILL_HT_AVAIL
        self.bus.write8(FUNC_BACKPLANE, REG_BACKPLANE_WAKEUP_CTRL, val).await;
        self.bus.write8(FUNC_BUS, 0xF0, 0x08).await; // SDIOD_CCCR_BRCM_CARDCAP.CMD_NODEC = 1
        self.bus.write8(FUNC_BACKPLANE, REG_BACKPLANE_CHIP_CLOCK_CSR, 0x02).await; // SBSDIO_FORCE_HT

        let mut val = self.bus.read8(FUNC_BACKPLANE, REG_BACKPLANE_SLEEP_CSR).await;
        val |= 0x01; // SBSDIO_SLPCSR_KEEP_SDIO_ON
        self.bus.write8(FUNC_BACKPLANE, REG_BACKPLANE_SLEEP_CSR, val).await;
         */

        // clear pulls
        debug!("clear pad pulls");
        self.bus.write8(FUNC_BACKPLANE, REG_BACKPLANE_PULL_UP, 0).await;
        let _ = self.bus.read8(FUNC_BACKPLANE, REG_BACKPLANE_PULL_UP).await;

        // start HT clock
        self.bus
            .write8(FUNC_BACKPLANE, REG_BACKPLANE_CHIP_CLOCK_CSR, 0x10)
            .await; // SBSDIO_HT_AVAIL_REQ
        debug!("waiting for HT clock...");

        try_until(
            async || self.bus.read8(FUNC_BACKPLANE, REG_BACKPLANE_CHIP_CLOCK_CSR).await & 0x80 != 0,
            Duration::from_millis(500),
        )
        .await
        .ctx("timeout waiting for HT clock")?;

        debug!("clock ok");

        Ok(())
    }

    async fn init_cyw4373(&mut self) -> crate::Result<()> {
        let wakeup_ctrl = self.bus.read8(FUNC_BACKPLANE, REG_BACKPLANE_WAKEUP_CTRL).await;
        self.bus
            .write8(
                FUNC_BACKPLANE,
                REG_BACKPLANE_WAKEUP_CTRL,
                wakeup_ctrl | SBSDIO_WCTRL_WL_WAKE_TILL_ALP_AVAIL,
            )
            .await;

        self.bus
            .write8(
                FUNC_BUS,
                SDIOD_CCCR_BRCM_CARDCAP,
                SDIOD_CCCR_BRCM_CARDCAP_CMD_NODEC as u8,
            )
            .await;

        let sleep_csr = self.bus.read8(FUNC_BACKPLANE, REG_BACKPLANE_SLEEP_CSR).await;
        if sleep_csr & SBSDIO_SLPCSR_KEEP_WL_KS as u8 == 0 {
            self.bus
                .write8(
                    FUNC_BACKPLANE,
                    REG_BACKPLANE_SLEEP_CSR,
                    sleep_csr | SBSDIO_SLPCSR_KEEP_WL_KS as u8,
                )
                .await;
        }

        Ok(())
    }

    /// Reset the bus, download firmware and nvram, and start the device core.
    pub async fn init(
        &mut self,
        wifi_fw: &Aligned<A4, [u8]>,
        nvram: &Aligned<A4, [u8]>,
        bt_fw: Option<&[u8]>,
    ) -> crate::Result<()> {
        let mut buf = Aligned([0u8; 4 + BLOCK_BUFFER_SIZE]);

        match self.chip.id() {
            ChipId::C43439 => debug!("using cyw43439"),
            ChipId::C43430 => debug!("using bcm43430"),
            ChipId::C4373 => debug!("using cyw43437"),
            ChipId::C43455 => debug!("using cyw43455"),
        }

        self.bus.init(bt_fw.is_some()).await?;

        // Init ALP (Active Low Power) clock
        debug!("init alp");
        match self.bus.bus_type() {
            BusType::Spi => {
                self.bus
                    .write8(FUNC_BACKPLANE, REG_BACKPLANE_CHIP_CLOCK_CSR, BACKPLANE_ALP_AVAIL_REQ)
                    .await;

                // Not present in whd driver
                debug!("set f2 watermark");
                self.bus
                    .write8(FUNC_BACKPLANE, REG_BACKPLANE_FUNCTION2_WATERMARK, 0x10)
                    .await;
                let watermark = self.bus.read8(FUNC_BACKPLANE, REG_BACKPLANE_FUNCTION2_WATERMARK).await;
                debug!("watermark = {:02x}", watermark);
                assert!(watermark == 0x10);
            }
            BusType::Sdio => {
                self.bus
                    .write8(
                        FUNC_BACKPLANE,
                        REG_BACKPLANE_CHIP_CLOCK_CSR,
                        BACKPLANE_FORCE_HW_CLKREQ_OFF | BACKPLANE_ALP_AVAIL_REQ | BACKPLANE_FORCE_ALP,
                    )
                    .await;
            }
        }

        debug!("waiting for clock...");
        try_until(
            async || self.bus.read8(FUNC_BACKPLANE, REG_BACKPLANE_CHIP_CLOCK_CSR).await & BACKPLANE_ALP_AVAIL != 0,
            Duration::from_millis(100),
        )
        .await
        .ctx("timeout while waiting for alp clock!")?;

        debug!("clock ok");

        // clear request for ALP
        debug!("clear request for ALP");
        self.bus.write8(FUNC_BACKPLANE, REG_BACKPLANE_CHIP_CLOCK_CSR, 0).await;

        let chip_id = match BUS::TYPE {
            BusType::Spi => self.bus.bp_read16(CHIPCOMMON_BASE_ADDRESS).await,
            BusType::Sdio => self.read_chip_id_sdio().await,
        };

        debug!("chip ID: {}", chip_id);

        if self.chip.id() != chip_id {
            warn!("chip ID does not match!");
        }

        let ram_addr = self.chip.atcm_ram_base_address();
        if ram_addr != 0 && matches!(self.bus.bus_type(), BusType::Sdio) {
            reset_core(&mut self.bus, self.chip, Core::WLAN, true, true).await?;
        } else {
            disable_device_core(&mut self.bus, self.chip, Core::WLAN, false).await?;
            disable_device_core(&mut self.bus, self.chip, Core::SOCSRAM, false).await?; // TODO: is this needed if we reset right after?
            reset_device_core(&mut self.bus, self.chip, Core::SOCSRAM, false).await?;

            chip_specific_socsram_init(&mut self.bus, self.chip).await?;
        }

        debug!("loading fw");
        self.bus
            .bp_write(ram_addr, wifi_fw, &mut buf)
            .await
            .ctx("failed to write fw")?;
        self.verify_download("FW", ram_addr, wifi_fw, &mut buf).await?;
        if ram_addr != 0 {
            // The 43455, as Linux's brcmfmac starts it (`brcmf_sdio_buscore_activate`): the
            // SDIO core's interrupt status cleared first, or its firmware may find a function
            // reset pending, take it as the host's ("sdpcmd_dpc: Reset"), and trap.
            if matches!(self.chip.id(), ChipId::C43455) {
                self.bus
                    .bp_write32(self.chip.sdiod_core_base_address() + SDIO_INT_STATUS, 0xFFFF_FFFF)
                    .await;
            }
            self.write_reset_instruction(wifi_fw).await?;
        }

        debug!("loading nvram");
        let nvram_len = nvram.len().div_ceil(4) * 4;
        let nvram_addr = ram_addr + self.chip.chip_ram_size() - 4 - nvram_len as u32;
        self.bus
            .bp_write(nvram_addr, nvram, &mut buf)
            .await
            .ctx("failed to write nvram")?;
        self.verify_download("NVRAM", nvram_addr, nvram, &mut buf).await?;

        let nvram_len_words = nvram_len as u32 / 4;
        let nvram_len_magic = (!nvram_len_words << 16) | nvram_len_words;
        let magic_addr = ram_addr + self.chip.chip_ram_size() - 4;
        self.bus.bp_write32(magic_addr, nvram_len_magic).await;

        // Verify the magic word was written correctly.  A failed backplane write
        // (e.g. wrong window or alignment bug) would leave stale data and the
        // firmware would not find the NVRAM, causing F2 IORDY to never be set.
        let magic_rb = self.bus.bp_read32(magic_addr).await;
        debug!(
            "bp_write addr = {:08x}, len = {}  magic_addr={:08x} magic={:08x} readback={:08x} match={}",
            nvram_addr,
            nvram.len(),
            magic_addr,
            nvram_len_magic,
            magic_rb,
            magic_rb == nvram_len_magic,
        );
        if magic_rb != nvram_len_magic {
            return err!("NVRAM magic write FAILED — firmware cannot find NVRAM");
        }

        // Also read back the first 4 bytes of the NVRAM area to confirm the
        // NVRAM data write succeeded (first bytes of NVRAM should be 'N','V','R','A').
        let nvram_first_word = self.bus.bp_read32(nvram_addr).await;
        debug!(
            "NVRAM first word readback = {:08x} (expect 0x4152564e for 'NVRA' in LE)",
            nvram_first_word
        );

        debug!("starting up core...");
        if ram_addr != 0 && matches!(self.bus.bus_type(), BusType::Sdio) {
            reset_core(&mut self.bus, self.chip, Core::WLAN, false, false).await?;
        } else {
            reset_device_core(&mut self.bus, self.chip, Core::WLAN, false).await?;
            check_device_core_is_up(&mut self.bus, self.chip, Core::WLAN).await?;
        }

        debug!("waiting for HT clock...");
        try_until(
            async || self.bus.read8(FUNC_BACKPLANE, REG_BACKPLANE_CHIP_CLOCK_CSR).await & 0x80 != 0,
            Duration::from_millis(500),
        )
        .await
        .ctx("Timeout waiting for HT clock")?;

        // "Set up the interrupt mask and enable interrupts"
        debug!("setup interrupt mask");
        self.bus
            .bp_write32(self.chip.sdiod_core_base_address() + SDIO_INT_HOST_MASK, I_HMB_SW_MASK)
            .await;

        match self.bus.bus_type() {
            BusType::Sdio => {
                self.bus
                    .bp_write8(self.chip.sdiod_core_base_address() + SDIO_FUNCTION_INT_MASK, 2 | 1)
                    .await;

                // "Lower F2 Watermark to avoid DMA Hang in F2 when SD Clock is stopped."
                // Sounds scary...
                self.bus
                    .write8(FUNC_BACKPLANE, REG_BACKPLANE_FUNCTION2_WATERMARK, SDIO_F2_WATERMARK)
                    .await;

                // The 43455, as Linux's brcmfmac brings it up (`brcmf_sdio_firmware_callback`):
                // the HT clock forced on, the host's SDPCM protocol version (4) in the mailbox
                // data, and only then F2 enabled; its firmware says "sdpcmd_dpc: Enable".
                if matches!(self.chip.id(), ChipId::C43455) {
                    let clock = self.bus.read8(FUNC_BACKPLANE, REG_BACKPLANE_CHIP_CLOCK_CSR).await;
                    self.bus
                        .write8(
                            FUNC_BACKPLANE,
                            REG_BACKPLANE_CHIP_CLOCK_CSR,
                            clock | BACKPLANE_FORCE_HT as u8,
                        )
                        .await;
                    self.bus
                        .bp_write32(self.chip.sdiod_core_base_address() + SDIO_TO_SB_MAILBOX_DATA, 4 << 16)
                        .await;
                    self.bus
                        .write8(
                            FUNC_BUS,
                            CCCR_IO_ENABLE,
                            (SDIO_FUNC_ENABLE_1 | SDIO_FUNC_ENABLE_2) as u8,
                        )
                        .await;
                }
            }

            BusType::Spi => {
                // Set up the interrupt mask and enable interrupts
                let mut interrupt_mask = IRQ_F2_PACKET_AVAILABLE;
                if bt_fw.is_some() {
                    interrupt_mask |= IRQ_F1_INTR;
                    debug!("bluetooth setup interrupt mask");
                    self.bus
                        .bp_write32(
                            self.chip.sdiod_core_base_address() + SDIO_INT_HOST_MASK,
                            I_HMB_FC_CHANGE,
                        )
                        .await;
                }

                self.bus
                    .write16(FUNC_BUS, REG_BUS_INTERRUPT_ENABLE, interrupt_mask)
                    .await;

                // "Lower F2 Watermark to avoid DMA Hang in F2 when SD Clock is stopped."
                // Sounds scary...
                self.bus
                    .write8(FUNC_BACKPLANE, REG_BACKPLANE_FUNCTION2_WATERMARK, SPI_F2_WATERMARK)
                    .await;
            }
        }

        // wait for F2 to be ready
        debug!("waiting for F2 to be ready...");
        try_until(
            async || match self.bus.bus_type() {
                BusType::Sdio => self.bus.read8(FUNC_BUS, CCCR_IO_READY).await as u32 & SDIO_FUNC_READY_2 != 0,
                BusType::Spi => self.bus.read32(FUNC_BUS, REG_BUS_STATUS).await & STATUS_F2_RX_READY != 0,
            },
            Duration::from_millis(1000),
        )
        .await
        .ctx("timeout while waiting for function 2 to be ready")?;

        match self.chip.id() {
            // Both have a Cortex-R4, and come up alike.
            ChipId::C4373 | ChipId::C43455 => self.init_cyw4373().await?,
            // The 43430 is the 43439's Cortex-M3 sibling, and comes up alike.
            ChipId::C43439 | ChipId::C43430 => self.init_cyw43439().await?,
        }

        #[cfg(feature = "firmware-logs")]
        self.log_init(&mut buf).await;

        #[cfg(feature = "bluetooth")]
        if let Some(bt_fw) = bt_fw {
            self.bt
                .as_mut()
                .unwrap()
                .init_bluetooth(&mut self.bus, bt_fw, &mut buf)
                .await;
        }

        debug!("cyw43 runner init done");

        Ok(())
    }

    #[cfg(feature = "firmware-logs")]
    async fn log_init(&mut self, buf: &mut Aligned<A4, [u8]>) {
        // Initialize shared memory for logging.

        let addr = self.chip.atcm_ram_base_address() + self.chip.chip_ram_size() - 4 - self.chip.socram_srmem_size();
        let shared_addr = self.bus.bp_read32(addr).await;
        debug!("shared_addr {:08x}", shared_addr);

        let mut shared: Aligned<A4, [u8; _]> = Aligned([0; SharedMemData::SIZE]);
        let _ = self.bus.bp_read(shared_addr, &mut shared[..], buf).await;
        let shared = SharedMemData::from_bytes(&shared);

        self.log.addr = shared.console_addr + 8;
    }

    #[cfg(feature = "firmware-logs")]
    async fn log_read(&mut self, buf: &mut Aligned<A4, [u8]>) {
        // Read log struct
        let mut log: Aligned<A4, [u8; _]> = Aligned([0; SharedMemLog::SIZE]);
        let _ = self.bus.bp_read(self.log.addr, &mut log[..], buf).await;
        let log = SharedMemLog::from_bytes(&log);

        let idx = log.idx as usize;

        // If pointer hasn't moved, no need to do anything.
        if idx == self.log.last_idx {
            return;
        }

        // Read entire buf for now. We could read only what we need, but then we
        // run into annoying alignment issues in `bp_read`.
        let mut data: Aligned<A4, [u8; _]> = Aligned([0; 0x400]);
        let _ = self.bus.bp_read(log.buf, &mut data[..], buf).await;

        while self.log.last_idx != idx as usize {
            let b = data[self.log.last_idx];
            if b == b'\r' || b == b'\n' {
                if self.log.buf_count != 0 {
                    let s = unsafe { core::str::from_utf8_unchecked(&self.log.buf[..self.log.buf_count]) };
                    debug!("LOGS: {}", s);
                    self.log.buf_count = 0;
                }
            } else if self.log.buf_count < self.log.buf.len() {
                self.log.buf[self.log.buf_count] = b;
                self.log.buf_count += 1;
            }

            self.log.last_idx += 1;
            if self.log.last_idx == 0x400 {
                self.log.last_idx = 0;
            }
        }
    }

    async fn wake_bus(&mut self) -> crate::Result<()> {
        if matches!(self.bus.bus_type(), BusType::Sdio) {
            self.bus
                .write8(FUNC_BACKPLANE, REG_BACKPLANE_CHIP_CLOCK_CSR, BACKPLANE_HT_AVAIL_REQ)
                .await;

            try_until(
                async || {
                    self.bus.read8(FUNC_BACKPLANE, REG_BACKPLANE_CHIP_CLOCK_CSR).await & BACKPLANE_HT_AVAIL_REQ << 3
                        != 0
                },
                Duration::from_millis(5),
            )
            .await
            .ctx("timeout while requesting HT clock before SDIO access")?;
        }

        Ok(())
    }

    async fn wlan_read(
        &mut self,
        buf: &mut Aligned<A4, [u8]>,
        wake: bool,
        start: usize,
        len: usize,
    ) -> crate::Result<()> {
        if wake {
            self.wake_bus().await?;
        }
        self.bus
            .wlan_read(&mut buf[start..][..len])
            .await
            .ctx("wlan_read failed")
    }

    async fn wlan_write(&mut self, buf: &mut WriteBuffer) -> crate::Result<()> {
        self.wake_bus().await?;
        self.bus.wlan_write(buf).await.ctx("wlan_write failed")
    }

    /// Run the CYW43 event handling loop.
    pub async fn run(mut self) -> ! {
        let mut buf = Aligned([0u8; 4 + 2048]);
        loop {
            #[cfg(feature = "firmware-logs")]
            self.log_read(&mut buf).await;

            #[cfg(feature = "host-auth")]
            self.host_auth_work(&mut buf).await;

            #[cfg(feature = "bluetooth")]
            if core::future::poll_fn(|cx| {
                Poll::Ready(self.bt.as_mut().is_some_and(|bt| bt.poll_rx_ready(cx).is_ready()))
            })
            .await
            {
                // A continuously ready WiFi TX queue must not starve a deferred BT record.
                self.handle_irq(&mut buf).await;
                continue;
            }

            if self.has_credit() {
                let ioctl = self.ioctl_state.wait_pending();
                // The multicast filter list the stack wants, when it changes. Applying
                // it sends ioctls with the shared ioctl id, so wait until no Control
                // ioctl is in flight. There is no waker for that: an in-flight ioctl
                // completes within an iteration of this loop, which re-polls this.
                let state_ch = self.ch.state_runner();
                let ioctl_state = self.ioctl_state;
                let mcast_gen = self.mcast_gen;
                let mcast =
                    core::future::poll_fn(move |cx| match state_ch.poll_multicast_filter_changed(mcast_gen, cx) {
                        Poll::Ready(filter) if ioctl_state.is_idle() => Poll::Ready(filter),
                        _ => Poll::Pending,
                    });
                let wifi_tx = self.ch.tx();
                #[cfg(feature = "bluetooth")]
                let bt_work = core::future::poll_fn(|cx| match &mut self.bt {
                    Some(bt) => {
                        if bt.poll_rx_ready(cx).is_ready() {
                            Poll::Ready(Either::First(()))
                        } else {
                            bt.tx_chan.poll_receive(cx).map(|_| Either::Second(()))
                        }
                    }
                    None => Poll::Pending,
                });
                #[cfg(not(feature = "bluetooth"))]
                let bt_work = core::future::pending::<Either<(), ()>>();

                #[cfg(not(feature = "host-auth"))]
                let ev = self.bus.wait_for_event();
                // Also wake when the authenticator has a message to resend.
                #[cfg(feature = "host-auth")]
                let ev = {
                    let deadline = self.auth.as_ref().and_then(|a| a.next_deadline());
                    let bus = &mut self.bus;
                    async move {
                        match deadline {
                            Some(at) => {
                                select(bus.wait_for_event(), embassy_time::Timer::at(at)).await;
                            }
                            None => bus.wait_for_event().await,
                        }
                    }
                };

                match select4(select(ioctl, mcast), wifi_tx, bt_work, ev).await {
                    Either4::First(Either::First(PendingIoctl { len, kind, cmd, iface })) => {
                        // Copy the request into the frame before awaiting: after a cancel,
                        // Control may start a new ioctl and write the ioctl buffer while
                        // this write is in flight.
                        let total_len = {
                            let request = ioctl_state.request();
                            self.build_ioctl(kind, cmd, iface, &request[..len], &mut buf)
                        };
                        self.write_ioctl(total_len, &mut buf).await;
                        self.check_status(&mut buf).await;
                    }
                    Either4::First(Either::Second(filter)) => {
                        self.apply_multicast_filter(&filter, &mut buf).await;
                        self.mcast_gen = filter.generation;
                    }
                    Either4::Second(packet) => {
                        self.send_data_frame(&packet, &mut buf).await;
                        drop(packet);
                        self.check_status(&mut buf).await;
                    }
                    Either4::Third(Either::Second(())) => {
                        #[cfg(feature = "bluetooth")]
                        self.bt.as_mut().unwrap().hci_write(&mut self.bus, &mut buf).await;
                    }
                    Either4::Third(Either::First(())) | Either4::Fourth(()) => {
                        self.handle_irq(&mut buf).await;
                    }
                }
            } else {
                if self.credit_initialized {
                    // A stall after credit has been granted is a real problem.
                    warn!("TX stalled");
                } else {
                    // Normal startup: wait for the firmware's first credit
                    // grant instead of warning about a state we expect.
                    trace!("waiting for initial SDPCM credit");
                }
                if matches!(self.bus.bus_type(), BusType::Sdio) {
                    // whd_bus_sdio_poke_wlan
                    self.bus
                        .bp_write32(self.chip.sdiod_core_base_address() + SDIO_TO_SB_MAILBOX, SMB_DEV_INT)
                        .await;
                }

                #[cfg(feature = "bluetooth")]
                {
                    // Queue space can resume BT RX without a new IRQ or WiFi TX credit.
                    let bt_rx = core::future::poll_fn(|cx| match &mut self.bt {
                        Some(bt) => bt.poll_rx_ready(cx),
                        None => Poll::Pending,
                    });
                    let _ = select(bt_rx, self.bus.wait_for_event()).await;
                }
                #[cfg(not(feature = "bluetooth"))]
                self.bus.wait_for_event().await;
                self.handle_irq(&mut buf).await;
            }
        }
    }

    /// Wait for IRQ on F2 packet available
    async fn handle_irq(&mut self, buf: &mut Aligned<A4, [u8]>) {
        match BUS::TYPE {
            BusType::Sdio => {
                let irq = self
                    .bus
                    .bp_read32(self.chip.sdiod_core_base_address() + SDIO_INT_STATUS)
                    .await;

                let mut irq = irq;
                if irq & I_HMB_HOST_INT != 0 {
                    let hmb_data = self
                        .bus
                        .bp_read32(self.chip.sdiod_core_base_address() + SDIO_TO_HOST_MAILBOX_DATA)
                        .await;
                    if hmb_data != 0 {
                        self.bus
                            .bp_write32(self.chip.sdiod_core_base_address() + SDIO_TO_SB_MAILBOX, SMB_INT_ACK)
                            .await;
                        trace!("hmb ack");
                    }

                    if hmb_data & I_HMB_DATA_FWHALT != 0 {
                        debug!("hmb data fault");
                    }

                    self.bus
                        .bp_write32(self.chip.sdiod_core_base_address() + SDIO_INT_STATUS, I_HMB_HOST_INT)
                        .await;
                    irq &= !I_HMB_HOST_INT;
                }

                // Clear the observed interrupt bits before consuming the frames,
                // as brcmfmac does. Clearing them after would also clear the
                // indication of a frame that arrives while the others are read:
                // it would sit in the chip unread, and an ioctl waiting for it
                // would never complete.
                // Writing the full `irq` (with I_HMB_HOST_INT already masked out by
                // its handler above) is safe: INT_STATUS is write-1-to-clear, so we
                // only clear the bits we actually read at the top of this function.
                // (Clearing only `irq & HOSTINTMASK` (0xF0) left CYW4373-specific
                // bits, e.g. bit 17 = 0x20000, permanently set: an infinite poll
                // loop with no forward progress.)
                if irq != 0 {
                    trace!("clear irq {:08x}", irq);
                    self.bus
                        .bp_write32(self.chip.sdiod_core_base_address() + SDIO_INT_STATUS, irq)
                        .await;
                }

                if irq & FRAME_AVAILABLE_MASK != 0 {
                    self.check_status(buf).await;
                }
            }
            BusType::Spi => {
                // Receive stuff
                let irq = self.bus.read16(FUNC_BUS, REG_BUS_INTERRUPT).await;
                if irq != 0 {
                    trace!("irq{}", FormatInterrupt(irq));
                }

                if irq & IRQ_F2_PACKET_AVAILABLE != 0 {
                    self.check_status(buf).await;
                }

                if irq & IRQ_DATA_UNAVAILABLE != 0 {
                    // this seems to be ignorable with no ill effects.
                    trace!("IRQ DATA_UNAVAILABLE, clearing...");
                    self.bus.write16(FUNC_BUS, REG_BUS_INTERRUPT, 1).await;
                }

                #[cfg(feature = "bluetooth")]
                if let Some(bt) = &mut self.bt {
                    bt.handle_irq(&mut self.bus, buf).await;
                }
            }
        }
    }

    /// Handle F2 events while status register is set
    async fn check_status(&mut self, buf: &mut Aligned<A4, [u8]>) {
        loop {
            let mut hwtag_buf: Aligned<A4, [u8; 4]> = Aligned([0; 4]);

            // Probe the pending frame's length, without consuming it.
            let len = match self.bus.bus_type() {
                BusType::Spi => {
                    let status = self.bus.read32(FUNC_BUS, SPI_STATUS_REGISTER).await;
                    trace!("check status{}", FormatStatus(status));

                    if status & STATUS_F2_PKT_AVAILABLE == 0 {
                        break;
                    }

                    ((status & STATUS_F2_PKT_LEN_MASK) >> STATUS_F2_PKT_LEN_SHIFT) as usize
                }
                BusType::Sdio => {
                    if self.wlan_read(&mut hwtag_buf, true, 0, INITIAL_READ).await.is_err() {
                        debug!("failed to read sdio hwtag");
                        break;
                    }
                    let hwtag = [
                        u16::from_le_bytes(hwtag_buf[..2].try_into().unwrap()),
                        u16::from_le_bytes(hwtag_buf[2..4].try_into().unwrap()),
                    ];
                    let (len, len_inv) = (hwtag[0], hwtag[1]);

                    if (len | len_inv) == 0 || (len ^ len_inv) != 0xFFFF {
                        trace!("hwtag mismatch (hwtag[0] = {}, hwtag[1] = {})", len, len_inv);
                        break;
                    }

                    trace!("pkt ready...");
                    len as usize
                }
            };

            let mut packet = self.ch.try_rx_buf();

            let buf = match &mut packet {
                // SPI reads whole words: up to 3 bytes past `len`.
                Some(packet) if packet.capacity() >= len.next_multiple_of(4) => unsafe {
                    assert!(
                        (packet.as_ptr() as usize).is_multiple_of(RX_BUF_ALIGN),
                        "cyw43: pool buffers must be aligned to cyw43::RX_BUF_ALIGN ({})",
                        RX_BUF_ALIGN
                    );
                    assert!(
                        packet.capacity() >= RX_BUF_SIZE,
                        "cyw43: pool buffers must hold cyw43::RX_BUF_SIZE ({}) bytes, got {}",
                        RX_BUF_SIZE,
                        packet.capacity()
                    );

                    // SAFETY: align is checked above
                    mem::transmute(packet.storage_mut())
                },
                _ => {
                    warn!("packet pool empty or buf over size; dropping rxd packet if present.");

                    &mut *buf
                }
            };

            match self.bus.bus_type() {
                BusType::Spi => {
                    if self.wlan_read(buf, true, 0, len).await.is_err() {
                        debug!("failed to read payload, len={}", len);
                        break;
                    }
                }
                BusType::Sdio => {
                    // The hwtag was read into `hwtag_buf` above, put it back in
                    // front of the payload.
                    buf[..INITIAL_READ].copy_from_slice(&hwtag_buf[..]);

                    if len > INITIAL_READ
                        && self
                            .wlan_read(buf, false, INITIAL_READ, len - INITIAL_READ)
                            .await
                            .is_err()
                    {
                        debug!("failed to read payload, len={}", len);
                        break;
                    }
                }
            }

            trace!("rx {:02x}", Bytes(&buf[..len.min(48)]));

            // Process every drained frame, even when there's no `DriverBuf` to
            // receive it into: credits, ioctl responses, and events must not be
            // dropped just because the rx pool is empty.
            let reception = self.rx(&mut buf[..len]);

            if let Some(mut packet) = packet
                && packet.capacity() >= len.next_multiple_of(4)
                && let Some(Reception { len, offset }) = reception
            {
                packet.reserve(offset);
                packet.set_len(len);

                if self.ch.try_rx(packet).is_err() {
                    warn!("failed to push rxd packet to the channel.");
                }
            }
        }
    }

    /// receive and event or ethernet frame; if a frame, return the offset and len of the frame
    fn rx(&mut self, buf: &mut [u8]) -> Option<Reception> {
        let Some((sdpcm_header, payload)) = SdpcmHeader::parse(buf) else {
            debug!("failed to parse sdpcm header");

            return None;
        };

        self.update_credit(sdpcm_header);

        if payload.is_empty() {
            return None;
        }

        let channel = sdpcm_header.channel_and_flags & 0x0f;

        match channel {
            CHANNEL_TYPE_CONTROL => {
                let Some((cdc_header, response)) = CdcHeader::parse(payload) else {
                    return None;
                };
                trace!("    {:?}", cdc_header);

                if cdc_header.id == self.ioctl_id {
                    if cdc_header.status != 0 {
                        // TODO: propagate error instead
                        warn!("IOCTL error {}", cdc_header.status as i32);
                    }

                    if self.inline_ioctl_pending {
                        self.inline_ioctl_pending = false;
                    } else {
                        self.ioctl_state.ioctl_done(response);
                    }
                }

                None
            }
            CHANNEL_TYPE_EVENT => {
                let Some((_, bdc_packet)) = BdcHeader::parse(payload) else {
                    warn!("BDC event, incomplete header");
                    return None;
                };

                let Some((event_packet, evt_data)) = EventPacket::parse(bdc_packet) else {
                    warn!("BDC event, incomplete data");
                    return None;
                };

                const ETH_P_LINK_CTL: u16 = 0x886c; // HPNA, wlan link local tunnel, according to linux if_ether.h
                if event_packet.eth.ether_type != ETH_P_LINK_CTL {
                    warn!(
                        "unexpected ethernet type 0x{:04x}, expected Broadcom ether type 0x{:04x}",
                        event_packet.eth.ether_type, ETH_P_LINK_CTL
                    );
                    return None;
                }
                const BROADCOM_OUI: &[u8] = &[0x00, 0x10, 0x18];
                if event_packet.hdr.oui != BROADCOM_OUI {
                    warn!(
                        "unexpected ethernet OUI {:02x}, expected Broadcom OUI {:02x}",
                        Bytes(&event_packet.hdr.oui),
                        Bytes(BROADCOM_OUI)
                    );
                    return None;
                }
                const BCMILCP_SUBTYPE_VENDOR_LONG: u16 = 32769;
                if event_packet.hdr.subtype != BCMILCP_SUBTYPE_VENDOR_LONG {
                    warn!("unexpected subtype {}", event_packet.hdr.subtype);
                    return None;
                }

                const BCMILCP_BCM_SUBTYPE_EVENT: u16 = 1;
                if event_packet.hdr.user_subtype != BCMILCP_BCM_SUBTYPE_EVENT {
                    warn!("unexpected user_subtype {}", event_packet.hdr.subtype);
                    return None;
                }

                let event_type = Event::from(event_packet.msg.event_type as u8);
                let status = EStatus::from(event_packet.msg.status as u8);

                // A station joining or leaving our access point.
                #[cfg(feature = "host-auth")]
                if let Some(auth) = &mut self.auth {
                    let station = event_packet.msg.addr;
                    match (event_type, status) {
                        (Event::ASSOC_IND | Event::REASSOC_IND, EStatus::SUCCESS) => {
                            for action in auth.associated(station, embassy_time::Instant::now()) {
                                let _ = self.auth_actions.push_back(action);
                            }
                        }
                        (Event::DISASSOC_IND | Event::DEAUTH_IND, _) => auth.disassociated(&station),
                        _ => {}
                    }
                }
                debug!(
                    "=== EVENT {:?}: {:?} {:02x}",
                    event_type,
                    event_packet.msg,
                    Bytes(evt_data)
                );

                let update_link_status = match (
                    event_type,
                    status,
                    event_packet.msg.flags,
                    event_packet.msg.reason,
                    event_packet.msg.auth_type,
                ) {
                    // Events indicating that the link is down
                    // Event LINK with flag 0 indicates link down. reason = 1: loss of signal (e.g. out of range), reason = 2: controlled network shutdown
                    // Event AUTH with status FAIL, reason 16, and auth_type 3 is specific for WPA3 networks
                    // Event DEAUTH_IND is an AP-initiated deauth (e.g. AP reset); any status/reason means the link is down
                    // Event DISASSOC_IND is an AP-initiated disassoc (e.g. idle-station inactivity timeout); any status/reason means the link is down
                    (Event::LINK, EStatus::SUCCESS, 0, ..)
                    | (Event::DEAUTH, EStatus::SUCCESS, ..)
                    | (Event::DEAUTH_IND, ..)
                    | (Event::DISASSOC_IND, ..)
                    | (Event::AUTH, EStatus::FAIL, _, 16, 3) => {
                        self.auth_ok = false;
                        self.join_ok = false;
                        self.key_exchange_ok = false;
                        true
                    }
                    // Update auth flag. Ignore unsolicited events.
                    // When changing passwords on a WPA3 AP which we are already connected to, or we roam to, PSK_SUP events indicating
                    // success are still sent. Only the AUTH events indicate failure and this flag helps cover that scenario
                    (Event::AUTH, status, ..) if status != EStatus::UNSOLICITED => {
                        self.auth_ok = status == EStatus::SUCCESS;
                        debug!("auth_ok flag: {}", self.auth_ok as u8);
                        false
                    }
                    // Successfully joined the network. Open or WPA3 networks are now fully connected - WPA1/2 networks additionally require a successful key exchange.
                    (Event::JOIN, EStatus::SUCCESS, ..) => {
                        self.join_ok = true;
                        true
                    }

                    // Key exchange events (PSK_SUP) for secure networks
                    // The status codes for PSK_SUP events seem to have different meanings from other event types

                    // Successful key exchange, indicated by a PSK_SUP event with status 6 "UNSOLICITED"
                    // Disregard if auth_ok is false, which can happen in WPA3 networks
                    (Event::PSK_SUP, EStatus::UNSOLICITED, 0, 0, _) => {
                        if self.auth_ok {
                            self.key_exchange_ok = true;
                            true
                        } else {
                            false
                        }
                    }
                    // Ignore PSK_SUP events with reason 14 as they are often sent when the device roams from one AP to another
                    (Event::PSK_SUP, _, _, 14, _) => false,
                    // Other PSK_SUP events indicate key exchange errors
                    (Event::PSK_SUP, ..) => {
                        self.key_exchange_ok = false;
                        true
                    }
                    _ => false,
                };

                if update_link_status {
                    let secure_network = self.secure_network.load(Relaxed);
                    let link_state = if self.join_ok && (!secure_network || self.key_exchange_ok) {
                        LinkState::Up
                    } else {
                        LinkState::Down
                    };

                    self.ch.set_link_state(link_state);

                    debug!(
                        "link_ok: {}, secure_network: {}, auth_ok: {}, password_ok: {}, link_state {}",
                        self.join_ok as u8,
                        secure_network as u8,
                        self.auth_ok as u8,
                        self.key_exchange_ok as u8,
                        link_state as u8
                    );
                }

                if self.events.mask.is_enabled(event_type) {
                    let status = event_packet.msg.status;
                    let reason = event_packet.msg.reason;
                    let event_payload = match event_type {
                        Event::ESCAN_RESULT if status == EStatus::PARTIAL => {
                            let Some((_, bss_info)) = ScanResults::parse(evt_data) else {
                                return None;
                            };
                            let Some(bss_info) = BssInfo::parse(bss_info) else {
                                return None;
                            };
                            events::Payload::BssInfo(bss_info.clone())
                        }
                        Event::ESCAN_RESULT => events::Payload::None,
                        _ => events::Payload::None,
                    };

                    // this intentionally uses the non-blocking publish immediate
                    // publish() is a deadlock risk in the current design as awaiting here prevents ioctls
                    // The `Runner` always yields when accessing the device, so consumers always have a chance to receive the event
                    // (if they are actively awaiting the queue)
                    self.events
                        .queue
                        .immediate_publisher()
                        .publish_immediate(events::Message::new(
                            Status {
                                event_type,
                                status,
                                reason,
                            },
                            event_payload,
                        ));
                }

                None
            }
            CHANNEL_TYPE_DATA => {
                let Some((_, packet)) = BdcHeader::parse(payload) else {
                    return None;
                };
                trace!("rx pkt {:02x}", Bytes(&packet[..packet.len().min(48)]));

                // EAPOL for our access point's authenticator, not the stack.
                #[cfg(feature = "host-auth")]
                if let Some(auth) = &mut self.auth
                    && let Some((station, eapol)) = crate::host_auth::as_eapol(packet)
                {
                    for action in auth.eapol(station, eapol, embassy_time::Instant::now()) {
                        let _ = self.auth_actions.push_back(action);
                    }
                    return None;
                }

                Some(Reception {
                    len: packet.len(),
                    offset: packet.as_ptr() as usize - buf.as_ptr() as usize,
                })
            }
            _ => None,
        }
    }

    fn update_credit(&mut self, sdpcm_header: &SdpcmHeader) {
        // Only reached with a header that parsed successfully, so the firmware
        // is talking: the startup credit wait is over.
        self.credit_initialized = true;

        if sdpcm_header.channel_and_flags & 0xf < 3 {
            let mut sdpcm_seq_max = sdpcm_header.bus_data_credit;
            if sdpcm_seq_max.wrapping_sub(self.sdpcm_seq) > 0x40 {
                sdpcm_seq_max = self.sdpcm_seq + 2;
            }
            self.sdpcm_seq_max = sdpcm_seq_max;
        }
    }

    fn has_credit(&self) -> bool {
        self.sdpcm_seq != self.sdpcm_seq_max && self.sdpcm_seq_max.wrapping_sub(self.sdpcm_seq) & 0x80 == 0
    }

    /// Write the multicast filter list to the firmware.
    async fn apply_multicast_filter(&mut self, filter: &ch::MulticastFilter, buf: &mut Aligned<A4, [u8; 4 + 2048]>) {
        let addrs = filter.addrs();
        debug!(
            "applying multicast filter: {} addresses, overflow={}",
            addrs.len(),
            filter.overflow
        );

        // "mcast_list" iovar: count, then the addresses. The whole list is
        // replaced in one write.
        const NAME: &[u8] = b"mcast_list\x00";
        let mut req = [0u8; NAME.len() + 4 + 6 * ch::MULTICAST_FILTER_SIZE];
        req[..NAME.len()].copy_from_slice(NAME);
        req[NAME.len()..][..4].copy_from_slice(&(addrs.len() as u32).to_le_bytes());
        for (i, addr) in addrs.iter().enumerate() {
            req[NAME.len() + 4 + i * 6..][..6].copy_from_slice(addr);
        }
        self.inline_ioctl(IoctlType::Set, Ioctl::SetVar, 0, &req, buf).await;

        // With more addresses than the list holds, turn off multicast filtering
        // altogether so the addresses that didn't fit get through too.
        if filter.overflow != self.allmulti {
            const NAME: &[u8] = b"allmulti\x00";
            let mut req = [0u8; NAME.len() + 4];
            req[..NAME.len()].copy_from_slice(NAME);
            req[NAME.len()..].copy_from_slice(&(filter.overflow as u32).to_le_bytes());
            self.inline_ioctl(IoctlType::Set, Ioctl::SetVar, 0, &req, buf).await;
            self.allmulti = filter.overflow;
        }
    }

    /// Writes an Ethernet frame to the chip as a data packet.
    async fn send_data_frame(&mut self, packet: &[u8], buf: &mut Aligned<A4, [u8; 4 + 2048]>) {
        trace!("tx pkt {:02x}", Bytes(&packet[..packet.len().min(48)]));

        let write_buffer = WriteBuffer::new(buf);
        let buf8 = write_buffer.buf();

        // There MUST be 2 bytes of padding between the SDPCM and BDC headers.
        // And ONLY for data packets!
        // No idea why, but the firmware will append two zero bytes to the tx'd packets
        // otherwise. If the packet is exactly 1514 bytes (the max MTU), this makes it
        // be oversized and get dropped.
        // WHD adds it here https://github.com/Infineon/wifi-host-driver/blob/c04fcbb6b0d049304f376cf483fd7b1b570c8cd5/WiFi_Host_Driver/src/include/whd_sdpcm.h#L90
        // and adds it to the header size her https://github.com/Infineon/wifi-host-driver/blob/c04fcbb6b0d049304f376cf483fd7b1b570c8cd5/WiFi_Host_Driver/src/whd_sdpcm.c#L597
        // ¯\_(ツ)_/¯
        const PADDING_SIZE: usize = 2;
        let total_len = SdpcmHeader::SIZE + PADDING_SIZE + BdcHeader::SIZE + packet.len();

        let seq = self.sdpcm_seq;
        self.sdpcm_seq = self.sdpcm_seq.wrapping_add(1);

        let sdpcm_header = SdpcmHeader {
            len: total_len as u16, // TODO does this len need to be rounded up to u32?
            len_inv: !total_len as u16,
            sequence: seq,
            channel_and_flags: CHANNEL_TYPE_DATA,
            next_length: 0,
            header_length: (SdpcmHeader::SIZE + PADDING_SIZE) as _,
            wireless_flow_control: 0,
            bus_data_credit: 0,
            reserved: [0, 0],
        };

        let bdc_header = BdcHeader {
            flags: BDC_VERSION << BDC_VERSION_SHIFT,
            priority: 0,
            flags2: 0,
            data_offset: 0,
        };
        trace!("tx {:?}", sdpcm_header);
        trace!("    {:?}", bdc_header);

        buf8[0..SdpcmHeader::SIZE].copy_from_slice(sdpcm_header.to_bytes());
        buf8[SdpcmHeader::SIZE + PADDING_SIZE..][..BdcHeader::SIZE].copy_from_slice(bdc_header.to_bytes());
        buf8[SdpcmHeader::SIZE + PADDING_SIZE + BdcHeader::SIZE..][..packet.len()].copy_from_slice(packet);

        let total_len = (total_len + 3) & !3; // round up to 4byte

        trace!("    {:02x}", Bytes(&buf8[..total_len.min(48)]));

        let _ = self.wlan_write(&mut write_buffer[..total_len]).await;
    }

    /// Takes a network to authenticate for from `Control`, resends what
    /// timed out, and carries out what the authenticator asked for: frames
    /// when there is bus credit, keys when no `Control` ioctl is in flight.
    #[cfg(feature = "host-auth")]
    async fn host_auth_work(&mut self, buf: &mut Aligned<A4, [u8; 4 + 2048]>) {
        use crate::host_auth::{Action, Authenticator};

        if let Some(net) = self.ioctl_state.take_host_auth() {
            self.auth = Some(Authenticator::new(net));
            self.auth_actions.clear();
        }
        if let Some(auth) = &mut self.auth {
            let now = embassy_time::Instant::now();
            if auth.next_deadline().is_some_and(|d| d <= now) {
                for action in auth.timeout(now) {
                    let _ = self.auth_actions.push_back(action);
                }
            }
        }
        while let Some(action) = self.auth_actions.front() {
            match action {
                Action::Send(_) if !self.has_credit() => break,
                Action::InstallPairwise { .. } | Action::InstallGroup { .. } if !self.ioctl_state.is_idle() => break,
                _ => {}
            }
            match self.auth_actions.pop_front().expect("front was Some") {
                Action::Send(frame) => {
                    self.send_data_frame(&frame, buf).await;
                    self.check_status(buf).await;
                }
                Action::InstallPairwise { station, tk } => self.install_key(0, station, 0, &tk, buf).await,
                Action::InstallGroup { index, gtk } => {
                    self.install_key(index.into(), [0; 6], WSEC_KEY_PRIMARY, &gtk, buf)
                        .await;
                    self.inline_ioctl(
                        IoctlType::Set,
                        Ioctl::SetKeyPrimary,
                        0,
                        &u32::from(index).to_le_bytes(),
                        buf,
                    )
                    .await;
                }
            }
        }
    }

    /// Installs a CCMP key with the `wsec_key` iovar, laid out as Linux's
    /// brcmfmac sends it (`struct brcmf_wsec_key_le`): pairwise for station
    /// `ea`, or group (`ea` zero) at `index`.
    #[cfg(feature = "host-auth")]
    async fn install_key(
        &mut self,
        index: u32,
        ea: [u8; 6],
        flags: u32,
        key: &[u8; 16],
        buf: &mut Aligned<A4, [u8; 4 + 2048]>,
    ) {
        const NAME: &[u8] = b"wsec_key\0";
        const KEY_SIZE: usize = 164;
        const CRYPTO_ALGO_AES_CCM: u32 = 4;
        let mut req = [0u8; NAME.len() + KEY_SIZE];
        req[..NAME.len()].copy_from_slice(NAME);
        let k = &mut req[NAME.len()..];
        k[0..4].copy_from_slice(&index.to_le_bytes());
        k[4..8].copy_from_slice(&(key.len() as u32).to_le_bytes());
        k[8..8 + 16].copy_from_slice(key);
        // data[32] ends at 40, then pad_1[18] (u32s) up to 112.
        k[112..116].copy_from_slice(&CRYPTO_ALGO_AES_CCM.to_le_bytes());
        k[116..120].copy_from_slice(&flags.to_le_bytes());
        // pad_2[3], iv_initialized, pad_3, rxiv, pad_5[2] up to 156.
        k[156..162].copy_from_slice(&ea);
        debug!("host auth: installing key index {} for {:02x}", index, Bytes(&ea));
        self.inline_ioctl(IoctlType::Set, Ioctl::SetVar, 0, &req, buf).await;
    }

    /// Send an ioctl from the runner itself and wait for its response.
    ///
    /// The caller must check no Control ioctl is in flight ([`IoctlState::is_idle`]).
    /// A Control ioctl submitted while this runs stays queued and is picked up by
    /// the main loop afterwards.
    async fn inline_ioctl(
        &mut self,
        kind: IoctlType,
        cmd: Ioctl,
        iface: u32,
        data: &[u8],
        buf: &mut Aligned<A4, [u8; 4 + 2048]>,
    ) {
        while !self.has_credit() {
            self.bus.wait_for_event().await;
            self.handle_irq(buf).await;
        }
        self.inline_ioctl_pending = true;
        self.send_ioctl(kind, cmd, iface, data, buf).await;
        self.check_status(buf).await;
        while self.inline_ioctl_pending {
            self.bus.wait_for_event().await;
            self.handle_irq(buf).await;
        }
    }

    async fn send_ioctl(
        &mut self,
        kind: IoctlType,
        cmd: Ioctl,
        iface: u32,
        data: &[u8],
        buf: &mut Aligned<A4, [u8; 4 + 2048]>,
    ) {
        let total_len = self.build_ioctl(kind, cmd, iface, data, buf);
        self.write_ioctl(total_len, buf).await;
    }

    /// Writes the ioctl frame into `buf` and returns its length on the wire.
    fn build_ioctl(
        &mut self,
        kind: IoctlType,
        cmd: Ioctl,
        iface: u32,
        data: &[u8],
        buf: &mut Aligned<A4, [u8; 4 + 2048]>,
    ) -> usize {
        let write_buffer = WriteBuffer::new(buf);
        let buf8 = write_buffer.buf();

        let total_len = SdpcmHeader::SIZE + CdcHeader::SIZE + data.len();

        let sdpcm_seq = self.sdpcm_seq;
        self.sdpcm_seq = self.sdpcm_seq.wrapping_add(1);
        self.ioctl_id = self.ioctl_id.wrapping_add(1);

        let sdpcm_header = SdpcmHeader {
            len: total_len as u16, // TODO does this len need to be rounded up to u32?
            len_inv: !total_len as u16,
            sequence: sdpcm_seq,
            channel_and_flags: CHANNEL_TYPE_CONTROL,
            next_length: 0,
            header_length: SdpcmHeader::SIZE as _,
            wireless_flow_control: 0,
            bus_data_credit: 0,
            reserved: [0, 0],
        };

        let cdc_header = CdcHeader {
            cmd: cmd as u32,
            len: data.len() as _,
            flags: kind as u16 | (iface as u16) << 12,
            id: self.ioctl_id,
            status: 0,
        };
        trace!("tx {:?}", sdpcm_header);
        trace!("    {:?}", cdc_header);

        buf8[0..SdpcmHeader::SIZE].copy_from_slice(sdpcm_header.to_bytes());
        buf8[SdpcmHeader::SIZE..][..CdcHeader::SIZE].copy_from_slice(cdc_header.to_bytes());
        buf8[SdpcmHeader::SIZE + CdcHeader::SIZE..][..data.len()].copy_from_slice(data);

        let total_len = (total_len + 3) & !3; // round up to 4byte,
        trace!("    {:02x}", Bytes(&buf8[..total_len.min(48)]));
        total_len
    }

    async fn write_ioctl(&mut self, total_len: usize, buf: &mut Aligned<A4, [u8; 4 + 2048]>) {
        let write_buffer = WriteBuffer::new(buf);
        let _ = self.wlan_write(&mut write_buffer[..total_len]).await;
    }
}
