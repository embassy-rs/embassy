//! Cipher-mode types shared by [`crate::aes`] and [`crate::saes`].
//!
//! Everything here is register-agnostic: the [`Cipher`] trait only describes a
//! mode (key, IV, `CHMOD` value, whether it has GCM/CCM phases, ...), and the
//! drivers turn that description into register writes.

/// AES error
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
// On CRYP-only chips nothing ever constructs these (the CRYP shell is
// infallible); the type is still named by the shared driver signatures.
#[cfg_attr(all(cryp, not(any(aes, saes))), allow(dead_code))]
pub enum Error {
    /// Invalid key size
    KeyError,
    /// Read error - unexpected output read during computation
    ReadError,
    /// Write error - unexpected input write during output phase
    WriteError,
    /// Invalid configuration
    ConfigError,
}

/// AES cipher direction
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Direction {
    /// Encryption mode
    Encrypt = 0,
    /// Decryption mode (MODE = 2)
    Decrypt = 2,
}

/// AES key size
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum KeySize {
    /// 128-bit key
    Bits128 = 0,
    /// 256-bit key
    Bits256 = 1,
}

/// This trait enables restriction of ciphers to specific key sizes.
pub trait CipherSized {}

/// This trait enables restriction of initialization vectors to sizes compatible with a cipher mode.
pub trait IVSized {}

/// This trait enables restriction of a header phase to authenticated ciphers only.
pub trait CipherAuthenticated<const TAG_SIZE: usize> {
    /// Defines the authentication tag size.
    const TAG_SIZE: usize = TAG_SIZE;
}

/// One whole blocking cipher operation, as the `embassy-crypto` drivers use it,
/// implemented by the AES, SAES and CRYP driver shells.
///
/// Only compiled with an `embassy-crypto-aes*` feature: without one, nothing
/// implements or uses it.
#[cfg(any(
    feature = "embassy-crypto-aes128-ecb",
    feature = "embassy-crypto-aes128-cbc",
    feature = "embassy-crypto-aes128-ctr",
    feature = "embassy-crypto-aes128-gcm",
    feature = "embassy-crypto-aes128-ccm",
    feature = "embassy-crypto-aes128-cmac",
    feature = "embassy-crypto-aes256-ecb",
    feature = "embassy-crypto-aes256-cbc",
    feature = "embassy-crypto-aes256-ctr",
    feature = "embassy-crypto-aes256-gcm",
    feature = "embassy-crypto-aes256-ccm",
    feature = "embassy-crypto-aes256-cmac",
))]
pub(crate) trait BlockingCipherOps<'c, C>
where
    C: Cipher<'c> + CipherSized + IVSized + 'c,
{
    /// Encrypts or decrypts `data` in place, after authenticating `aad`, which
    /// must be empty for the unauthenticated ciphers. Returns the full tag block
    /// of the authenticated ciphers.
    fn run(&mut self, cipher: &'c C, dir: Direction, aad: &[u8], data: &mut [u8]) -> Result<Option<[u8; 16]>, Error>;
}

/// AES block size in bytes (128 bits).
const AES_BLOCK_SIZE: usize = 16;

/// This trait encapsulates all cipher-specific behavior.
pub trait Cipher<'c> {
    /// Processing block size (always 16 bytes for AES).
    const BLOCK_SIZE: usize = AES_BLOCK_SIZE;

    /// Indicates whether the cipher requires the application to provide padding.
    const REQUIRES_PADDING: bool = false;

    /// Returns the symmetric key.
    fn key(&self) -> &[u8];

    /// Returns the initialization vector.
    fn iv(&self) -> &[u8];

    /// Returns the key size.
    fn key_size(&self) -> KeySize {
        match self.key().len() {
            16 => KeySize::Bits128,
            32 => KeySize::Bits256,
            _ => panic!("Invalid key size"),
        }
    }

    /// Returns the data type setting for this cipher mode.
    ///
    /// The drivers use NO_SWAP (0) consistently with big-endian byte
    /// conversion (`from_be_bytes`/`to_be_bytes`) for direct NIST test-vector
    /// compatibility.
    fn datatype(&self) -> u8 {
        0
    }

    /// Returns the raw `CHMOD` field value for this cipher mode.
    fn chmod_bits(&self) -> u8 {
        0 // ECB default
    }

    /// Indicates whether this cipher mode uses GCM/CCM phases (init, header, payload, final).
    fn uses_gcm_phases(&self) -> bool {
        false
    }

    /// Indicates whether this is CCM mode (which has different final phase handling).
    fn is_ccm_mode(&self) -> bool {
        false
    }

    /// CCM only: the encoded associated-data length that precedes the
    /// associated data in the first header block (NIST SP 800-38C A.2.2), and
    /// its size. Empty for other modes and when there is no associated data.
    fn ccm_aad_header(&self) -> ([u8; 10], usize) {
        ([0; 10], 0)
    }
}

/// AES-ECB Cipher Mode
pub struct AesEcb<'c, const KEY_SIZE: usize> {
    iv: &'c [u8; 0],
    key: &'c [u8; KEY_SIZE],
}

impl<'c, const KEY_SIZE: usize> AesEcb<'c, KEY_SIZE> {
    /// Constructs a new AES-ECB cipher for a cryptographic operation.
    pub fn new(key: &'c [u8; KEY_SIZE]) -> Self {
        Self { key, iv: &[0; 0] }
    }
}

impl<'c, const KEY_SIZE: usize> Cipher<'c> for AesEcb<'c, KEY_SIZE> {
    const REQUIRES_PADDING: bool = true;

    fn key(&self) -> &[u8] {
        self.key
    }

    fn iv(&self) -> &[u8] {
        self.iv
    }

    fn chmod_bits(&self) -> u8 {
        0
    }
}

impl<'c> CipherSized for AesEcb<'c, { 128 / 8 }> {}
#[cfg(not(aes_v1))]
impl<'c> CipherSized for AesEcb<'c, { 256 / 8 }> {}
// CRYP additionally takes 192-bit keys.
#[cfg(cryp)]
impl<'c> CipherSized for AesEcb<'c, { 192 / 8 }> {}
impl<'c, const KEY_SIZE: usize> IVSized for AesEcb<'c, KEY_SIZE> {}

/// AES-CBC Cipher Mode
pub struct AesCbc<'c, const KEY_SIZE: usize> {
    iv: &'c [u8; 16],
    key: &'c [u8; KEY_SIZE],
}

impl<'c, const KEY_SIZE: usize> AesCbc<'c, KEY_SIZE> {
    /// Constructs a new AES-CBC cipher for a cryptographic operation.
    pub fn new(key: &'c [u8; KEY_SIZE], iv: &'c [u8; 16]) -> Self {
        Self { key, iv }
    }
}

impl<'c, const KEY_SIZE: usize> Cipher<'c> for AesCbc<'c, KEY_SIZE> {
    const REQUIRES_PADDING: bool = true;

    fn key(&self) -> &[u8] {
        self.key
    }

    fn iv(&self) -> &[u8] {
        self.iv
    }

    fn chmod_bits(&self) -> u8 {
        1
    }
}

impl<'c> CipherSized for AesCbc<'c, { 128 / 8 }> {}
#[cfg(not(aes_v1))]
impl<'c> CipherSized for AesCbc<'c, { 256 / 8 }> {}
#[cfg(cryp)]
impl<'c> CipherSized for AesCbc<'c, { 192 / 8 }> {}
impl<'c, const KEY_SIZE: usize> IVSized for AesCbc<'c, KEY_SIZE> {}

/// AES-CTR Cipher Mode
pub struct AesCtr<'c, const KEY_SIZE: usize> {
    iv: &'c [u8; 16],
    key: &'c [u8; KEY_SIZE],
}

impl<'c, const KEY_SIZE: usize> AesCtr<'c, KEY_SIZE> {
    /// Constructs a new AES-CTR cipher for a cryptographic operation.
    pub fn new(key: &'c [u8; KEY_SIZE], iv: &'c [u8; 16]) -> Self {
        Self { key, iv }
    }
}

impl<'c, const KEY_SIZE: usize> Cipher<'c> for AesCtr<'c, KEY_SIZE> {
    const REQUIRES_PADDING: bool = false;

    fn key(&self) -> &[u8] {
        self.key
    }

    fn iv(&self) -> &[u8] {
        self.iv
    }

    fn chmod_bits(&self) -> u8 {
        2
    }
}

impl<'c> CipherSized for AesCtr<'c, { 128 / 8 }> {}
#[cfg(cryp)]
impl<'c> CipherSized for AesCtr<'c, { 192 / 8 }> {}
#[cfg(not(aes_v1))]
impl<'c> CipherSized for AesCtr<'c, { 256 / 8 }> {}
impl<'c, const KEY_SIZE: usize> IVSized for AesCtr<'c, KEY_SIZE> {}

// The authenticated modes need the GCM/CCM phases, which aes_v1 and cryp_v1
// lack; nothing else references the types on a chip with neither AES nor SAES.
#[cfg(all(not(aes_v1), any(aes, saes, cryp_v2, cryp_v3, cryp_v4)))]
mod authenticated {
    use super::*;

    /// AES-GCM Cipher Mode
    pub struct AesGcm<'c, const KEY_SIZE: usize> {
        key: &'c [u8; KEY_SIZE],
        iv: [u8; 16],
    }

    impl<'c, const KEY_SIZE: usize> AesGcm<'c, KEY_SIZE> {
        /// Constructs a new AES-GCM cipher for a cryptographic operation.
        /// The IV should be 12 bytes long (96 bits).
        pub fn new(key: &'c [u8; KEY_SIZE], iv: &'c [u8; 12]) -> Self {
            let mut iv_full = [0u8; 16];
            iv_full[..12].copy_from_slice(iv);
            iv_full[15] = 2; // Initial counter value
            Self { key, iv: iv_full }
        }
    }

    impl<'c, const KEY_SIZE: usize> Cipher<'c> for AesGcm<'c, KEY_SIZE> {
        const REQUIRES_PADDING: bool = false;

        fn key(&self) -> &[u8] {
            self.key
        }

        fn iv(&self) -> &[u8] {
            &self.iv
        }

        fn chmod_bits(&self) -> u8 {
            3
        }

        fn uses_gcm_phases(&self) -> bool {
            true
        }
    }

    impl<'c> CipherSized for AesGcm<'c, { 128 / 8 }> {}
    impl<'c> CipherSized for AesGcm<'c, { 256 / 8 }> {}
    #[cfg(cryp)]
    impl<'c> CipherSized for AesGcm<'c, { 192 / 8 }> {}
    impl<'c, const KEY_SIZE: usize> IVSized for AesGcm<'c, KEY_SIZE> {}
    impl<'c, const KEY_SIZE: usize> CipherAuthenticated<16> for AesGcm<'c, KEY_SIZE> {}

    /// AES-GMAC Cipher Mode (Galois Message Authentication Code)
    ///
    /// GMAC provides message authentication without encryption. The data remains
    /// in plaintext but any tampering is detected via the authentication tag.
    pub struct AesGmac<'c, const KEY_SIZE: usize> {
        key: &'c [u8; KEY_SIZE],
        iv: [u8; 16],
    }

    impl<'c, const KEY_SIZE: usize> AesGmac<'c, KEY_SIZE> {
        /// Constructs a new AES-GMAC cipher for message authentication.
        /// The IV should be 12 bytes long (96 bits) and unique per message.
        pub fn new(key: &'c [u8; KEY_SIZE], iv: &'c [u8; 12]) -> Self {
            let mut iv_full = [0u8; 16];
            iv_full[..12].copy_from_slice(iv);
            iv_full[15] = 2; // Initial counter value (same as GCM)
            Self { key, iv: iv_full }
        }
    }

    impl<'c, const KEY_SIZE: usize> Cipher<'c> for AesGmac<'c, KEY_SIZE> {
        const REQUIRES_PADDING: bool = false;

        fn key(&self) -> &[u8] {
            self.key
        }

        fn iv(&self) -> &[u8] {
            &self.iv
        }

        fn chmod_bits(&self) -> u8 {
            // GMAC uses the same hardware mode as GCM.
            3
        }

        fn uses_gcm_phases(&self) -> bool {
            true
        }
    }

    impl<'c> CipherSized for AesGmac<'c, { 128 / 8 }> {}
    impl<'c> CipherSized for AesGmac<'c, { 256 / 8 }> {}
    #[cfg(cryp)]
    impl<'c> CipherSized for AesGmac<'c, { 192 / 8 }> {}
    impl<'c, const KEY_SIZE: usize> IVSized for AesGmac<'c, KEY_SIZE> {}
    impl<'c, const KEY_SIZE: usize> CipherAuthenticated<16> for AesGmac<'c, KEY_SIZE> {}

    /// AES-CCM Cipher Mode (Counter with CBC-MAC)
    pub struct AesCcm<'c, const KEY_SIZE: usize, const IV_SIZE: usize, const TAG_SIZE: usize> {
        key: &'c [u8; KEY_SIZE],
        iv: [u8; 16],
        aad_len: usize,
    }

    impl<'c, const KEY_SIZE: usize, const IV_SIZE: usize, const TAG_SIZE: usize> AesCcm<'c, KEY_SIZE, IV_SIZE, TAG_SIZE> {
        /// Constructs a new AES-CCM cipher for a cryptographic operation.
        /// - `key`: The encryption key (16 or 32 bytes)
        /// - `iv`: The nonce/IV (7-13 bytes)
        /// - `aad_len`: Length of additional authenticated data (known in advance)
        /// - `payload_len`: Length of payload data (known in advance)
        pub fn new(key: &'c [u8; KEY_SIZE], iv: &'c [u8; IV_SIZE], aad_len: usize, payload_len: usize) -> Self {
            Self {
                key,
                iv: build_ccm_iv(iv, TAG_SIZE, aad_len, payload_len),
                aad_len,
            }
        }

        /// View the precomputed state as a type-erased [`CcmOp`].
        fn op(&self) -> CcmOp<'c> {
            CcmOp {
                key: self.key,
                iv: self.iv,
                aad_len: self.aad_len,
            }
        }
    }

    /// Format the B0 block for CCM, shared by [`AesCcm::new`] and the
    /// type-erased [`CcmOp`] constructor.
    fn build_ccm_iv(iv: &[u8], tag_size: usize, aad_len: usize, payload_len: usize) -> [u8; 16] {
        let mut iv_full = [0u8; 16];
        let l = 15 - iv.len(); // size of the length field
        iv_full[0] = ((l - 1) as u8) | ((((tag_size - 2) / 2) as u8) << 3);
        if aad_len > 0 {
            iv_full[0] |= 0x40; // Adata flag
        }
        iv_full[1..1 + iv.len()].copy_from_slice(iv);

        let payload_bytes = (payload_len as u64).to_be_bytes();
        let offset = 16 - l;
        iv_full[offset..].copy_from_slice(&payload_bytes[8 - l..]);

        iv_full
    }

    /// Type-erased AES-CCM operation.
    pub(crate) struct CcmOp<'c> {
        key: &'c [u8],
        iv: [u8; 16],
        aad_len: usize,
    }

    impl<'c> CcmOp<'c> {
        /// Constructs a type-erased CCM operation, validating the nonce and tag
        /// sizes at runtime (the const-generic [`AesCcm`] validates them at
        /// compile time instead).
        #[allow(dead_code)] // Only used by the optional `embassy-crypto` driver (`crypto_driver.rs`).
        pub(crate) fn new(key: &'c [u8], iv: &[u8], tag_size: usize, aad_len: usize, payload_len: usize) -> Self {
            assert!((7..=13).contains(&iv.len()), "CCM IV must be 7-13 bytes");
            assert!(
                tag_size >= 4 && tag_size <= 16 && tag_size % 2 == 0,
                "CCM tag must be 4-16 bytes and even"
            );
            Self {
                key,
                iv: build_ccm_iv(iv, tag_size, aad_len, payload_len),
                aad_len,
            }
        }
    }

    impl<'c> Cipher<'c> for CcmOp<'c> {
        const REQUIRES_PADDING: bool = false;

        fn key(&self) -> &[u8] {
            self.key
        }

        fn iv(&self) -> &[u8] {
            &self.iv
        }

        fn chmod_bits(&self) -> u8 {
            4
        }

        fn uses_gcm_phases(&self) -> bool {
            true
        }

        fn is_ccm_mode(&self) -> bool {
            true
        }

        fn ccm_aad_header(&self) -> ([u8; 10], usize) {
            let mut header = [0u8; 10];
            let len = if self.aad_len == 0 {
                0
            } else if self.aad_len < (1 << 16) - (1 << 8) {
                header[..2].copy_from_slice(&(self.aad_len as u16).to_be_bytes());
                2
            } else if (self.aad_len as u64) < (1u64 << 32) {
                header[..2].copy_from_slice(&[0xff, 0xfe]);
                header[2..6].copy_from_slice(&(self.aad_len as u32).to_be_bytes());
                6
            } else {
                header[..2].copy_from_slice(&[0xff, 0xff]);
                header[2..10].copy_from_slice(&(self.aad_len as u64).to_be_bytes());
                10
            };
            (header, len)
        }
    }

    impl<'c> CipherSized for CcmOp<'c> {}
    impl<'c> IVSized for CcmOp<'c> {}
    // `finish` always returns the full 16-byte block; the const parameter only
    // exists so the type system can size the return value and the driver
    // truncates it to the runtime tag length.
    impl<'c> CipherAuthenticated<16> for CcmOp<'c> {}

    /// `Cipher` implementation for [`AesCcm`], forwarding to the shared
    /// type-erased [`CcmOp`] implementation so the hardware logic exists only
    /// once.
    impl<'c, const KEY_SIZE: usize, const IV_SIZE: usize, const TAG_SIZE: usize> Cipher<'c>
        for AesCcm<'c, KEY_SIZE, IV_SIZE, TAG_SIZE>
    {
        const REQUIRES_PADDING: bool = false;

        fn key(&self) -> &[u8] {
            // Direct field access: the returned slice borrows `self`, so this
            // cannot forward through a temporary `CcmOp`.
            self.key
        }

        fn iv(&self) -> &[u8] {
            &self.iv
        }

        fn chmod_bits(&self) -> u8 {
            self.op().chmod_bits()
        }

        fn uses_gcm_phases(&self) -> bool {
            self.op().uses_gcm_phases()
        }

        fn is_ccm_mode(&self) -> bool {
            self.op().is_ccm_mode()
        }

        fn ccm_aad_header(&self) -> ([u8; 10], usize) {
            self.op().ccm_aad_header()
        }
    }

    impl<'c, const IV_SIZE: usize, const TAG_SIZE: usize> CipherSized for AesCcm<'c, { 128 / 8 }, IV_SIZE, TAG_SIZE> {}
    impl<'c, const IV_SIZE: usize, const TAG_SIZE: usize> CipherSized for AesCcm<'c, { 256 / 8 }, IV_SIZE, TAG_SIZE> {}
    #[cfg(cryp)]
    impl<'c, const IV_SIZE: usize, const TAG_SIZE: usize> CipherSized for AesCcm<'c, { 192 / 8 }, IV_SIZE, TAG_SIZE> {}
    impl<'c, const KEY_SIZE: usize, const IV_SIZE: usize, const TAG_SIZE: usize> IVSized
        for AesCcm<'c, KEY_SIZE, IV_SIZE, TAG_SIZE>
    {
    }
    impl<'c, const KEY_SIZE: usize, const IV_SIZE: usize, const TAG_SIZE: usize> CipherAuthenticated<TAG_SIZE>
        for AesCcm<'c, KEY_SIZE, IV_SIZE, TAG_SIZE>
    {
    }
}

// Nothing uses the authenticated cipher types on a cryp_v1-only chip (the
// peripheral has no GCM/CCM phases); keep the re-export for the AES/SAES and
// cryp_v2+ users.
#[cfg(not(any(aes_v1, cryp_v1)))]
pub use authenticated::*;

/// The state of an AES or SAES cipher operation.
///
/// The state lives here, not in the peripheral: each call loads it into the
/// peripheral and saves it back, and the peripheral is disabled between calls.
/// Operations can therefore be interleaved on one driver, and the chip can
/// enter Stop between calls.
///
/// Only the AES/SAES shells use this; CRYP has its own context type.
#[cfg(any(aes, saes))]
#[derive(Clone)]
pub struct Context<'c, C: Cipher<'c>> {
    pub(crate) cipher: &'c C,
    pub(crate) dir: Direction,
    /// Whether the peripheral was set up for this operation: the saved
    /// registers below hold its state.
    pub(crate) started: bool,
    /// Whether the associated data is complete.
    pub(crate) header_processed: bool,
    /// Length of the associated data fed to the peripheral so far.
    #[cfg(not(aes_v1))]
    pub(crate) header_len: u64,
    /// Length of the payload processed so far.
    pub(crate) payload_len: u64,
    /// Associated data held back until it fills a block.
    #[cfg(not(aes_v1))]
    pub(crate) aad_buffer: [u8; 16],
    pub(crate) aad_buffer_len: usize,
    /// Saved `CR`, with `EN` cleared.
    pub(crate) cr: u32,
    /// Saved `IVR0..3`.
    pub(crate) iv: [u32; 4],
    /// Saved `SUSPR0..7` (GCM/CCM).
    #[cfg(not(aes_v1))]
    pub(crate) suspr: [u32; 8],
}

#[cfg(any(aes, saes))]
impl<'c, C: Cipher<'c>> Context<'c, C> {
    pub(crate) fn new(cipher: &'c C, dir: Direction) -> Self {
        Self {
            cipher,
            dir,
            started: false,
            header_processed: false,
            #[cfg(not(aes_v1))]
            header_len: 0,
            payload_len: 0,
            #[cfg(not(aes_v1))]
            aad_buffer: [0; 16],
            aad_buffer_len: 0,
            cr: 0,
            iv: [0; 4],
            #[cfg(not(aes_v1))]
            suspr: [0; 8],
        }
    }

    /// Checks the associated data can still be added.
    #[cfg(not(aes_v1))]
    pub(crate) fn check_aad(&self, aad: &[u8]) -> Result<(), Error> {
        if self.header_processed && !aad.is_empty() {
            return Err(Error::ConfigError);
        }
        Ok(())
    }

    /// Queues associated data, and returns whether a header block is ready
    /// for the peripheral: whether the call needs the hardware at all.
    #[cfg(not(aes_v1))]
    pub(crate) fn queue_aad(&mut self, aad: &[u8], last: bool) -> bool {
        // CCM's first header block starts with the encoded associated-data length.
        if !self.header_processed && self.header_len == 0 && self.aad_buffer_len == 0 {
            let (header, len) = self.cipher.ccm_aad_header();
            self.aad_buffer[..len].copy_from_slice(&header[..len]);
            self.aad_buffer_len = len;
        }
        let pending = self.aad_buffer_len + aad.len();
        pending >= 16 || (last && pending > 0)
    }

    /// Takes the next header block to feed out of the buffered and the new
    /// associated data, zero-padding the last one. `aad` is advanced past what
    /// was taken; what is left of a partial block is buffered.
    #[cfg(not(aes_v1))]
    pub(crate) fn next_aad_block(&mut self, aad: &mut &[u8], last: bool) -> Option<[u8; 16]> {
        let n = core::cmp::min(16 - self.aad_buffer_len, aad.len());
        self.aad_buffer[self.aad_buffer_len..self.aad_buffer_len + n].copy_from_slice(&aad[..n]);
        self.aad_buffer_len += n;
        *aad = &aad[n..];
        if self.aad_buffer_len == 16 || (last && self.aad_buffer_len > 0) {
            let mut block = [0; 16];
            block[..self.aad_buffer_len].copy_from_slice(&self.aad_buffer[..self.aad_buffer_len]);
            self.header_len += self.aad_buffer_len as u64;
            self.aad_buffer_len = 0;
            Some(block)
        } else {
            None
        }
    }

    /// Checks a payload chunk, before it goes to the peripheral.
    pub(crate) fn check_payload(&self, len: usize, last: bool) -> Result<(), Error> {
        // Associated data is complete only once given with `last`.
        if self.aad_buffer_len > 0 && !self.header_processed {
            return Err(Error::ConfigError);
        }
        // Intermediate chunks must be whole blocks, and ECB/CBC can't do a partial one.
        if len % C::BLOCK_SIZE != 0 && (!last || C::REQUIRES_PADDING) {
            return Err(Error::ConfigError);
        }
        Ok(())
    }
}

/// Copies `input` to the start of `output`, for the drivers to process it there
/// in place. Fails if `output` is too short.
#[cfg(any(aes, saes))]
pub(crate) fn copy_input<'a>(input: &[u8], output: &'a mut [u8]) -> Result<&'a mut [u8], Error> {
    let data = output.get_mut(..input.len()).ok_or(Error::ConfigError)?;
    data.copy_from_slice(input);
    Ok(data)
}
