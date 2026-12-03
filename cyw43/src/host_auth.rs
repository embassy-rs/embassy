//! A host-side WPA2-PSK authenticator for access points, for firmware built
//! without one.
//!
//! Firmware for hosts that run `hostapd` (such as Raspberry Pi's builds for
//! Linux) has no `idauth`: it advertises WPA2 and lets stations associate,
//! then expects the host to run the 4-way handshake and install the keys.
//! This module does that: it answers EAPOL-Key frames, derives the keys from
//! the passphrase, and says which keys to install. It does no I/O itself; the
//! runner feeds it events and frames and carries out the [`Action`]s.
//!
//! WPA2-PSK with CCMP only (IEEE 802.11-2020 §12.7.6): no PMF, no WPA3, no
//! group rekeying.
//!
//! The cryptography goes through `embassy-crypto`, so the application must
//! register drivers for HMAC-SHA1 and AES-128 (ECB), from its HAL or from
//! `embassy-crypto-rustcrypto`.

use embassy_crypto::{Aes128, HmacSha1};
use embassy_time::{Duration, Instant};
use heapless::Vec;

use crate::fmt::Bytes;

/// Stations that can be mid-handshake or keyed at once.
pub(crate) const MAX_STATIONS: usize = 4;
/// How long to wait for a station's reply before resending.
const RETRY_TIMEOUT: Duration = Duration::from_secs(1);
/// Sends of message 1 or 3 before giving up on a station.
const MAX_SENDS: u8 = 4;
/// The largest EAPOL-Key frame this sends: Ethernet header, EAPOL-Key with
/// the wrapped RSN element and GTK.
pub(crate) const MAX_FRAME: usize = 192;

const ETHER_TYPE_EAPOL: u16 = 0x888E;
const EAPOL_VERSION: u8 = 2;
const EAPOL_TYPE_KEY: u8 = 3;
const DESCRIPTOR_RSN: u8 = 2;

// Key Information bits.
const KI_VERSION_HMAC_SHA1_AES: u16 = 2;
const KI_PAIRWISE: u16 = 1 << 3;
const KI_INSTALL: u16 = 1 << 6;
const KI_ACK: u16 = 1 << 7;
const KI_MIC: u16 = 1 << 8;
const KI_SECURE: u16 = 1 << 9;
const KI_ENCRYPTED_DATA: u16 = 1 << 12;
const KI_REQUEST: u16 = 1 << 11;

// Offsets in an EAPOL-Key frame, from the start of the EAPOL header.
const EAPOL_HEADER: usize = 4;
const OFF_KEY_INFO: usize = EAPOL_HEADER + 1;
const OFF_REPLAY: usize = EAPOL_HEADER + 5;
const OFF_NONCE: usize = EAPOL_HEADER + 13;
const OFF_MIC: usize = EAPOL_HEADER + 77;
const OFF_DATA_LEN: usize = EAPOL_HEADER + 93;
const KEY_FRAME_FIXED: usize = EAPOL_HEADER + 95;

const ETH_HEADER: usize = 14;

/// The RSN element the firmware puts in its beacons for WPA2-PSK with CCMP;
/// message 3 must repeat it exactly.
pub(crate) const RSN_ELEMENT: [u8; 22] = [
    0x30, 20, // RSN element, 20 bytes
    1, 0, // version 1
    0x00, 0x0F, 0xAC, 4, // group cipher: CCMP
    1, 0, 0x00, 0x0F, 0xAC, 4, // one pairwise cipher: CCMP
    1, 0, 0x00, 0x0F, 0xAC, 2, // one AKM: PSK
    // Capabilities: 16 PTKSA replay counters, as the firmware advertises.
    // Stations compare this element byte for byte with the beacon's, and
    // Android drops the handshake (reason 17) on any difference.
    0x0C, 0x00,
];

/// The pairwise master key for a WPA2 passphrase and SSID: PBKDF2-HMAC-SHA1
/// with 4096 iterations (IEEE 802.11-2020 J.4.1). Costly on a small MCU, so
/// derive it once per network.
pub fn pmk(passphrase: &str, ssid: &str) -> [u8; 32] {
    // The key schedule is the same for every iteration: set it up once.
    let keyed = HmacSha1::new(passphrase.as_bytes());
    let mut pmk = [0u8; 32];
    for (i, block) in pmk.chunks_mut(20).enumerate() {
        let mut mac = keyed.clone();
        mac.update(ssid.as_bytes());
        mac.update(&(i as u32 + 1).to_be_bytes());
        let mut u = mac.finalize();
        let mut t = u;
        for _ in 1..4096 {
            let mut mac = keyed.clone();
            mac.update(&u);
            u = mac.finalize();
            t.iter_mut().zip(u).for_each(|(t, u)| *t ^= u);
        }
        block.copy_from_slice(&t[..block.len()]);
    }
    pmk
}

/// IEEE 802.11 PRF-n over HMAC-SHA1, into `out`.
fn prf(key: &[u8], label: &[u8], data: &[&[u8]], out: &mut [u8]) {
    for (i, chunk) in out.chunks_mut(20).enumerate() {
        let mut mac = HmacSha1::new(key);
        mac.update(label);
        mac.update(&[0]);
        for d in data {
            mac.update(d);
        }
        mac.update(&[i as u8]);
        let digest = mac.finalize();
        chunk.copy_from_slice(&digest[..chunk.len()]);
    }
}

const KEY_WRAP_IV: [u8; 8] = [0xA6; 8];

/// AES key wrap (RFC 3394) of `plain`, a multiple of 8 bytes, into `out`,
/// which is 8 bytes longer.
fn key_wrap(kek: &[u8; 16], plain: &[u8], out: &mut [u8]) {
    assert!(plain.len() % 8 == 0 && plain.len() >= 16 && out.len() == plain.len() + 8);
    let aes = Aes128::new(kek);
    let n = plain.len() / 8;
    let mut a = KEY_WRAP_IV;
    out[8..].copy_from_slice(plain);
    for j in 0..6 {
        for i in 1..=n {
            let mut b = [0u8; 16];
            b[..8].copy_from_slice(&a);
            b[8..].copy_from_slice(&out[8 * i..][..8]);
            aes.encrypt_block(&mut b);
            let t = ((n * j + i) as u64).to_be_bytes();
            a.iter_mut().zip(&b[..8]).zip(t).for_each(|((a, b), t)| *a = b ^ t);
            out[8 * i..][..8].copy_from_slice(&b[8..]);
        }
    }
    out[..8].copy_from_slice(&a);
}

/// The pairwise transient key: KCK (MIC), KEK (key wrap) and TK (CCMP).
#[derive(Clone, Copy)]
struct Ptk {
    kck: [u8; 16],
    kek: [u8; 16],
    tk: [u8; 16],
}

fn ptk(pmk: &[u8; 32], aa: &[u8; 6], spa: &[u8; 6], anonce: &[u8; 32], snonce: &[u8; 32]) -> Ptk {
    let (mac_lo, mac_hi) = if aa < spa { (aa, spa) } else { (spa, aa) };
    let (nonce_lo, nonce_hi) = if anonce < snonce {
        (anonce, snonce)
    } else {
        (snonce, anonce)
    };
    let mut out = [0u8; 48];
    prf(
        pmk,
        b"Pairwise key expansion",
        &[mac_lo, mac_hi, nonce_lo, nonce_hi],
        &mut out,
    );
    let mut ptk = Ptk {
        kck: [0; 16],
        kek: [0; 16],
        tk: [0; 16],
    };
    ptk.kck.copy_from_slice(&out[..16]);
    ptk.kek.copy_from_slice(&out[16..32]);
    ptk.tk.copy_from_slice(&out[32..]);
    ptk
}

/// HMAC-SHA1-128 over an EAPOL frame whose MIC field is zero.
fn mic(kck: &[u8; 16], eapol: &[u8]) -> [u8; 16] {
    let digest = HmacSha1::mac(kck, eapol);
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest[..16]);
    out
}

/// What the runner should do next.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// Send this Ethernet frame.
    Send(Vec<u8, MAX_FRAME>),
    /// Install a station's pairwise CCMP key.
    InstallPairwise { station: [u8; 6], tk: [u8; 16] },
    /// Install the group CCMP key under `index`, for transmit.
    InstallGroup { index: u8, gtk: [u8; 16] },
}

/// Where a station is in the handshake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
enum Stage {
    /// Message 1 sent, waiting for message 2.
    WaitM2,
    /// Message 3 sent, waiting for message 4.
    WaitM4,
    /// Keys installed.
    Keyed,
}

#[derive(Clone)]
struct Station {
    mac: [u8; 6],
    stage: Stage,
    replay: u64,
    anonce: [u8; 32],
    ptk: Option<Ptk>,
    sends: u8,
    deadline: Instant,
}

/// The network the authenticator serves.
pub(crate) struct Network {
    pub pmk: [u8; 32],
    pub ap_mac: [u8; 6],
    /// Seeds the nonces and the group key; must be secret and different on
    /// every start (from a hardware RNG).
    pub seed: [u8; 32],
}

/// The authenticator: per-station handshake state for one access point.
pub(crate) struct Authenticator {
    net: Network,
    gtk: [u8; 16],
    counter: u64,
    /// The group key goes in when the first station associates, once the
    /// access point is surely up: starting it wipes keys installed before.
    group_installed: bool,
    stations: [Option<Station>; MAX_STATIONS],
}

const GTK_INDEX: u8 = 1;

impl Authenticator {
    /// Starts serving `net`.
    pub fn new(net: Network) -> Self {
        let mut gtk = [0u8; 16];
        prf(&net.seed, b"Group key expansion", &[&net.ap_mac, b"gtk"], &mut gtk);
        Self {
            net,
            gtk,
            counter: 0,
            group_installed: false,
            stations: [const { None }; MAX_STATIONS],
        }
    }

    fn nonce(&mut self, station: &[u8; 6]) -> [u8; 32] {
        self.counter += 1;
        let mut nonce = [0u8; 32];
        prf(
            &self.net.seed,
            b"Init Counter",
            &[&self.net.ap_mac, station, &self.counter.to_le_bytes()],
            &mut nonce,
        );
        nonce
    }

    /// A station associated: start its handshake with message 1, after
    /// installing the group key if it is the first.
    pub fn associated(&mut self, mac: [u8; 6], now: Instant) -> Vec<Action, 2> {
        let mut actions = Vec::new();
        let Some(slot) = self
            .stations
            .iter()
            .position(|s| s.as_ref().is_some_and(|s| s.mac == mac))
            .or_else(|| self.stations.iter().position(Option::is_none))
        else {
            warn!("host auth: no room for {:02x}", Bytes(&mac));
            return actions;
        };
        if !self.group_installed {
            self.group_installed = true;
            let _ = actions.push(Action::InstallGroup {
                index: GTK_INDEX,
                gtk: self.gtk,
            });
        }
        let anonce = self.nonce(&mac);
        let replay = self.stations[slot].as_ref().map_or(1, |s| s.replay + 1);
        let station = Station {
            mac,
            stage: Stage::WaitM2,
            replay,
            anonce,
            ptk: None,
            sends: 1,
            deadline: now + RETRY_TIMEOUT,
        };
        let frame = self.message1(&station);
        self.stations[slot] = Some(station);
        let _ = actions.push(Action::Send(frame));
        actions
    }

    /// A station left.
    pub fn disassociated(&mut self, mac: &[u8; 6]) {
        for s in &mut self.stations {
            if s.as_ref().is_some_and(|s| &s.mac == mac) {
                *s = None;
            }
        }
    }

    /// When [`Self::timeout`] next has something to do.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.stations
            .iter()
            .flatten()
            .filter(|s| s.stage != Stage::Keyed)
            .map(|s| s.deadline)
            .min()
    }

    /// Resends unanswered messages, and gives up on stations that never
    /// answer.
    pub fn timeout(&mut self, now: Instant) -> Vec<Action, MAX_STATIONS> {
        let mut actions = Vec::new();
        for i in 0..MAX_STATIONS {
            let Some(s) = self.stations[i].clone() else { continue };
            if s.stage == Stage::Keyed || s.deadline > now {
                continue;
            }
            if s.sends >= MAX_SENDS {
                warn!("host auth: {:02x} never answered, dropping it", Bytes(&s.mac));
                self.stations[i] = None;
                continue;
            }
            let mut s = s;
            s.sends += 1;
            s.replay += 1;
            s.deadline = now + RETRY_TIMEOUT;
            let frame = match s.stage {
                Stage::WaitM2 => self.message1(&s),
                _ => self.message3(&s),
            };
            self.stations[i] = Some(s);
            let _ = actions.push(Action::Send(frame));
        }
        actions
    }

    /// An EAPOL frame arrived from `src` (`eapol` starts at the EAPOL
    /// header). Returns what to do about it.
    pub fn eapol(&mut self, src: [u8; 6], eapol: &[u8], now: Instant) -> Vec<Action, 2> {
        let mut actions = Vec::new();
        let Some(i) = self
            .stations
            .iter()
            .position(|s| s.as_ref().is_some_and(|s| s.mac == src))
        else {
            debug!("host auth: EAPOL from unknown station {:02x}", Bytes(&src));
            return actions;
        };
        let Some(key) = KeyFrame::parse(eapol) else {
            debug!("host auth: not an EAPOL-Key frame");
            return actions;
        };
        let mut s = self.stations[i].clone().unwrap();
        if key.replay != s.replay || key.info & KI_REQUEST != 0 {
            debug!("host auth: stale or unexpected frame from {:02x}", Bytes(&src));
            return actions;
        }
        match s.stage {
            Stage::WaitM2 if key.info & (KI_MIC | KI_SECURE) == KI_MIC => {
                let ptk = ptk(&self.net.pmk, &self.net.ap_mac, &s.mac, &s.anonce, &key.nonce);
                if !key.mic_ok(eapol, &ptk.kck) {
                    warn!(
                        "host auth: bad MIC in message 2 from {:02x} (wrong passphrase?)",
                        Bytes(&src)
                    );
                    return actions;
                }
                s.ptk = Some(ptk);
                s.stage = Stage::WaitM4;
                s.replay += 1;
                s.sends = 1;
                s.deadline = now + RETRY_TIMEOUT;
                let _ = actions.push(Action::Send(self.message3(&s)));
            }
            Stage::WaitM4 if key.info & (KI_MIC | KI_SECURE) == (KI_MIC | KI_SECURE) => {
                let ptk = s.ptk.expect("set with message 2");
                if !key.mic_ok(eapol, &ptk.kck) {
                    warn!("host auth: bad MIC in message 4 from {:02x}", Bytes(&src));
                    return actions;
                }
                s.stage = Stage::Keyed;
                let _ = actions.push(Action::InstallPairwise {
                    station: s.mac,
                    tk: ptk.tk,
                });
                info!("host auth: {:02x} keyed", Bytes(&s.mac));
            }
            _ => debug!("host auth: unexpected frame from {:02x} in {:?}", Bytes(&src), s.stage),
        }
        self.stations[i] = Some(s);
        actions
    }

    fn message1(&self, s: &Station) -> Vec<u8, MAX_FRAME> {
        let info = KI_VERSION_HMAC_SHA1_AES | KI_PAIRWISE | KI_ACK;
        self.key_frame(s, info, &s.anonce, &[], None)
    }

    fn message3(&self, s: &Station) -> Vec<u8, MAX_FRAME> {
        let ptk = s.ptk.expect("message 3 follows message 2");
        // Key data: our RSN element and the GTK in a KDE, padded to a
        // multiple of 8 (0xdd then zeros) and wrapped with the KEK.
        let mut plain: Vec<u8, 64> = Vec::new();
        let _ = plain.extend_from_slice(&RSN_ELEMENT);
        let _ = plain.extend_from_slice(&[0xDD, 22, 0x00, 0x0F, 0xAC, 1, GTK_INDEX & 3, 0]);
        let _ = plain.extend_from_slice(&self.gtk);
        if plain.len() % 8 != 0 {
            let _ = plain.push(0xDD);
        }
        while plain.len() % 8 != 0 {
            let _ = plain.push(0);
        }
        let mut wrapped = [0u8; 72];
        let wrapped_len = plain.len() + 8;
        key_wrap(&ptk.kek, &plain, &mut wrapped[..wrapped_len]);
        let info =
            KI_VERSION_HMAC_SHA1_AES | KI_PAIRWISE | KI_INSTALL | KI_ACK | KI_MIC | KI_SECURE | KI_ENCRYPTED_DATA;
        self.key_frame(s, info, &s.anonce, &wrapped[..wrapped_len], Some(&ptk.kck))
    }

    fn key_frame(
        &self,
        s: &Station,
        info: u16,
        nonce: &[u8; 32],
        data: &[u8],
        kck: Option<&[u8; 16]>,
    ) -> Vec<u8, MAX_FRAME> {
        let mut f: Vec<u8, MAX_FRAME> = Vec::new();
        let _ = f.extend_from_slice(&s.mac);
        let _ = f.extend_from_slice(&self.net.ap_mac);
        let _ = f.extend_from_slice(&ETHER_TYPE_EAPOL.to_be_bytes());
        let body_len = (KEY_FRAME_FIXED - EAPOL_HEADER + data.len()) as u16;
        let _ = f.extend_from_slice(&[EAPOL_VERSION, EAPOL_TYPE_KEY]);
        let _ = f.extend_from_slice(&body_len.to_be_bytes());
        let _ = f.push(DESCRIPTOR_RSN);
        let _ = f.extend_from_slice(&info.to_be_bytes());
        let _ = f.extend_from_slice(&16u16.to_be_bytes()); // CCMP key length
        let _ = f.extend_from_slice(&s.replay.to_be_bytes());
        let _ = f.extend_from_slice(nonce);
        let _ = f.extend_from_slice(&[0; 16 + 8 + 8]); // IV, RSC, reserved
        let _ = f.extend_from_slice(&[0; 16]); // MIC, filled below
        let _ = f.extend_from_slice(&(data.len() as u16).to_be_bytes());
        let _ = f.extend_from_slice(data);
        if let Some(kck) = kck {
            let m = mic(kck, &f[ETH_HEADER..]);
            f[ETH_HEADER + OFF_MIC..][..16].copy_from_slice(&m);
        }
        f
    }
}

/// The fields of an EAPOL-Key frame the authenticator checks.
struct KeyFrame {
    info: u16,
    replay: u64,
    nonce: [u8; 32],
    mic: [u8; 16],
}

impl KeyFrame {
    fn parse(eapol: &[u8]) -> Option<Self> {
        if eapol.len() < KEY_FRAME_FIXED || eapol[1] != EAPOL_TYPE_KEY || eapol[EAPOL_HEADER] != DESCRIPTOR_RSN {
            return None;
        }
        let data_len = u16::from_be_bytes([eapol[OFF_DATA_LEN], eapol[OFF_DATA_LEN + 1]]) as usize;
        if eapol.len() < KEY_FRAME_FIXED + data_len {
            return None;
        }
        Some(Self {
            info: u16::from_be_bytes([eapol[OFF_KEY_INFO], eapol[OFF_KEY_INFO + 1]]),
            replay: u64::from_be_bytes(eapol[OFF_REPLAY..][..8].try_into().unwrap()),
            nonce: eapol[OFF_NONCE..][..32].try_into().unwrap(),
            mic: eapol[OFF_MIC..][..16].try_into().unwrap(),
        })
    }

    /// Checks the MIC over the frame as received (to the end of its key
    /// data), with the MIC field zeroed.
    fn mic_ok(&self, eapol: &[u8], kck: &[u8; 16]) -> bool {
        let body_len = u16::from_be_bytes([eapol[2], eapol[3]]) as usize;
        let Some(frame) = eapol.get(..EAPOL_HEADER + body_len) else {
            return false;
        };
        let mut copy: Vec<u8, 512> = Vec::new();
        if copy.extend_from_slice(frame).is_err() {
            return false;
        }
        copy[OFF_MIC..][..16].fill(0);
        // Compares the truncated tag in constant time.
        let mut mac = HmacSha1::new(kck);
        mac.update(&copy);
        mac.verify(&self.mic).is_ok()
    }
}

/// Whether an Ethernet frame is EAPOL, and if so its source and EAPOL part.
pub(crate) fn as_eapol(frame: &[u8]) -> Option<([u8; 6], &[u8])> {
    if frame.len() < ETH_HEADER || u16::from_be_bytes([frame[12], frame[13]]) != ETHER_TYPE_EAPOL {
        return None;
    }
    Some((frame[6..12].try_into().unwrap(), &frame[ETH_HEADER..]))
}

#[cfg(test)]
mod tests {
    // Software drivers for embassy-crypto.
    use embassy_crypto_rand as _;
    use embassy_crypto_rustcrypto as _;

    use super::*;

    fn hex<const N: usize>(s: &str) -> [u8; N] {
        let mut out = [0u8; N];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap();
        }
        out
    }

    /// The station's side of the key wrap: RFC 3394 unwrap.
    fn key_unwrap(kek: &[u8; 16], wrapped: &[u8], out: &mut [u8]) {
        let aes = Aes128::new(kek);
        let n = out.len() / 8;
        let mut a: [u8; 8] = wrapped[..8].try_into().unwrap();
        out.copy_from_slice(&wrapped[8..]);
        for j in (0..6).rev() {
            for i in (1..=n).rev() {
                let t = ((n * j + i) as u64).to_be_bytes();
                let mut b = [0u8; 16];
                b[..8].iter_mut().zip(a).zip(t).for_each(|((b, a), t)| *b = a ^ t);
                b[8..].copy_from_slice(&out[8 * (i - 1)..][..8]);
                aes.decrypt_block(&mut b);
                a.copy_from_slice(&b[..8]);
                out[8 * (i - 1)..][..8].copy_from_slice(&b[8..]);
            }
        }
        assert_eq!(a, KEY_WRAP_IV, "key unwrap integrity check");
    }

    #[test]
    fn key_wrap_matches_rfc_3394_vector() {
        // RFC 3394 section 4.1: 128 bits of key data with a 128-bit KEK.
        let kek = hex::<16>("000102030405060708090a0b0c0d0e0f");
        let plain = hex::<16>("00112233445566778899aabbccddeeff");
        let mut wrapped = [0u8; 24];
        key_wrap(&kek, &plain, &mut wrapped);
        assert_eq!(wrapped, hex::<24>("1fa68b0a8112b447aef34bd8fb5a7b829d3e862371d2cfe5"));
        let mut back = [0u8; 16];
        key_unwrap(&kek, &wrapped, &mut back);
        assert_eq!(back, plain);
    }

    #[test]
    fn pmk_matches_ieee_802_11i_vector() {
        // IEEE 802.11i-2004 Annex H.4.1.
        assert_eq!(
            pmk("password", "IEEE"),
            hex::<32>("f42c6fc52df0ebef9ebb4b90b38a5f902e83fe1b135a70e23aed762e9710a12e")
        );
    }

    const AP: [u8; 6] = [0x98, 0xfe, 0x54, 0x8a, 0xb6, 0x7b];
    const STA: [u8; 6] = [0x9c, 0x04, 0xb6, 0xcd, 0x74, 0xbb];

    fn anonce() -> [u8; 32] {
        core::array::from_fn(|i| i as u8)
    }
    fn snonce() -> [u8; 32] {
        core::array::from_fn(|i| 32 + i as u8)
    }

    #[test]
    fn ptk_and_mic_match_reference() {
        // Reference values from Python's hashlib.pbkdf2_hmac and hmac, with
        // the PRF written out as in IEEE 802.11-2020 12.7.1.2.
        let pmk = pmk("ConnectAAWirelessDongle", "AAWirelessDongle");
        assert_eq!(
            pmk,
            hex::<32>("b8ed2ec848b23749254f59bb1f73db66a5aa5841c184c5577ebc117483e656f1")
        );
        let ptk = ptk(&pmk, &AP, &STA, &anonce(), &snonce());
        let all: [u8; 48] =
            hex("5c31601e41ba5f220a598a8ee8d9416a63c19ca5047ffa2003fa83a2d74cb39fc634a94a778eaa13d9fcf4b65a2ac5c0");
        assert_eq!(ptk.kck, all[..16]);
        assert_eq!(ptk.kek, all[16..32]);
        assert_eq!(ptk.tk, all[32..]);

        let mut frame: Vec<u8, 128> = Vec::new();
        frame
            .extend_from_slice(&hex::<17>("0203005f02010a00100000000000000001"))
            .unwrap();
        frame.extend_from_slice(&snonce()).unwrap();
        frame.extend_from_slice(&[0; 16 + 8 + 8 + 16 + 2]).unwrap();
        assert_eq!(mic(&ptk.kck, &frame), hex::<16>("a2bc2e56bd2cac7551b95f071ac04c96"));
    }

    /// A station's side of the handshake, enough to drive the authenticator.
    fn station_reply(pmk: &[u8; 32], from_ap: &[u8], info: u16, nonce: &[u8; 32]) -> Vec<u8, 256> {
        let replay = &from_ap[ETH_HEADER + OFF_REPLAY..][..8];
        let anonce: [u8; 32] = from_ap[ETH_HEADER + OFF_NONCE..][..32].try_into().unwrap();
        let snonce = snonce();
        let ptk = ptk(pmk, &AP, &STA, &anonce, &snonce);
        let data: &[u8] = if info & KI_SECURE == 0 { &RSN_ELEMENT } else { &[] };
        let mut f: Vec<u8, 256> = Vec::new();
        let body_len = (KEY_FRAME_FIXED - EAPOL_HEADER + data.len()) as u16;
        f.extend_from_slice(&[EAPOL_VERSION, EAPOL_TYPE_KEY]).unwrap();
        f.extend_from_slice(&body_len.to_be_bytes()).unwrap();
        f.push(DESCRIPTOR_RSN).unwrap();
        f.extend_from_slice(&info.to_be_bytes()).unwrap();
        f.extend_from_slice(&0u16.to_be_bytes()).unwrap();
        f.extend_from_slice(replay).unwrap();
        f.extend_from_slice(nonce).unwrap();
        f.extend_from_slice(&[0; 16 + 8 + 8 + 16]).unwrap();
        f.extend_from_slice(&(data.len() as u16).to_be_bytes()).unwrap();
        f.extend_from_slice(data).unwrap();
        let m = mic(&ptk.kck, &f);
        f[OFF_MIC..][..16].copy_from_slice(&m);
        f
    }

    #[test]
    fn full_handshake_installs_keys() {
        let pmk = pmk("ConnectAAWirelessDongle", "AAWirelessDongle");
        let mut auth = Authenticator::new(Network {
            pmk,
            ap_mac: AP,
            seed: [7; 32],
        });
        let t0 = Instant::from_secs(1);

        // The first association installs the group key, then sends message 1.
        let actions = auth.associated(STA, t0);
        let [Action::InstallGroup { index: 1, gtk }, Action::Send(m1)] = actions.as_slice() else {
            panic!("{actions:?}")
        };
        let gtk = *gtk;
        assert_eq!(&m1[..6], &STA);
        assert_eq!(u16::from_be_bytes([m1[12], m1[13]]), ETHER_TYPE_EAPOL);
        // Later ones don't install it again.
        assert_eq!(auth.associated(STA, t0).len(), 1);
        let actions = auth.associated(STA, t0);
        let [Action::Send(m1)] = actions.as_slice() else {
            panic!("{actions:?}")
        };
        assert_eq!(&m1[..6], &STA);
        assert_eq!(u16::from_be_bytes([m1[12], m1[13]]), ETHER_TYPE_EAPOL);

        let m2 = station_reply(&pmk, &m1, KI_VERSION_HMAC_SHA1_AES | KI_PAIRWISE | KI_MIC, &snonce());
        let actions = auth.eapol(STA, &m2, t0);
        let [Action::Send(m3)] = actions.as_slice() else {
            panic!("{actions:?}")
        };
        let info = u16::from_be_bytes([m3[ETH_HEADER + OFF_KEY_INFO], m3[ETH_HEADER + OFF_KEY_INFO + 1]]);
        assert_eq!(
            info & (KI_INSTALL | KI_SECURE | KI_ENCRYPTED_DATA),
            KI_INSTALL | KI_SECURE | KI_ENCRYPTED_DATA
        );

        // The station can unwrap the GTK with its KEK.
        let anonce: [u8; 32] = m3[ETH_HEADER + OFF_NONCE..][..32].try_into().unwrap();
        let p = ptk(&pmk, &AP, &STA, &anonce, &snonce());
        let len = u16::from_be_bytes([m3[ETH_HEADER + OFF_DATA_LEN], m3[ETH_HEADER + OFF_DATA_LEN + 1]]) as usize;
        let wrapped = &m3[ETH_HEADER + KEY_FRAME_FIXED..][..len];
        let mut plain = [0u8; 64];
        key_unwrap(&p.kek, wrapped, &mut plain[..len - 8]);
        assert_eq!(&plain[..22], &RSN_ELEMENT);
        assert_eq!(&plain[22 + 8..22 + 8 + 16], &gtk);

        let m4 = station_reply(
            &pmk,
            m3,
            KI_VERSION_HMAC_SHA1_AES | KI_PAIRWISE | KI_MIC | KI_SECURE,
            &[0; 32],
        );
        let actions = auth.eapol(STA, &m4, t0);
        assert_eq!(
            actions.as_slice(),
            &[Action::InstallPairwise { station: STA, tk: p.tk }]
        );
        assert_eq!(auth.next_deadline(), None);
    }

    #[test]
    fn wrong_passphrase_is_refused_and_retried() {
        let mut auth = Authenticator::new(Network {
            pmk: pmk("ConnectAAWirelessDongle", "AAWirelessDongle"),
            ap_mac: AP,
            seed: [7; 32],
        });
        let t0 = Instant::from_secs(1);
        let actions = auth.associated(STA, t0);
        let [_, Action::Send(m1)] = actions.as_slice() else {
            panic!("{actions:?}")
        };
        let wrong = pmk("not the passphrase", "AAWirelessDongle");
        let m2 = station_reply(&wrong, &m1, KI_VERSION_HMAC_SHA1_AES | KI_PAIRWISE | KI_MIC, &snonce());
        assert!(auth.eapol(STA, &m2, t0).is_empty());

        // Unanswered message 1 is resent, then the station is dropped.
        let mut t = t0;
        for _ in 1..MAX_SENDS {
            t += RETRY_TIMEOUT;
            assert_eq!(auth.timeout(t).len(), 1);
        }
        t += RETRY_TIMEOUT;
        assert!(auth.timeout(t).is_empty());
        assert_eq!(auth.next_deadline(), None);
    }
}
