use core::cmp::{max, min};
use core::iter::zip;
use core::mem::DropGuard;
use core::sync::atomic::AtomicBool;
use core::sync::atomic::Ordering::Relaxed;

use embassy_net_driver_channel as ch;
use embassy_net_driver_channel::driver::HardwareAddress;
use embassy_time::{Duration, Timer};

use crate::consts::*;
use crate::events::{Event, EventSubscriber, Events};
use crate::fmt::Bytes;
use crate::ioctl::{IoctlState, IoctlType};
use crate::structs::*;
use crate::{PowerManagementMode, countries, events};

/// Join errors.
#[derive(Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum JoinError {
    /// The passphrase is invalid for the selected authentication mode.
    InvalidPassphrase,
    /// Network not found.
    NetworkNotFound,
    /// Failure to join network. Contains the status code from the SET_SSID event.
    JoinFailure(u8),
    /// Authentication failure for a secure network.
    AuthenticationFailure,
}

/// Control driver.
pub struct Control<'a> {
    state_ch: ch::StateRunner<'a>,
    events: &'a Events,
    ioctl_state: &'a IoctlState,
    secure_network: &'a AtomicBool,
    started_join: bool,
}

/// WiFi scan type.
#[derive(Copy, Clone, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ScanType {
    /// Active scan: the station actively transmits probes that make APs respond.
    /// Faster, but uses more power.
    Active,
    /// Passive scan: the station doesn't transmit any probes, just listens for beacons.
    /// Slower, but uses less power.
    Passive,
}

/// Options for [`Control::init`].
#[derive(Clone, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub struct Config {
    /// The country whose rules the radio follows, from the CLM: the channels and transmit
    /// power allowed there. Default [`countries::WORLD_WIDE_XX`], under which some channels
    /// are closed, such as 5 GHz's DFS channels.
    pub country: countries::Country,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            country: countries::WORLD_WIDE_XX,
        }
    }
}

/// Scan options.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub struct ScanOptions {
    /// SSID to scan for.
    pub ssid: Option<heapless::String<32>>,
    /// If set to `None`, all APs will be returned. If set to `Some`, only APs
    /// with the specified BSSID will be returned.
    pub bssid: Option<[u8; 6]>,
    /// Number of probes to send on each channel.
    pub nprobes: Option<u16>,
    /// Time to spend waiting on the home channel.
    pub home_time: Option<Duration>,
    /// Scan type: active or passive.
    pub scan_type: ScanType,
    /// Period of time to wait on each channel when passive scanning.
    pub dwell_time: Option<Duration>,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            ssid: None,
            bssid: None,
            nprobes: None,
            home_time: None,
            scan_type: ScanType::Passive,
            dwell_time: None,
        }
    }
}

/// Authentication type, used in [`JoinOptions::auth`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum JoinAuth {
    /// Open network
    Open,
    /// WPA only
    Wpa,
    /// WPA2 only
    Wpa2,
    /// WPA3 only
    Wpa3,
    /// WPA2 + WPA3
    Wpa2Wpa3,
}

/// Authentication type for an access point.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ApAuth {
    /// Open network.
    Open,
    /// WPA2 only.
    Wpa2,
    /// WPA3 only. Requires compatible CYW43 firmware and client support.
    Wpa3,
    /// WPA2 + WPA3 transition mode. WPA3 requires compatible CYW43 firmware and client support.
    Wpa2Wpa3,
}

/// Options for [`Control::join`].
#[derive(Clone, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub struct JoinOptions<'a> {
    /// Authentication type. Default `Wpa2Wpa3`.
    pub auth: JoinAuth,
    /// Enable TKIP encryption. Default false.
    pub cipher_tkip: bool,
    /// Enable AES encryption. Default true.
    pub cipher_aes: bool,
    /// Passphrase. Must contain between 8 and 64 bytes for an encrypted network.
    /// Default empty.
    pub passphrase: &'a [u8],
    /// If false, `passphrase` is the human-readable passphrase string.
    /// If true, `passphrase` is the result of applying the PBKDF2 hash to the
    /// passphrase string. This makes it possible to avoid storing unhashed passwords.
    ///
    /// Pre-hashed passphrases must contain exactly 32 bytes and are not compatible with WPA3.
    /// Default false.
    pub passphrase_is_prehashed: bool,
}

impl<'a> JoinOptions<'a> {
    /// Create a new `JoinOptions` for joining open networks.
    pub fn new_open() -> Self {
        Self {
            auth: JoinAuth::Open,
            cipher_tkip: false,
            cipher_aes: false,
            passphrase: &[],
            passphrase_is_prehashed: false,
        }
    }

    /// Create a new `JoinOptions` for joining encrypted networks.
    ///
    /// Defaults to supporting WPA2+WPA3 with AES only, you may edit
    /// the returned options to change this.
    pub fn new(passphrase: &'a [u8]) -> Self {
        let mut this = Self::default();
        this.passphrase = passphrase;
        this
    }
}

impl<'a> Default for JoinOptions<'a> {
    fn default() -> Self {
        Self {
            auth: JoinAuth::Wpa2Wpa3,
            cipher_tkip: false,
            cipher_aes: true,
            passphrase: &[],
            passphrase_is_prehashed: false,
        }
    }
}

fn validate_join_options(options: &JoinOptions<'_>) -> Result<(), JoinError> {
    if options.auth == JoinAuth::Open {
        return Ok(());
    }

    let valid = if options.passphrase_is_prehashed {
        matches!(options.auth, JoinAuth::Wpa | JoinAuth::Wpa2) && options.passphrase.len() == 32
    } else {
        (MIN_PSK_LEN..=MAX_PSK_LEN).contains(&options.passphrase.len())
    };

    if valid {
        Ok(())
    } else {
        Err(JoinError::InvalidPassphrase)
    }
}

impl<'a> Control<'a> {
    pub(crate) fn new(
        state_ch: ch::StateRunner<'a>,
        event_sub: &'a Events,
        ioctl_state: &'a IoctlState,
        secure_network: &'a AtomicBool,
    ) -> Self {
        Self {
            state_ch,
            events: event_sub,
            ioctl_state,
            secure_network,
            started_join: false,
        }
    }

    async fn load_clm(&mut self, clm: &[u8]) {
        // The chunk plus its headers must fit the ioctl buffer.
        const CHUNK_SIZE: usize = crate::ioctl::MAX_IOCTL_LEN - 8 - 12;

        debug!("Downloading CLM...");

        let mut offs = 0;
        for chunk in clm.chunks(CHUNK_SIZE) {
            let mut flag = DOWNLOAD_FLAG_HANDLER_VER;
            if offs == 0 {
                flag |= DOWNLOAD_FLAG_BEGIN;
            }
            offs += chunk.len();
            if offs == clm.len() {
                flag |= DOWNLOAD_FLAG_END;
            }

            let header = DownloadHeader {
                flag,
                dload_type: DOWNLOAD_TYPE_CLM,
                len: chunk.len() as _,
                crc: 0,
            };
            let mut buf = [0; 8 + 12 + CHUNK_SIZE];
            buf[0..8].copy_from_slice(b"clmload\x00");
            buf[8..20].copy_from_slice(header.to_bytes());
            buf[20..][..chunk.len()].copy_from_slice(chunk);
            self.ioctl(IoctlType::Set, Ioctl::SetVar, 0, &mut buf[..8 + 12 + chunk.len()])
                .await;
        }

        // check clmload ok
        assert_eq!(self.get_iovar_u32("clmload_status").await, 0);
    }

    /// Initialize WiFi controller.
    pub async fn init(&mut self, clm: &[u8], config: Config) {
        self.load_clm(clm).await;

        debug!("Configuring misc stuff...");

        // Disable tx gloming which transfers multiple packets in one request.
        // 'glom' is short for "conglomerate" which means "gather together into
        // a compact mass".
        self.set_iovar_u32("bus:txglom", 0).await;
        self.set_iovar_u32("apsta", 1).await;

        // read MAC addr.
        let mac_addr = self.address().await;
        debug!("mac addr: {:02x}", Bytes(&mac_addr));

        let country = config.country;
        let country_info = CountryInfo {
            country_abbrev: [country.code[0], country.code[1], 0, 0],
            country_code: [country.code[0], country.code[1], 0, 0],
            rev: if country.rev == 0 { -1 } else { country.rev as _ },
        };
        self.set_iovar("country", country_info.to_bytes()).await;

        // set country takes some time, next ioctls fail if we don't wait.
        Timer::after_millis(100).await;

        // Set antenna to chip antenna
        self.ioctl_set_u32(Ioctl::SetAntdiv, 0, 0).await;

        self.set_iovar_u32("bus:txglom", 0).await;
        Timer::after_millis(100).await;
        //self.set_iovar_u32("apsta", 1).await; // this crashes, also we already did it before...??
        //Timer::after_millis(100).await;
        self.set_iovar_u32("ampdu_ba_wsize", 8).await;
        Timer::after_millis(100).await;
        self.set_iovar_u32("ampdu_mpdu", 4).await;
        Timer::after_millis(100).await;
        //self.set_iovar_u32("ampdu_rx_factor", 0).await; // this crashes

        //Timer::after_millis(100).await;

        // evts
        let mut evts = EventMask {
            iface: 0,
            events: [0xFF; 24],
        };

        // Disable spammy uninteresting events.
        evts.unset(Event::RADIO);
        evts.unset(Event::IF);
        evts.unset(Event::PROBREQ_MSG);
        evts.unset(Event::PROBREQ_MSG_RX);
        evts.unset(Event::PROBRESP_MSG);
        evts.unset(Event::PROBRESP_MSG);
        evts.unset(Event::ROAM);

        self.set_iovar("bsscfg:event_msgs", evts.to_bytes()).await;

        Timer::after_millis(100).await;

        // set wifi up
        self.up().await;

        Timer::after_millis(100).await;

        self.ioctl_set_u32(Ioctl::SetGmode, 0, 1).await; // SET_GMODE = auto
        self.ioctl_set_u32(Ioctl::SetBand, 0, 0).await; // SET_BAND = any

        Timer::after_millis(100).await;

        self.state_ch.set_hardware_address(HardwareAddress::Ethernet(mac_addr));

        // Have the runner (re-)apply the multicast filter list, in case the
        // network stack was configured before init got this far.
        self.state_ch.mark_multicast_filter_changed();

        debug!("cyw43 control init done");
    }

    /// Set the WiFi interface up.
    async fn up(&mut self) {
        self.ioctl(IoctlType::Set, Ioctl::Up, 0, &mut []).await;
    }

    /// Set the interface down.
    async fn down(&mut self) {
        self.ioctl(IoctlType::Set, Ioctl::Down, 0, &mut []).await;
    }

    /// Set power management mode.
    pub async fn set_power_management(&mut self, mode: PowerManagementMode) {
        // power save mode
        let mode_num = mode.mode();
        if mode_num == 2 {
            self.set_iovar_u32("pm2_sleep_ret", mode.sleep_ret_ms() as u32).await;
            self.set_iovar_u32("bcn_li_bcn", mode.beacon_period() as u32).await;
            self.set_iovar_u32("bcn_li_dtim", mode.dtim_period() as u32).await;
            self.set_iovar_u32("assoc_listen", mode.assoc() as u32).await;
        }
        self.ioctl_set_u32(Ioctl::SetPm, 0, mode_num).await;
    }

    /// Join a network with the provided SSID using the specified options.
    pub async fn join(&mut self, ssid: &str, options: JoinOptions<'_>) -> Result<(), JoinError> {
        validate_join_options(&options)?;

        if self.started_join {
            self.leave().await;
        }
        self.started_join = true;

        self.set_iovar_u32("ampdu_ba_wsize", 8).await;

        if options.auth == JoinAuth::Open {
            self.ioctl_set_u32(Ioctl::SetWsec, 0, 0).await;
            self.set_iovar_u32x2("bsscfg:sup_wpa", 0, 0).await;
            self.ioctl_set_u32(Ioctl::SetInfra, 0, 1).await;
            self.ioctl_set_u32(Ioctl::SetAuth, 0, 0).await;
            self.ioctl_set_u32(Ioctl::SetWpaAuth, 0, WPA_AUTH_DISABLED).await;
        } else {
            let mut wsec = 0;
            if options.cipher_aes {
                wsec |= WSEC_AES;
            }
            if options.cipher_tkip {
                wsec |= WSEC_TKIP;
            }
            self.ioctl_set_u32(Ioctl::SetWsec, 0, wsec).await;

            self.set_iovar_u32x2("bsscfg:sup_wpa", 0, 1).await;
            self.set_iovar_u32x2("bsscfg:sup_wpa2_eapver", 0, 0xFFFF_FFFF).await;
            self.set_iovar_u32x2("bsscfg:sup_wpa_tmo", 0, 2500).await;

            Timer::after_millis(100).await;

            let (wpa12, wpa3, auth, mfp, wpa_auth) = match options.auth {
                JoinAuth::Open => unreachable!(),
                JoinAuth::Wpa => (true, false, AUTH_OPEN, MFP_NONE, WPA_AUTH_WPA_PSK),
                JoinAuth::Wpa2 => (true, false, AUTH_OPEN, MFP_CAPABLE, WPA_AUTH_WPA2_PSK),
                JoinAuth::Wpa3 => (false, true, AUTH_SAE, MFP_REQUIRED, WPA_AUTH_WPA3_SAE_PSK),
                JoinAuth::Wpa2Wpa3 => (true, true, AUTH_SAE, MFP_CAPABLE, WPA_AUTH_WPA3_SAE_PSK),
            };

            if wpa12 {
                let mut flags = 0;
                if !options.passphrase_is_prehashed {
                    flags |= 1;
                }
                let mut pfi = PassphraseInfo {
                    len: options.passphrase.len() as _,
                    flags,
                    passphrase: [0; 64],
                };
                pfi.passphrase[..options.passphrase.len()].copy_from_slice(options.passphrase);
                Timer::after_millis(3).await;
                self.ioctl(IoctlType::Set, Ioctl::SetWsecPmk, 0, &mut pfi.to_bytes().clone())
                    .await;
            }

            if wpa3 {
                let mut pfi = SaePassphraseInfo {
                    len: options.passphrase.len() as _,
                    passphrase: [0; 128],
                };
                pfi.passphrase[..options.passphrase.len()].copy_from_slice(options.passphrase);
                Timer::after_millis(3).await;
                self.set_iovar("sae_password", pfi.to_bytes()).await;
            }

            self.ioctl_set_u32(Ioctl::SetInfra, 0, 1).await;
            self.ioctl_set_u32(Ioctl::SetAuth, 0, auth).await;
            self.set_iovar_u32("mfp", mfp).await;
            self.ioctl_set_u32(Ioctl::SetWpaAuth, 0, wpa_auth).await;
        }

        let mut i = SsidInfo {
            len: ssid.len() as _,
            ssid: [0; 32],
        };
        i.ssid[..ssid.len()].copy_from_slice(ssid.as_bytes());

        let secure_network = options.auth != JoinAuth::Open;
        self.secure_network.store(secure_network, Relaxed);
        let result = self.wait_for_join(i, secure_network).await;
        if result.is_ok() {
            self.started_join = false;
        }
        result
    }

    async fn wait_for_join(&mut self, i: SsidInfo, secure_network: bool) -> Result<(), JoinError> {
        struct UnsubscribeOnDrop<'a>(&'a Events);

        impl Drop for UnsubscribeOnDrop<'_> {
            fn drop(&mut self) {
                self.0.mask.disable_all();
            }
        }

        let _uod = UnsubscribeOnDrop(self.events);

        self.events.mask.enable(&[Event::SET_SSID, Event::AUTH, Event::PSK_SUP]);
        let mut subscriber = self.events.queue.subscriber().unwrap();
        // the actual join operation starts here
        // we make sure to enable events before so we don't miss any

        self.ioctl(IoctlType::Set, Ioctl::SetSsid, 0, &mut i.to_bytes().clone())
            .await;

        // To complete the join on an open network, we wait for a SET_SSID event with status SUCCESS
        // For secured networks, we wait for a PSK_SUP event with status 6 "UNSOLICITED"
        let result = loop {
            let msg = subscriber.next_message_pure().await;

            let status = EStatus::from(msg.header.status as u8);
            match (msg.header.event_type, status, secure_network) {
                // Join operation ends with SET_SSID event for open networks
                (Event::SET_SSID, EStatus::SUCCESS, false) => break Ok(()),
                (Event::SET_SSID, EStatus::NO_NETWORKS, _) => break Err(JoinError::NetworkNotFound),
                (Event::SET_SSID, status, _) if status != EStatus::SUCCESS => {
                    break Err(JoinError::JoinFailure(status as u8));
                }
                // PSK_SUP status 4 means waiting for M1, not the generic ABORT status.
                // Ignore it only without a failure reason; reason 15 is a handshake timeout.
                (Event::PSK_SUP, _, true) if msg.header.status == 4 && msg.header.reason == 0 => {}
                // Event PSK_SUP with status 6 "UNSOLICITED" indicates success for secure networks
                (Event::PSK_SUP, EStatus::UNSOLICITED, true) => break Ok(()),
                // Events indicating authentication failure, possibly due to incorrect password
                (Event::PSK_SUP, _, true) | (Event::AUTH, EStatus::FAIL, true) => {
                    break Err(JoinError::AuthenticationFailure);
                }
                _ => {}
            };
        };

        match result {
            Ok(()) => debug!("JOINED"),
            Err(JoinError::InvalidPassphrase) => debug!("JOIN failed: invalid passphrase"),
            Err(JoinError::JoinFailure(status)) => debug!("JOIN failed: status={}", status),
            Err(JoinError::NetworkNotFound) => debug!("JOIN failed: network not found"),
            Err(JoinError::AuthenticationFailure) => debug!("JOIN failed: authentication failure"),
        };

        result
    }

    /// Set GPIO pin on WiFi chip.
    pub async fn gpio_set(&mut self, gpio_n: u8, gpio_en: bool) {
        assert!(gpio_n < 3);
        self.set_iovar_u32x2("gpioout", 1 << gpio_n, if gpio_en { 1 << gpio_n } else { 0 })
            .await
    }

    /// Start open access point.
    pub async fn start_ap_open(&mut self, ssid: &str, channel: u8) {
        self.start_ap(ssid, "", ApAuth::Open, channel).await;
    }

    /// Start WPA2 protected access point.
    pub async fn start_ap_wpa2(&mut self, ssid: &str, passphrase: &str, channel: u8) {
        self.start_ap(ssid, passphrase, ApAuth::Wpa2, channel).await;
    }

    /// Start WPA3 protected access point.
    ///
    /// Requires compatible CYW43 firmware and client support.
    pub async fn start_ap_wpa3(&mut self, ssid: &str, passphrase: &str, channel: u8) {
        self.start_ap(ssid, passphrase, ApAuth::Wpa3, channel).await;
    }

    /// Start WPA2/WPA3 transition mode access point.
    ///
    /// WPA3 requires compatible CYW43 firmware and client support.
    pub async fn start_ap_wpa2_wpa3(&mut self, ssid: &str, passphrase: &str, channel: u8) {
        self.start_ap(ssid, passphrase, ApAuth::Wpa2Wpa3, channel).await;
    }

    /// Start an access point with the specified authentication type.
    ///
    /// WPA3 requires compatible CYW43 firmware and client support.
    pub async fn start_ap(&mut self, ssid: &str, passphrase: &str, auth: ApAuth, channel: u8) {
        if auth != ApAuth::Open && (passphrase.len() < MIN_PSK_LEN || passphrase.len() > MAX_PSK_LEN) {
            panic!("Passphrase is too short or too long");
        }
        self.start_ap_with(ssid, Some(passphrase), auth, channel).await
    }

    /// Starts a WPA2-PSK access point whose 4-way handshake runs on the host,
    /// for firmware without an authenticator of its own (no `idauth`, as
    /// Raspberry Pi's builds for Linux). With such firmware,
    /// [`Self::start_ap_wpa2`] lets stations associate but never gives them
    /// keys.
    ///
    /// `pmk` is [`crate::wpa2_pmk`] of the passphrase and SSID; it is slow to
    /// derive, so derive it once. `seed` must be secret and different on every
    /// start (from a hardware RNG): the handshake nonces and the group key
    /// come from it.
    #[cfg(feature = "host-auth")]
    pub async fn start_ap_wpa2_host_auth(&mut self, ssid: &str, pmk: &[u8; 32], seed: [u8; 32], channel: u8) {
        let ap_mac = self.address().await;
        self.ioctl_state.set_host_auth(crate::host_auth::Network {
            pmk: *pmk,
            ap_mac,
            seed,
        });
        self.start_ap_with(ssid, None, ApAuth::Wpa2, channel).await
    }

    /// Starts an access point; `passphrase` is `None` when the host
    /// authenticates stations.
    async fn start_ap_with(&mut self, ssid: &str, passphrase: Option<&str>, auth: ApAuth, channel: u8) {
        let (security, mfp, wpa_auth) = match auth {
            ApAuth::Open => (Security::OPEN, MFP_NONE, WPA_AUTH_DISABLED),
            ApAuth::Wpa2 => (Security::WPA2_AES_PSK, MFP_NONE, WPA_AUTH_WPA2_PSK | WPA_AUTH_WPA_PSK),
            ApAuth::Wpa3 => (Security::WPA3_SAE, MFP_REQUIRED, WPA_AUTH_WPA3_SAE_PSK),
            ApAuth::Wpa2Wpa3 => (
                Security::WPA3_WPA2_PSK,
                MFP_CAPABLE,
                WPA_AUTH_WPA2_PSK | WPA_AUTH_WPA3_SAE_PSK,
            ),
        };

        // Temporarily set wifi down
        self.down().await;

        // Turn off APSTA mode
        self.set_iovar_u32("apsta", 0).await;

        // Set wifi up again
        self.up().await;

        // Disable authentication
        self.ioctl_set_u32(Ioctl::SetAuth, 0, AUTH_OPEN).await;

        // Turn on AP mode
        self.ioctl_set_u32(Ioctl::SetAp, 0, 1).await;

        // Set SSID
        let mut i = SsidInfoWithIndex {
            index: 0,
            ssid_info: SsidInfo {
                len: ssid.len() as _,
                ssid: [0; 32],
            },
        };
        i.ssid_info.ssid[..ssid.len()].copy_from_slice(ssid.as_bytes());
        self.set_iovar("bsscfg:ssid", i.to_bytes()).await;

        // Set channel number
        self.ioctl_set_u32(Ioctl::SetChannel, 0, channel as u32).await;

        // Set security
        self.set_iovar_u32x2("bsscfg:wsec", 0, (security as u32) & 0xFF).await;

        // Set management frame protection
        self.set_iovar_u32("mfp", mfp).await;

        // Set WPA authentication
        self.set_iovar_u32x2("bsscfg:wpa_auth", 0, wpa_auth).await;

        if auth != ApAuth::Open
            && let Some(passphrase) = passphrase
        {
            Timer::after_millis(100).await;

            match auth {
                ApAuth::Open => unreachable!(),
                ApAuth::Wpa2 => self.set_ap_wpa2_passphrase(passphrase).await,
                ApAuth::Wpa3 => self.set_ap_sae_passphrase(passphrase).await,
                ApAuth::Wpa2Wpa3 => {
                    self.set_ap_sae_passphrase(passphrase).await;
                    self.set_ap_wpa2_passphrase(passphrase).await;
                }
            }
        }

        // Change multicast rate from 1 Mbps to 11 Mbps
        self.set_iovar_u32("2g_mrate", 11000000 / 500000).await;

        // Start AP
        self.set_iovar_u32x2("bss", 0, 1).await; // bss = BSS_UP
    }

    async fn set_ap_wpa2_passphrase(&mut self, passphrase: &str) {
        let mut pfi = PassphraseInfo {
            len: passphrase.len() as _,
            flags: 1, // WSEC_PASSPHRASE
            passphrase: [0; 64],
        };
        pfi.passphrase[..passphrase.len()].copy_from_slice(passphrase.as_bytes());
        self.ioctl(IoctlType::Set, Ioctl::SetWsecPmk, 0, &mut pfi.to_bytes().clone())
            .await;
    }

    async fn set_ap_sae_passphrase(&mut self, passphrase: &str) {
        let mut pfi = SaePassphraseInfo {
            len: passphrase.len() as _,
            passphrase: [0; 128],
        };
        pfi.passphrase[..passphrase.len()].copy_from_slice(passphrase.as_bytes());
        self.set_iovar("sae_password", pfi.to_bytes()).await;
    }

    /// Closes access point.
    pub async fn close_ap(&mut self) {
        // Stop AP
        self.set_iovar_u32x2("bss", 0, 0).await; // bss = BSS_DOWN

        // Turn off AP mode
        self.ioctl_set_u32(Ioctl::SetAp, 0, 0).await;

        // Temporarily set wifi down
        self.down().await;

        // Turn on APSTA mode
        self.set_iovar_u32("apsta", 1).await;

        // Set wifi up again
        self.up().await;
    }

    /// Retrieve the list of configured multicast hardware addresses.
    pub async fn list_multicast_addresses(&mut self, result: &mut [[u8; 6]; 10]) -> usize {
        let mut buf = [0; 64];
        self.get_iovar("mcast_list", &mut buf).await;

        let n = u32::from_le_bytes(buf[..4].try_into().unwrap()) as usize;
        let used = &buf[4..][..n * 6];

        for (addr, output) in zip(used.chunks(6), result.iter_mut()) {
            output.copy_from_slice(addr)
        }

        n
    }

    /// Retrieve the latest RSSI value
    pub async fn get_rssi(&mut self) -> i32 {
        let mut rssi_buf = [0u8; 4];
        let n = self.ioctl(IoctlType::Get, Ioctl::GetRssi, 0, &mut rssi_buf).await;
        assert_eq!(n, 4);
        i32::from_ne_bytes(rssi_buf)
    }

    /// Arm the firmware's offloaded MAC-layer keepalive (`mkeep_alive`).
    /// The chip emits a periodic null-data frame to the AP every
    /// `period_ms` with no host wakeups, preventing AP idle-station reaping.
    /// `id` selects one of the firmware's keepalive slots.
    pub async fn keepalive(&mut self, id: u8, period_ms: u32) {
        // wl_mkeep_alive_pkt { version, length, period_msec,
        //                      len_bytes, keep_alive_id, data[] }
        let mut pkt = [0u8; 11];
        pkt[0..2].copy_from_slice(&1u16.to_le_bytes()); // version = WL_MKEEP_ALIVE_VERSION
        pkt[2..4].copy_from_slice(&11u16.to_le_bytes()); // length = WL_MKEEP_ALIVE_FIXED_LEN
        pkt[4..8].copy_from_slice(&period_ms.to_le_bytes()); // period_msec
        pkt[8..10].copy_from_slice(&0u16.to_le_bytes()); // len_bytes = 0 → null frame
        pkt[10] = id; // keep_alive_id
        self.set_iovar("mkeep_alive", &pkt).await;
    }

    async fn set_iovar_u32x2(&mut self, name: &str, val1: u32, val2: u32) {
        let mut buf = [0; 8];
        buf[0..4].copy_from_slice(&val1.to_le_bytes());
        buf[4..8].copy_from_slice(&val2.to_le_bytes());
        self.set_iovar(name, &buf).await
    }

    async fn set_iovar_u32(&mut self, name: &str, val: u32) {
        self.set_iovar(name, &val.to_le_bytes()).await
    }

    async fn get_iovar_u32(&mut self, name: &str) -> u32 {
        let mut buf = [0; 4];
        let len = self.get_iovar(name, &mut buf).await;
        assert_eq!(len, 4);
        u32::from_le_bytes(buf)
    }

    async fn set_iovar(&mut self, name: &str, val: &[u8]) {
        self.set_iovar_v::<196>(name, val).await
    }

    async fn set_iovar_v<const BUFSIZE: usize>(&mut self, name: &str, val: &[u8]) {
        debug!("iovar set {} len={}", name, val.len());

        let mut buf = [0; BUFSIZE];
        buf[..name.len()].copy_from_slice(name.as_bytes());
        buf[name.len()] = 0;
        buf[name.len() + 1..][..val.len()].copy_from_slice(val);

        let total_len = name.len() + 1 + val.len();
        self.ioctl_inner(IoctlType::Set, Ioctl::SetVar, 0, &mut buf[..total_len])
            .await;
    }

    // TODO this is not really working, it always returns all zeros.
    async fn get_iovar(&mut self, name: &str, res: &mut [u8]) -> usize {
        debug!("iovar get {}", name);

        let mut buf = [0; 64];
        buf[..name.len()].copy_from_slice(name.as_bytes());
        buf[name.len()] = 0;

        let total_len = max(name.len() + 1, res.len());
        let res_len = self
            .ioctl_inner(IoctlType::Get, Ioctl::GetVar, 0, &mut buf[..total_len])
            .await;

        let out_len = min(res.len(), res_len);
        res[..out_len].copy_from_slice(&buf[..out_len]);
        out_len
    }

    async fn ioctl_set_u32(&mut self, cmd: Ioctl, iface: u32, val: u32) {
        let mut buf = val.to_le_bytes();
        self.ioctl(IoctlType::Set, cmd, iface, &mut buf).await;
    }

    async fn ioctl(&mut self, kind: IoctlType, cmd: Ioctl, iface: u32, buf: &mut [u8]) -> usize {
        if kind == IoctlType::Set {
            debug!("ioctl set {:?} iface {} len={}", cmd, iface, buf.len());
        }

        self.ioctl_inner(kind, cmd, iface, buf).await
    }

    async fn ioctl_inner(&mut self, kind: IoctlType, cmd: Ioctl, iface: u32, buf: &mut [u8]) -> usize {
        let ioctl = DropGuard::new(self.ioctl_state, |s| s.cancel_ioctl());
        let resp_len = ioctl.do_ioctl(kind, cmd, iface, buf).await;
        DropGuard::dismiss(ioctl);

        resp_len
    }

    /// Start a wifi scan
    ///
    /// Returns a `Stream` of networks found by the device
    ///
    /// # Note
    /// Device events are currently implemented using a bounded queue.
    /// To not miss any events, you should make sure to always await the stream.
    pub async fn scan(&mut self, scan_opts: ScanOptions) -> Scanner<'_> {
        const SCANTYPE_ACTIVE: u8 = 0;
        const SCANTYPE_PASSIVE: u8 = 1;

        let dwell_time = match scan_opts.dwell_time {
            None => !0,
            Some(t) => {
                let mut t = t.as_millis() as u32;
                if t == !0 {
                    t = !0 - 1;
                }
                t
            }
        };

        let mut active_time = !0;
        let mut passive_time = !0;
        let scan_type = match scan_opts.scan_type {
            ScanType::Active => {
                active_time = dwell_time;
                SCANTYPE_ACTIVE
            }
            ScanType::Passive => {
                passive_time = dwell_time;
                SCANTYPE_PASSIVE
            }
        };

        let scan_params = ScanParams {
            version: 1,
            action: 1,
            sync_id: 1,
            ssid_len: scan_opts.ssid.as_ref().map(|e| e.len() as u32).unwrap_or(0),
            ssid: scan_opts
                .ssid
                .map(|e| {
                    let mut ssid = [0; 32];
                    ssid[..e.len()].copy_from_slice(e.as_bytes());
                    ssid
                })
                .unwrap_or([0; 32]),
            bssid: scan_opts.bssid.unwrap_or([0xff; 6]),
            bss_type: 2,
            scan_type,
            nprobes: scan_opts.nprobes.unwrap_or(!0).into(),
            active_time,
            passive_time,
            home_time: scan_opts.home_time.map(|e| e.as_millis() as u32).unwrap_or(!0),
            channel_num: 0,
            channel_list: [0; 1],
        };

        self.events.mask.enable(&[Event::ESCAN_RESULT]);
        let subscriber = self.events.queue.subscriber().unwrap();
        // Own scan state before awaiting so Scanner cleans it up on cancellation.
        let scanner = Scanner {
            subscriber,
            events: self.events,
        };
        self.set_iovar_v::<256>("escan", scan_params.to_bytes()).await;

        scanner
    }
    /// Leave the wifi, with which we are currently associated.
    pub async fn leave(&mut self) {
        self.ioctl(IoctlType::Set, Ioctl::Disassoc, 0, &mut []).await;
        self.started_join = false;
        info!("Disassociated")
    }

    /// Gets the MAC address of the device
    pub async fn address(&mut self) -> [u8; 6] {
        let mut mac_addr = [0; 6];
        assert_eq!(self.get_iovar("cur_etheraddr", &mut mac_addr).await, 6);
        mac_addr
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "log")]
    #[test]
    fn credential_logs_are_metadata_only() {
        extern crate std;

        use core::future::Future;
        use core::pin::pin;
        use core::task::{Context, Poll, Waker};
        use std::format;
        use std::string::String;
        use std::sync::Mutex;

        struct Logger(Mutex<String>);
        impl log::Log for Logger {
            fn enabled(&self, _: &log::Metadata<'_>) -> bool {
                true
            }

            fn log(&self, record: &log::Record<'_>) {
                use std::fmt::Write;
                writeln!(self.0.lock().unwrap(), "{}", record.args()).unwrap();
            }

            fn flush(&self) {}
        }
        static LOGGER: Logger = Logger(Mutex::new(String::new()));
        log::set_logger(&LOGGER).unwrap();
        log::set_max_level(log::LevelFilter::Trace);

        let mut channel = ch::State::<1, 1>::new();
        let (runner, _device) = ch::new(&mut channel, ch::driver::HardwareAddress::Ethernet([0; 6]), crate::MTU);
        let (state_ch, _, _) = runner.split();
        let events = Events::new();
        let ioctl = IoctlState::new();
        let secure = AtomicBool::new(false);
        let mut control = Control::new(state_ch, &events, &ioctl, &secure);
        let mut cx = Context::from_waker(Waker::noop());
        let secret = b"CredentialMarker123";

        for iovar in [false, true] {
            let mut request = *secret;
            let operation = async {
                if iovar {
                    control.set_iovar("sae_password", &request).await;
                } else {
                    control.ioctl(IoctlType::Set, Ioctl::SetWsecPmk, 0, &mut request).await;
                }
            };
            let mut operation = pin!(operation);
            assert!(operation.as_mut().poll(&mut cx).is_pending());
            let mut pending = pin!(ioctl.wait_pending());
            let Poll::Ready(pending) = pending.as_mut().poll(&mut cx) else {
                panic!("missing ioctl request");
            };
            assert!(ioctl.request()[..pending.len].ends_with(secret));
            ioctl.ioctl_done(secret);
            assert!(operation.as_mut().poll(&mut cx).is_ready());
        }

        let mut bdc_packet = [0; 4 + 19];
        bdc_packet[4..].copy_from_slice(secret);
        assert_eq!(crate::structs::BdcHeader::parse(&mut bdc_packet).unwrap().1, secret);

        let logs = LOGGER.0.lock().unwrap();

        assert!(logs.contains("ioctl set SetWsecPmk iface 0 len=19"));
        assert!(logs.contains("iovar set sae_password len=19"));
        assert!(logs.contains("IOCTL Response len=19"));
        assert!(!logs.contains(core::str::from_utf8(secret).unwrap()));
        let hex = secret.iter().map(|byte| format!("{:02x}", byte)).collect::<String>();
        let compact = logs
            .chars()
            .filter(|c| !c.is_whitespace() && *c != ',' && *c != '[' && *c != ']')
            .collect::<String>();
        assert!(!compact.contains(&hex[..8]));
    }

    #[test]
    fn validate_join_passphrase() {
        let too_short = [0; MIN_PSK_LEN - 1];
        assert!(matches!(
            validate_join_options(&JoinOptions::new(&too_short)),
            Err(JoinError::InvalidPassphrase)
        ));

        let minimum = [0; MIN_PSK_LEN];
        assert!(validate_join_options(&JoinOptions::new(&minimum)).is_ok());

        let maximum = [0; MAX_PSK_LEN];
        assert!(validate_join_options(&JoinOptions::new(&maximum)).is_ok());

        let too_long = [0; MAX_PSK_LEN + 1];
        assert!(matches!(
            validate_join_options(&JoinOptions::new(&too_long)),
            Err(JoinError::InvalidPassphrase)
        ));
    }

    #[test]
    fn validate_join_prehashed_passphrase() {
        let passphrase = [0; 32];
        let mut options = JoinOptions::new(&passphrase);
        options.auth = JoinAuth::Wpa2;
        options.passphrase_is_prehashed = true;
        assert!(validate_join_options(&options).is_ok());

        options.auth = JoinAuth::Wpa3;
        assert!(matches!(
            validate_join_options(&options),
            Err(JoinError::InvalidPassphrase)
        ));

        let invalid_passphrase = [0; 31];
        options.auth = JoinAuth::Wpa2;
        options.passphrase = &invalid_passphrase;
        assert!(matches!(
            validate_join_options(&options),
            Err(JoinError::InvalidPassphrase)
        ));
    }

    #[test]
    fn validate_join_open_network_ignores_passphrase() {
        let options = JoinOptions::new_open();
        assert!(validate_join_options(&options).is_ok());
    }
}

/// WiFi network scanner.
pub struct Scanner<'a> {
    subscriber: EventSubscriber<'a>,
    events: &'a Events,
}

impl Scanner<'_> {
    /// Wait for the next found network.
    pub async fn next(&mut self) -> Option<BssInfo> {
        let event = self.subscriber.next_message_pure().await;
        if event.header.status != EStatus::PARTIAL {
            self.events.mask.disable_all();
            return None;
        }

        if let events::Payload::BssInfo(bss) = event.payload {
            Some(bss)
        } else {
            None
        }
    }
}

impl Drop for Scanner<'_> {
    fn drop(&mut self) {
        self.events.mask.disable_all();
    }
}

#[cfg(test)]
mod psk_event_tests {
    use core::future::Future;
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};

    use super::*;

    fn pending_ioctl(ioctl: &IoctlState, cx: &mut Context<'_>) -> crate::ioctl::PendingIoctl {
        let mut pending = pin!(ioctl.wait_pending());
        let Poll::Ready(request) = pending.as_mut().poll(cx) else {
            panic!("expected a pending ioctl");
        };
        request
    }

    fn poll_to_join_events(
        mut join: core::pin::Pin<&mut impl Future<Output = Result<(), JoinError>>>,
        ioctl: &IoctlState,
        cx: &mut Context<'_>,
    ) {
        loop {
            assert!(join.as_mut().poll(cx).is_pending());
            let request = pending_ioctl(ioctl, cx);
            assert!(!matches!(request.cmd, Ioctl::Disassoc));
            ioctl.ioctl_done(&[]);
            if matches!(request.cmd, Ioctl::SetSsid) {
                assert!(join.as_mut().poll(cx).is_pending());
                return;
            }
        }
    }

    fn publish_event(events: &Events, event_type: Event, status: u32, reason: u32) {
        events
            .queue
            .immediate_publisher()
            .publish_immediate(events::Message::new(
                events::Status {
                    event_type,
                    status,
                    reason,
                },
                events::Payload::None,
            ));
    }

    fn assert_cleanup_before_configuration(
        mut join: core::pin::Pin<&mut impl Future<Output = Result<(), JoinError>>>,
        ioctl: &IoctlState,
        cx: &mut Context<'_>,
    ) {
        assert!(join.as_mut().poll(cx).is_pending());
        assert!(matches!(pending_ioctl(ioctl, cx).cmd, Ioctl::Disassoc));
        assert!(join.as_mut().poll(cx).is_pending());
        assert!(pin!(ioctl.wait_pending()).as_mut().poll(cx).is_pending());
        ioctl.ioctl_done(&[]);
        assert!(join.as_mut().poll(cx).is_pending());
        assert!(matches!(pending_ioctl(ioctl, cx).cmd, Ioctl::SetVar));
    }

    fn replay_psk_events(events: &[(u32, u32)]) -> Poll<Result<(), JoinError>> {
        let mut state: crate::State = crate::State::new();
        let (runner, _device) = ch::new(&mut state.net.ch, HardwareAddress::Ethernet([0; 6]), crate::MTU);

        let mut control = Control::new(
            runner.state_runner(),
            &state.net.events,
            &state.ioctl_state,
            &state.net.secure_network,
        );

        let mut join = pin!(control.wait_for_join(SsidInfo { len: 0, ssid: [0; 32] }, true));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(join.as_mut().poll(&mut cx).is_pending());

        // Complete SetSsid as the radio runner would, then drive the real join
        // future through its event queue without an application timeout.
        {
            let mut pending = pin!(state.ioctl_state.wait_pending());

            assert!(pending.as_mut().poll(&mut cx).is_ready());
        }

        state.ioctl_state.ioctl_done(&[]);
        assert!(join.as_mut().poll(&mut cx).is_pending());

        let mut result = Poll::Pending;
        for &(status, reason) in events {
            state
                .net
                .events
                .queue
                .immediate_publisher()
                .publish_immediate(events::Message::new(
                    events::Status {
                        event_type: Event::PSK_SUP,
                        status,
                        reason,
                    },
                    events::Payload::None,
                ));

            result = join.as_mut().poll(&mut cx);

            if result.is_ready() {
                break;
            }
        }

        result
    }

    #[test]
    fn m1_timeout_fails_join() {
        assert!(matches!(
            replay_psk_events(&[(4, 15)]),
            Poll::Ready(Err(JoinError::AuthenticationFailure))
        ));
    }

    #[test]
    fn waiting_for_m1_without_an_error_allows_join_to_complete() {
        assert!(replay_psk_events(&[(4, 0)]).is_pending());

        assert!(matches!(replay_psk_events(&[(4, 0), (6, 0)]), Poll::Ready(Ok(()))));
    }

    #[test]
    fn cancelled_join_is_cleaned_up_before_retry() {
        // Cover cancellation before sending configuration, after sending it,
        // and while waiting for association events.
        for phase in 0..3 {
            let mut state: crate::State = crate::State::new();
            let (runner, _device) = ch::new(&mut state.net.ch, HardwareAddress::Ethernet([0; 6]), crate::MTU);
            let mut control = Control::new(
                runner.state_runner(),
                &state.net.events,
                &state.ioctl_state,
                &state.net.secure_network,
            );
            let mut cx = Context::from_waker(Waker::noop());

            {
                let mut join = pin!(control.join("test", JoinOptions::new_open()));
                if phase == 2 {
                    poll_to_join_events(join.as_mut(), &state.ioctl_state, &mut cx);
                } else {
                    assert!(join.as_mut().poll(&mut cx).is_pending());
                    if phase == 1 {
                        pending_ioctl(&state.ioctl_state, &mut cx);
                    }
                }
            }

            // Cancelling retry-entry cleanup must not lose the cleanup obligation.
            {
                let mut retry = pin!(control.join("test", JoinOptions::new_open()));
                assert!(retry.as_mut().poll(&mut cx).is_pending());
                assert!(matches!(
                    pending_ioctl(&state.ioctl_state, &mut cx).cmd,
                    Ioctl::Disassoc
                ));
            }
            let mut retry = pin!(control.join("test", JoinOptions::new_open()));
            assert_cleanup_before_configuration(retry.as_mut(), &state.ioctl_state, &mut cx);
        }
    }

    #[test]
    fn failed_join_is_cleaned_up_on_retry() {
        for status in [EStatus::NO_NETWORKS, EStatus::FAIL] {
            let mut state: crate::State = crate::State::new();
            let (runner, _device) = ch::new(&mut state.net.ch, HardwareAddress::Ethernet([0; 6]), crate::MTU);
            let mut control = Control::new(
                runner.state_runner(),
                &state.net.events,
                &state.ioctl_state,
                &state.net.secure_network,
            );
            let mut cx = Context::from_waker(Waker::noop());

            {
                let mut join = pin!(control.join("test", JoinOptions::new_open()));
                poll_to_join_events(join.as_mut(), &state.ioctl_state, &mut cx);
                publish_event(&state.net.events, Event::SET_SSID, status as u32, 0);
                match (status, join.as_mut().poll(&mut cx)) {
                    (EStatus::NO_NETWORKS, Poll::Ready(Err(JoinError::NetworkNotFound))) => {}
                    (EStatus::FAIL, Poll::Ready(Err(JoinError::JoinFailure(code)))) => {
                        assert_eq!(code, EStatus::FAIL as u8);
                    }
                    _ => panic!("join did not return its original failure"),
                }
                assert!(state.ioctl_state.is_idle());
            }
            let mut retry = pin!(control.join("test", JoinOptions::new_open()));
            assert_cleanup_before_configuration(retry.as_mut(), &state.ioctl_state, &mut cx);
        }
    }

    #[test]
    fn successful_join_does_not_require_retry_cleanup() {
        let mut state: crate::State = crate::State::new();
        let (runner, _device) = ch::new(&mut state.net.ch, HardwareAddress::Ethernet([0; 6]), crate::MTU);
        let mut control = Control::new(
            runner.state_runner(),
            &state.net.events,
            &state.ioctl_state,
            &state.net.secure_network,
        );
        let mut cx = Context::from_waker(Waker::noop());
        {
            let mut join = pin!(control.join("test", JoinOptions::new_open()));
            poll_to_join_events(join.as_mut(), &state.ioctl_state, &mut cx);
            publish_event(&state.net.events, Event::SET_SSID, EStatus::SUCCESS as u32, 0);
            assert!(matches!(join.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
        }
        let mut join = pin!(control.join("test", JoinOptions::new_open()));
        assert!(join.as_mut().poll(&mut cx).is_pending());
        assert!(matches!(pending_ioctl(&state.ioctl_state, &mut cx).cmd, Ioctl::SetVar));
    }

    #[test]
    fn explicit_leave_clears_cleanup_only_after_completion() {
        let mut state: crate::State = crate::State::new();
        let (runner, _device) = ch::new(&mut state.net.ch, HardwareAddress::Ethernet([0; 6]), crate::MTU);
        let mut control = Control::new(
            runner.state_runner(),
            &state.net.events,
            &state.ioctl_state,
            &state.net.secure_network,
        );
        let mut cx = Context::from_waker(Waker::noop());
        {
            let mut join = pin!(control.join("test", JoinOptions::new_open()));
            assert!(join.as_mut().poll(&mut cx).is_pending());
        }
        {
            let mut leave = pin!(control.leave());
            assert!(leave.as_mut().poll(&mut cx).is_pending());
            assert!(matches!(
                pending_ioctl(&state.ioctl_state, &mut cx).cmd,
                Ioctl::Disassoc
            ));
        }
        {
            let mut retry = pin!(control.join("test", JoinOptions::new_open()));
            assert!(retry.as_mut().poll(&mut cx).is_pending());
            assert!(matches!(
                pending_ioctl(&state.ioctl_state, &mut cx).cmd,
                Ioctl::Disassoc
            ));
        }
        {
            let mut leave = pin!(control.leave());
            assert!(leave.as_mut().poll(&mut cx).is_pending());
            assert!(matches!(
                pending_ioctl(&state.ioctl_state, &mut cx).cmd,
                Ioctl::Disassoc
            ));
            state.ioctl_state.ioctl_done(&[]);
            assert!(leave.as_mut().poll(&mut cx).is_ready());
        }
        let mut join = pin!(control.join("test", JoinOptions::new_open()));
        assert!(join.as_mut().poll(&mut cx).is_pending());
        assert!(matches!(pending_ioctl(&state.ioctl_state, &mut cx).cmd, Ioctl::SetVar));
    }
}

#[cfg(test)]
mod scan_cancellation_tests {
    use core::future::Future;
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};

    use super::*;

    #[test]
    fn dropping_scan_startup_cleans_events_and_allows_a_fresh_scan() {
        let mut state: crate::State = crate::State::new();
        let (runner, _device) = ch::new(&mut state.net.ch, HardwareAddress::Ethernet([0; 6]), crate::MTU);
        let mut control = Control::new(
            runner.state_runner(),
            &state.net.events,
            &state.ioctl_state,
            &state.net.secure_network,
        );
        let events = &state.net.events;
        let ioctl = &state.ioctl_state;
        let mut cx = Context::from_waker(Waker::noop());

        {
            let mut scan = pin!(control.scan(ScanOptions::default()));
            assert!(scan.as_mut().poll(&mut cx).is_pending());
            assert!(events.mask.is_enabled(Event::ESCAN_RESULT));
            assert!(events.queue.subscriber().is_err());
            assert!(!ioctl.is_idle());
            // Drop at the first Pending, before the runner takes the ioctl.
        }

        assert!(!events.mask.is_enabled(Event::ESCAN_RESULT));
        assert!(events.queue.subscriber().is_ok());
        assert!(ioctl.is_idle());
        assert!(pin!(ioctl.wait_pending()).as_mut().poll(&mut cx).is_pending());

        let mut scanner = {
            let mut scan = pin!(control.scan(ScanOptions::default()));
            assert!(scan.as_mut().poll(&mut cx).is_pending());
            assert!(events.mask.is_enabled(Event::ESCAN_RESULT));
            assert!(events.queue.subscriber().is_err());
            let Poll::Ready(request) = pin!(ioctl.wait_pending()).as_mut().poll(&mut cx) else {
                panic!("expected a pending scan request");
            };
            assert!(matches!(request.cmd, Ioctl::SetVar));
            assert!(request.kind == IoctlType::Set);
            ioctl.ioctl_done(&[]);
            let Poll::Ready(scanner) = scan.as_mut().poll(&mut cx) else {
                panic!("scan startup did not complete");
            };
            scanner
        };

        // Completing startup transfers the cleanup responsibility to Scanner.
        assert!(events.mask.is_enabled(Event::ESCAN_RESULT));
        assert!(events.queue.subscriber().is_err());
        {
            let mut next = pin!(scanner.next());
            assert!(next.as_mut().poll(&mut cx).is_pending());
            events
                .queue
                .immediate_publisher()
                .publish_immediate(events::Message::new(
                    events::Status {
                        event_type: Event::ESCAN_RESULT,
                        status: EStatus::SUCCESS as u32,
                        reason: 0,
                    },
                    events::Payload::None,
                ));
            assert!(matches!(next.as_mut().poll(&mut cx), Poll::Ready(None)));
        }
        assert!(!events.mask.is_enabled(Event::ESCAN_RESULT));
        drop(scanner);
        assert!(events.queue.subscriber().is_ok());
        assert!(ioctl.is_idle());
    }
}
