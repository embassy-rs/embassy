//! `embassy-crypto` AES drivers, one per `embassy-crypto-aes*` feature, served
//! by the AES peripheral or, with the `embassy-crypto-saes` feature, by the
//! SAES one, or by the CRYP one.
//!
//! All three peripherals run a whole operation in one call through
//! [`crate::crypto::BlockingCipherOps`], so the drivers are written once
//! against whichever of them is selected. Features for what the selected
//! peripheral cannot do (the 256-bit key size on `aes_v1`, the authenticated
//! modes on `aes_v1` and `cryp_v1`, CTR and the authenticated modes on
//! `saes_v1b`) are compile errors (`require_crypto_feature!` in `lib.rs`).

#[cfg(any(
    feature = "embassy-crypto-aes128-gcm",
    feature = "embassy-crypto-aes256-gcm",
    feature = "embassy-crypto-aes128-ccm",
    feature = "embassy-crypto-aes256-ccm"
))]
#[cfg(not(any(cryp_v1, aes_v1, all(feature = "embassy-crypto-saes", saes_v1b))))]
use embassy_crypto::Error as CryptoError;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::{MappedMutexGuard, Mutex, MutexGuard};

#[cfg(any(
    feature = "embassy-crypto-aes128-cbc",
    all(feature = "embassy-crypto-aes256-cbc", not(aes_v1))
))]
use crate::crypto::AesCbc;
#[cfg(all(
    not(all(feature = "embassy-crypto-saes", saes_v1b)),
    any(
        feature = "embassy-crypto-aes128-ctr",
        all(feature = "embassy-crypto-aes256-ctr", not(aes_v1))
    )
))]
use crate::crypto::AesCtr;
#[cfg(any(
    feature = "embassy-crypto-aes128-ecb",
    feature = "embassy-crypto-aes128-cmac",
    all(
        any(feature = "embassy-crypto-aes256-ecb", feature = "embassy-crypto-aes256-cmac"),
        not(aes_v1)
    )
))]
use crate::crypto::AesEcb;
#[cfg(all(
    not(any(cryp_v1, aes_v1, all(feature = "embassy-crypto-saes", saes_v1b))),
    any(feature = "embassy-crypto-aes128-gcm", feature = "embassy-crypto-aes256-gcm")
))]
use crate::crypto::AesGcm;
#[cfg(all(
    not(any(cryp_v1, aes_v1, all(feature = "embassy-crypto-saes", saes_v1b))),
    any(
        feature = "embassy-crypto-aes128-gcm",
        feature = "embassy-crypto-aes256-gcm",
        feature = "embassy-crypto-aes128-ccm",
        feature = "embassy-crypto-aes256-ccm"
    )
))]
use crate::crypto::CcmOp;
#[cfg(all(
    not(any(cryp_v1, aes_v1, all(feature = "embassy-crypto-saes", saes_v1b))),
    any(
        feature = "embassy-crypto-aes128-gcm",
        feature = "embassy-crypto-aes256-gcm",
        feature = "embassy-crypto-aes128-ccm",
        feature = "embassy-crypto-aes256-ccm"
    )
))]
use crate::crypto::CipherAuthenticated;
use crate::crypto::{BlockingCipherOps, Cipher, CipherSized, Direction, IVSized};
#[cfg(any(cryp, aes_v3a, aes_v3b, feature = "embassy-crypto-saes"))]
use crate::mode::Blocking;

// Exactly one backend is compiled per chip: CRYP where the chip has it, else
// the AES peripheral, or the SAES one when `embassy-crypto-saes` is selected.
#[cfg(cryp)]
type Inst = crate::peripherals::CRYP;
#[cfg(all(not(cryp), feature = "embassy-crypto-saes"))]
type Inst = crate::peripherals::SAES;
#[cfg(all(not(cryp), not(feature = "embassy-crypto-saes"), peri_aes))]
type Inst = crate::peripherals::AES;
// STM32WB names the instances AES1 and AES2. CPU2 (the wireless stack) can lock
// AES2 for itself, so AES1 is used where the chip has it.
#[cfg(all(not(cryp), not(feature = "embassy-crypto-saes"), peri_aes1))]
type Inst = crate::peripherals::AES1;
#[cfg(all(not(cryp), not(feature = "embassy-crypto-saes"), peri_aes2, not(peri_aes1)))]
type Inst = crate::peripherals::AES2;

#[cfg(cryp)]
type Hw = crate::cryp::Cryp<'static, Inst, Blocking>;
#[cfg(all(not(cryp), feature = "embassy-crypto-saes"))]
type Hw = crate::saes::Saes<'static, Inst, Blocking>;
#[cfg(all(not(cryp), not(feature = "embassy-crypto-saes"), any(aes_v1, aes_v2, aes_f7)))]
type Hw = crate::aes::Aes<'static, Inst>;
#[cfg(all(not(cryp), not(feature = "embassy-crypto-saes"), any(aes_v3a, aes_v3b)))]
type Hw = crate::aes::Aes<'static, Inst, Blocking>;

static DRIVER: Mutex<CriticalSectionRawMutex, Option<Hw>> = Mutex::new(None);

/// Takes the peripheral, creating the driver on first use.
fn lock() -> MappedMutexGuard<'static, CriticalSectionRawMutex, Hw> {
    // The SAES fetches random numbers from the RNG whenever it is reset.
    #[cfg(all(feature = "embassy-crypto-saes", feature = "embassy-crypto-rng"))]
    crate::rng::driver::ensure_running();
    let driver = DRIVER.try_lock().expect("the crypto peripheral is in use");
    MutexGuard::map(driver, |d| {
        d.get_or_insert_with(|| {
            let peri = unsafe { Inst::steal() };
            #[cfg(any(cryp, aes_v3a, aes_v3b, feature = "embassy-crypto-saes"))]
            return Hw::new_inner(peri);
            #[cfg(not(any(cryp, aes_v3a, aes_v3b, feature = "embassy-crypto-saes")))]
            return Hw::new_blocking(peri);
        })
    })
}

#[cfg(any(
    feature = "embassy-crypto-aes128-gcm",
    feature = "embassy-crypto-aes256-gcm",
    feature = "embassy-crypto-aes128-ccm",
    feature = "embassy-crypto-aes256-ccm"
))]
#[cfg(not(any(cryp_v1, aes_v1, all(feature = "embassy-crypto-saes", saes_v1b))))]
fn map_error(error: crate::crypto::Error) -> CryptoError {
    match error {
        crate::crypto::Error::KeyError => CryptoError::InvalidKey,
        crate::crypto::Error::ConfigError => CryptoError::InvalidInput,
        crate::crypto::Error::ReadError | crate::crypto::Error::WriteError => CryptoError::HardwareError,
    }
}

/// Runs whole blocks in place: the length is a multiple of 16, as the
/// `embassy-crypto` block-cipher operations guarantee.
fn run_blocks<'c, H, C>(hw: &mut H, cipher: &'c C, direction: Direction, data: &mut [u8])
where
    H: BlockingCipherOps<'c, C>,
    C: Cipher<'c> + CipherSized + IVSized,
{
    hw.run(cipher, direction, &[], data).unwrap();
}

#[cfg(any(
    feature = "embassy-crypto-aes128-gcm",
    feature = "embassy-crypto-aes256-gcm",
    feature = "embassy-crypto-aes128-ccm",
    feature = "embassy-crypto-aes256-ccm"
))]
#[cfg(not(any(cryp_v1, aes_v1, all(feature = "embassy-crypto-saes", saes_v1b))))]
fn run_authenticated<'c, H, C>(
    hw: &mut H,
    cipher: &'c C,
    direction: Direction,
    aad: &[u8],
    data: &mut [u8],
    tag: Option<&[u8]>,
    tag_output: Option<&mut [u8]>,
) -> Result<(), CryptoError>
where
    H: BlockingCipherOps<'c, C>,
    C: Cipher<'c> + CipherSized + IVSized + CipherAuthenticated<16>,
{
    let result = hw
        .run(cipher, direction, aad, data)
        .map_err(map_error)?
        .ok_or(CryptoError::HardwareError)?;
    if let Some(tag) = tag {
        if tag.len() > result.len() {
            return Err(CryptoError::InvalidInput);
        }
        let mut difference = 0u8;
        for i in 0..tag.len() {
            difference |= result[i] ^ tag[i];
        }
        if difference != 0 {
            return Err(CryptoError::InvalidSignature);
        }
    } else if let Some(tag_output) = tag_output {
        if tag_output.len() > result.len() {
            return Err(CryptoError::InvalidInput);
        }
        tag_output.copy_from_slice(&result[..tag_output.len()]);
    }
    Ok(())
}

#[cfg(any(feature = "embassy-crypto-aes128-gcm", feature = "embassy-crypto-aes256-gcm"))]
#[cfg(not(any(cryp_v1, aes_v1, all(feature = "embassy-crypto-saes", saes_v1b))))]
macro_rules! define_gcm_runner {
    ($name:ident, $key_size:expr) => {
        fn $name<H>(
            hw: &mut H,
            key: &[u8; $key_size],
            nonce: &[u8; 12],
            aad: &[u8],
            data: &mut [u8],
            tag: Option<&[u8]>,
            tag_output: Option<&mut [u8]>,
            direction: Direction,
        ) -> Result<(), CryptoError>
        where
            H: for<'c> BlockingCipherOps<'c, AesGcm<'c, $key_size>>,
        {
            let cipher = AesGcm::<$key_size>::new(key, nonce);
            run_authenticated(hw, &cipher, direction, aad, data, tag, tag_output)
        }
    };
}

#[cfg(feature = "embassy-crypto-aes128-gcm")]
#[cfg(not(any(cryp_v1, aes_v1, all(feature = "embassy-crypto-saes", saes_v1b))))]
define_gcm_runner!(run_gcm128, 16);
#[cfg(feature = "embassy-crypto-aes256-gcm")]
#[cfg(not(any(cryp_v1, aes_v1, all(feature = "embassy-crypto-saes", saes_v1b))))]
define_gcm_runner!(run_gcm256, 32);

/// Run one AES-CCM operation via a type-erased `CcmOp`.
#[cfg(any(feature = "embassy-crypto-aes128-ccm", feature = "embassy-crypto-aes256-ccm"))]
#[cfg(not(any(cryp_v1, aes_v1, all(feature = "embassy-crypto-saes", saes_v1b))))]
fn run_ccm<H>(
    hw: &mut H,
    key: &[u8],
    nonce: &[u8],
    tag_size: usize,
    direction: Direction,
    aad: &[u8],
    data: &mut [u8],
    tag: Option<&[u8]>,
    tag_output: Option<&mut [u8]>,
) -> Result<(), CryptoError>
where
    H: for<'c> BlockingCipherOps<'c, CcmOp<'c>>,
{
    if !(7..=13).contains(&nonce.len()) {
        return Err(CryptoError::InvalidInput);
    }
    let cipher = CcmOp::new(key, nonce, tag_size, aad.len(), data.len());
    run_authenticated(hw, &cipher, direction, aad, data, tag, tag_output)
}

struct AesDriver;

#[cfg(feature = "embassy-crypto-aes128-ecb")]
impl embassy_crypto::driver::Aes128Ecb for AesDriver {
    type Context = [u8; 16];

    fn init(key: &[u8; 16]) -> Self::Context {
        *key
    }

    fn encrypt_block(ctx: &Self::Context, block: &mut [u8; 16]) {
        Self::encrypt_blocks(ctx, block.as_mut_slice().into());
    }

    fn decrypt_block(ctx: &Self::Context, block: &mut [u8; 16]) {
        Self::decrypt_blocks(ctx, block.as_mut_slice().into());
    }

    fn encrypt_blocks(ctx: &Self::Context, blocks: embassy_crypto::driver::InOutBuf<'_, '_, u8>) {
        if blocks.is_empty() {
            return;
        }
        let mut driver = lock();
        let hw = &mut *driver;
        let cipher = AesEcb::new(ctx);
        run_blocks(hw, &cipher, Direction::Encrypt, blocks.into_out_with_copied_in());
    }

    fn decrypt_blocks(ctx: &Self::Context, blocks: embassy_crypto::driver::InOutBuf<'_, '_, u8>) {
        if blocks.is_empty() {
            return;
        }
        let mut driver = lock();
        let hw = &mut *driver;
        let cipher = AesEcb::new(ctx);
        run_blocks(hw, &cipher, Direction::Decrypt, blocks.into_out_with_copied_in());
    }
}

#[cfg(feature = "embassy-crypto-aes256-ecb")]
#[cfg(not(aes_v1))]
impl embassy_crypto::driver::Aes256Ecb for AesDriver {
    type Context = [u8; 32];

    fn init(key: &[u8; 32]) -> Self::Context {
        *key
    }

    fn encrypt_block(ctx: &Self::Context, block: &mut [u8; 16]) {
        Self::encrypt_blocks(ctx, block.as_mut_slice().into());
    }

    fn decrypt_block(ctx: &Self::Context, block: &mut [u8; 16]) {
        Self::decrypt_blocks(ctx, block.as_mut_slice().into());
    }

    fn encrypt_blocks(ctx: &Self::Context, blocks: embassy_crypto::driver::InOutBuf<'_, '_, u8>) {
        if blocks.is_empty() {
            return;
        }
        let mut driver = lock();
        let hw = &mut *driver;
        let cipher = AesEcb::new(ctx);
        run_blocks(hw, &cipher, Direction::Encrypt, blocks.into_out_with_copied_in());
    }

    fn decrypt_blocks(ctx: &Self::Context, blocks: embassy_crypto::driver::InOutBuf<'_, '_, u8>) {
        if blocks.is_empty() {
            return;
        }
        let mut driver = lock();
        let hw = &mut *driver;
        let cipher = AesEcb::new(ctx);
        run_blocks(hw, &cipher, Direction::Decrypt, blocks.into_out_with_copied_in());
    }
}

#[cfg(feature = "embassy-crypto-aes128-gcm")]
#[cfg(not(any(cryp_v1, aes_v1, all(feature = "embassy-crypto-saes", saes_v1b))))]
impl embassy_crypto::driver::Aes128Gcm for AesDriver {
    type Context = [u8; 16];

    fn init(key: &[u8; 16]) -> Self::Context {
        *key
    }

    fn encrypt(
        ctx: &Self::Context,
        nonce: &[u8; 12],
        aad: &[u8],
        buffer: embassy_crypto::driver::InOutBuf<'_, '_, u8>,
        tag: &mut [u8; 16],
    ) -> Result<(), CryptoError> {
        let mut driver = lock();
        let hw = &mut *driver;
        let data = buffer.into_out_with_copied_in();
        run_gcm128(hw, ctx, nonce, aad, data, None, Some(tag), Direction::Encrypt)
    }

    fn decrypt(
        ctx: &Self::Context,
        nonce: &[u8; 12],
        aad: &[u8],
        buffer: embassy_crypto::driver::InOutBuf<'_, '_, u8>,
        tag: &[u8; 16],
    ) -> Result<(), CryptoError> {
        let mut driver = lock();
        let hw = &mut *driver;
        let data = buffer.into_out_with_copied_in();
        run_gcm128(hw, ctx, nonce, aad, data, Some(tag), None, Direction::Decrypt)
    }
}

#[cfg(feature = "embassy-crypto-aes256-gcm")]
#[cfg(not(any(cryp_v1, aes_v1, all(feature = "embassy-crypto-saes", saes_v1b))))]
impl embassy_crypto::driver::Aes256Gcm for AesDriver {
    type Context = [u8; 32];

    fn init(key: &[u8; 32]) -> Self::Context {
        *key
    }

    fn encrypt(
        ctx: &Self::Context,
        nonce: &[u8; 12],
        aad: &[u8],
        buffer: embassy_crypto::driver::InOutBuf<'_, '_, u8>,
        tag: &mut [u8; 16],
    ) -> Result<(), CryptoError> {
        let mut driver = lock();
        let hw = &mut *driver;
        let data = buffer.into_out_with_copied_in();
        run_gcm256(hw, ctx, nonce, aad, data, None, Some(tag), Direction::Encrypt)
    }

    fn decrypt(
        ctx: &Self::Context,
        nonce: &[u8; 12],
        aad: &[u8],
        buffer: embassy_crypto::driver::InOutBuf<'_, '_, u8>,
        tag: &[u8; 16],
    ) -> Result<(), CryptoError> {
        let mut driver = lock();
        let hw = &mut *driver;
        let data = buffer.into_out_with_copied_in();
        run_gcm256(hw, ctx, nonce, aad, data, Some(tag), None, Direction::Decrypt)
    }
}

#[cfg(feature = "embassy-crypto-aes128-ccm")]
#[cfg(not(any(cryp_v1, aes_v1, all(feature = "embassy-crypto-saes", saes_v1b))))]
impl embassy_crypto::driver::Aes128Ccm for AesDriver {
    type Context = [u8; 16];

    fn init(key: &[u8; 16]) -> Self::Context {
        *key
    }

    fn encrypt(
        ctx: &Self::Context,
        nonce: &[u8],
        aad: &[u8],
        buffer: embassy_crypto::driver::InOutBuf<'_, '_, u8>,
        tag: &mut [u8],
    ) -> Result<(), CryptoError> {
        let mut driver = lock();
        let hw = &mut *driver;
        let data = buffer.into_out_with_copied_in();
        match tag.len() {
            4 | 6 | 8 | 10 | 12 | 14 | 16 => run_ccm(
                hw,
                ctx,
                nonce,
                tag.len(),
                Direction::Encrypt,
                aad,
                data,
                None,
                Some(tag),
            ),
            _ => Err(CryptoError::Unsupported),
        }
    }

    fn decrypt(
        ctx: &Self::Context,
        nonce: &[u8],
        aad: &[u8],
        buffer: embassy_crypto::driver::InOutBuf<'_, '_, u8>,
        tag: &[u8],
    ) -> Result<(), CryptoError> {
        let mut driver = lock();
        let hw = &mut *driver;
        let data = buffer.into_out_with_copied_in();
        match tag.len() {
            4 | 6 | 8 | 10 | 12 | 14 | 16 => run_ccm(
                hw,
                ctx,
                nonce,
                tag.len(),
                Direction::Decrypt,
                aad,
                data,
                Some(tag),
                None,
            ),
            _ => Err(CryptoError::Unsupported),
        }
    }
}

#[cfg(feature = "embassy-crypto-aes256-ccm")]
#[cfg(not(any(cryp_v1, aes_v1, all(feature = "embassy-crypto-saes", saes_v1b))))]
impl embassy_crypto::driver::Aes256Ccm for AesDriver {
    type Context = [u8; 32];

    fn init(key: &[u8; 32]) -> Self::Context {
        *key
    }

    fn encrypt(
        ctx: &Self::Context,
        nonce: &[u8],
        aad: &[u8],
        buffer: embassy_crypto::driver::InOutBuf<'_, '_, u8>,
        tag: &mut [u8],
    ) -> Result<(), CryptoError> {
        let mut driver = lock();
        let hw = &mut *driver;
        let data = buffer.into_out_with_copied_in();
        match tag.len() {
            4 | 6 | 8 | 10 | 12 | 14 | 16 => run_ccm(
                hw,
                ctx,
                nonce,
                tag.len(),
                Direction::Encrypt,
                aad,
                data,
                None,
                Some(tag),
            ),
            _ => Err(CryptoError::Unsupported),
        }
    }

    fn decrypt(
        ctx: &Self::Context,
        nonce: &[u8],
        aad: &[u8],
        buffer: embassy_crypto::driver::InOutBuf<'_, '_, u8>,
        tag: &[u8],
    ) -> Result<(), CryptoError> {
        let mut driver = lock();
        let hw = &mut *driver;
        let data = buffer.into_out_with_copied_in();
        match tag.len() {
            4 | 6 | 8 | 10 | 12 | 14 | 16 => run_ccm(
                hw,
                ctx,
                nonce,
                tag.len(),
                Direction::Decrypt,
                aad,
                data,
                Some(tag),
                None,
            ),
            _ => Err(CryptoError::Unsupported),
        }
    }
}

#[cfg(feature = "embassy-crypto-aes128-cbc")]
impl embassy_crypto::driver::Aes128Cbc for AesDriver {
    type EncryptContext = ([u8; 16], [u8; 16]);
    type DecryptContext = ([u8; 16], [u8; 16]);

    fn encrypt_init(key: &[u8; 16], iv: &[u8; 16]) -> Self::EncryptContext {
        (*key, *iv)
    }

    fn decrypt_init(key: &[u8; 16], iv: &[u8; 16]) -> Self::DecryptContext {
        (*key, *iv)
    }

    fn encrypt_blocks(ctx: &mut Self::EncryptContext, blocks: embassy_crypto::driver::InOutBuf<'_, '_, u8>) {
        if blocks.is_empty() {
            return;
        }
        let mut driver = lock();
        let hw = &mut *driver;
        let (key, iv) = ctx;
        let cipher = AesCbc::new(key, iv);
        let data = blocks.into_out_with_copied_in();
        run_blocks(hw, &cipher, Direction::Encrypt, data);
        iv.copy_from_slice(&data[data.len() - 16..]);
    }

    fn decrypt_blocks(ctx: &mut Self::DecryptContext, blocks: embassy_crypto::driver::InOutBuf<'_, '_, u8>) {
        if blocks.is_empty() {
            return;
        }
        let mut driver = lock();
        let hw = &mut *driver;
        let (key, iv) = ctx;
        let cipher = AesCbc::new(key, iv);
        let data = blocks.into_out_with_copied_in();
        let last_ciphertext: [u8; 16] = data[data.len() - 16..].try_into().unwrap();
        run_blocks(hw, &cipher, Direction::Decrypt, data);
        iv.copy_from_slice(&last_ciphertext);
    }
}

#[cfg(feature = "embassy-crypto-aes256-cbc")]
#[cfg(not(aes_v1))]
impl embassy_crypto::driver::Aes256Cbc for AesDriver {
    type EncryptContext = ([u8; 32], [u8; 16]);
    type DecryptContext = ([u8; 32], [u8; 16]);

    fn encrypt_init(key: &[u8; 32], iv: &[u8; 16]) -> Self::EncryptContext {
        (*key, *iv)
    }

    fn decrypt_init(key: &[u8; 32], iv: &[u8; 16]) -> Self::DecryptContext {
        (*key, *iv)
    }

    fn encrypt_blocks(ctx: &mut Self::EncryptContext, blocks: embassy_crypto::driver::InOutBuf<'_, '_, u8>) {
        if blocks.is_empty() {
            return;
        }
        let mut driver = lock();
        let hw = &mut *driver;
        let (key, iv) = ctx;
        let cipher = AesCbc::new(key, iv);
        let data = blocks.into_out_with_copied_in();
        run_blocks(hw, &cipher, Direction::Encrypt, data);
        iv.copy_from_slice(&data[data.len() - 16..]);
    }

    fn decrypt_blocks(ctx: &mut Self::DecryptContext, blocks: embassy_crypto::driver::InOutBuf<'_, '_, u8>) {
        if blocks.is_empty() {
            return;
        }
        let mut driver = lock();
        let hw = &mut *driver;
        let (key, iv) = ctx;
        let cipher = AesCbc::new(key, iv);
        let data = blocks.into_out_with_copied_in();
        let last_ciphertext: [u8; 16] = data[data.len() - 16..].try_into().unwrap();
        run_blocks(hw, &cipher, Direction::Decrypt, data);
        iv.copy_from_slice(&last_ciphertext);
    }
}

// ===========================================================================
// AES-128/256 CTR (stream cipher)
// ===========================================================================

/// Number of blocks one hardware run may process from the counter block `iv`.
///
/// The peripheral only increments the low 32 bits of the counter block, while
/// CTR mode as exposed by `embassy_crypto` uses a 128-bit big-endian counter
/// (NIST SP 800-38A). A run therefore stops where the low word would wrap, and
/// the carry into the upper bits is applied by software before the next run.
#[cfg(any(feature = "embassy-crypto-aes128-ctr", feature = "embassy-crypto-aes256-ctr"))]
#[cfg(not(all(feature = "embassy-crypto-saes", saes_v1b)))]
fn ctr_run_blocks(iv: &[u8; 16], blocks: usize) -> usize {
    let low = u32::from_be_bytes(iv[12..].try_into().unwrap());
    let until_wrap = u64::from(u32::MAX - low) + 1;
    if until_wrap >= blocks as u64 {
        blocks
    } else {
        until_wrap as usize
    }
}

/// Advance the 128-bit big-endian counter block by `blocks`.
#[cfg(any(feature = "embassy-crypto-aes128-ctr", feature = "embassy-crypto-aes256-ctr"))]
#[cfg(not(all(feature = "embassy-crypto-saes", saes_v1b)))]
fn ctr_advance(iv: &mut [u8; 16], blocks: usize) {
    *iv = u128::from_be_bytes(*iv).wrapping_add(blocks as u128).to_be_bytes();
}

/// The CTR driver for one key size, defined once per key size so the cipher
/// type (and its `CipherSized` bound) stays concrete.
#[cfg(any(feature = "embassy-crypto-aes128-ctr", feature = "embassy-crypto-aes256-ctr"))]
#[cfg(not(all(feature = "embassy-crypto-saes", saes_v1b)))]
macro_rules! define_ctr {
    ($trait:ident, $blocks:ident, $key_size:literal) => {
        /// XOR the keystream into the full 16-byte blocks of `buffer`, in
        /// runs that stop where the peripheral's 32-bit counter would wrap.
        fn $blocks<H>(hw: &mut H, key: &[u8; $key_size], iv: &mut [u8; 16], mut buffer: &mut [u8])
        where
            H: for<'c> BlockingCipherOps<'c, AesCtr<'c, $key_size>>,
        {
            while buffer.len() >= 16 {
                let n = ctr_run_blocks(iv, buffer.len() / 16);
                let (run, rest) = buffer.split_at_mut(n * 16);
                let start = *iv;
                let cipher = AesCtr::<$key_size>::new(key, &start);
                hw.run(&cipher, Direction::Encrypt, &[], run).unwrap();
                ctr_advance(iv, n);
                buffer = rest;
            }
        }

        impl embassy_crypto::driver::$trait for AesDriver {
            type Context = ([u8; $key_size], [u8; 16], [u8; 16], u8);

            fn init(key: &[u8; $key_size], iv: &[u8; 16]) -> Self::Context {
                (*key, *iv, [0; 16], 0)
            }

            fn apply_keystream(ctx: &mut Self::Context, buf: embassy_crypto::driver::InOutBuf<'_, '_, u8>) {
                let (key, iv, partial, partial_len) = ctx;
                let mut buf = buf.into_out_with_copied_in();
                let mut driver = lock();
                let hw = &mut *driver;

                // 1. Consume any buffered partial keystream from a previous call.
                if *partial_len > 0 {
                    let n = core::cmp::min(*partial_len as usize, buf.len());
                    for i in 0..n {
                        buf[i] ^= partial[i];
                    }
                    partial.copy_within(n..*partial_len as usize, 0);
                    *partial_len -= n as u8;
                    buf = &mut buf[n..];
                }

                // 2. Process full 16-byte blocks via hardware.
                let full_len = (buf.len() / 16) * 16;
                $blocks(hw, key, iv, &mut buf[..full_len]);

                // 3. Generate one extra keystream block for any trailing partial data.
                let tail = &mut buf[full_len..];
                if !tail.is_empty() {
                    let mut keystream = [0u8; 16];
                    // Advances the counter, unlike a bare hardware run would.
                    $blocks(hw, key, iv, &mut keystream);
                    for i in 0..tail.len() {
                        tail[i] ^= keystream[i];
                    }
                    let saved = 16 - tail.len();
                    partial[..saved].copy_from_slice(&keystream[tail.len()..]);
                    *partial_len = saved as u8;
                }
            }
        }
    };
}

#[cfg(feature = "embassy-crypto-aes128-ctr")]
#[cfg(not(all(feature = "embassy-crypto-saes", saes_v1b)))]
define_ctr!(Aes128Ctr, ctr_blocks_16, 16);
#[cfg(feature = "embassy-crypto-aes256-ctr")]
#[cfg(not(all(feature = "embassy-crypto-saes", saes_v1b)))]
#[cfg(not(aes_v1))]
define_ctr!(Aes256Ctr, ctr_blocks_32, 32);

// ===========================================================================
// AES-128/256 CMAC (NIST SP 800-38B)
// ===========================================================================
//
// No AES/SAES/CRYP revision exposes a CMAC mode, so the MAC is computed in
// software per NIST SP 800-38B with the raw block cipher runs served by the
// peripheral — the same layering the CTR driver uses. ECB is universal, so
// CMAC works on every backend; only the 256-bit key size is unavailable on
// `aes_v1`.

/// State of one CMAC computation.
#[cfg(any(feature = "embassy-crypto-aes128-cmac", feature = "embassy-crypto-aes256-cmac"))]
#[derive(Clone)]
struct CmacContext<const KEY_SIZE: usize> {
    key: [u8; KEY_SIZE],
    /// First subkey, `2L` for `L = AES_k(0)`.
    k1: [u8; 16],
    /// Second subkey, `2K1`.
    k2: [u8; 16],
    /// Chaining state X.
    state: [u8; 16],
    /// Pending message bytes, holding back the last (possibly partial) block.
    buf: [u8; 16],
    buf_len: usize,
}

/// The low term of the reduction polynomial `x^128 + x^7 + x^2 + x + 1`
/// (NIST SP 800-38B §5.3).
#[cfg(any(feature = "embassy-crypto-aes128-cmac", feature = "embassy-crypto-aes256-cmac"))]
const CMAC_RB: u8 = 0x87;

/// One multiplication by `x` (doubling) in GF(2^128).
#[cfg(any(feature = "embassy-crypto-aes128-cmac", feature = "embassy-crypto-aes256-cmac"))]
fn cmac_double(block: &[u8; 16]) -> [u8; 16] {
    let mut out = [0u8; 16];
    let mut carry = 0u8;
    for i in (0..16).rev() {
        out[i] = (block[i] << 1) | carry;
        carry = block[i] >> 7;
    }
    if carry != 0 {
        out[15] ^= CMAC_RB;
    }
    out
}

/// Fold one full message block into the chaining state: `X = AES_k(X ^ block)`.
/// One concrete function per key size, so the cipher type (and its
/// `CipherSized` bound) stays concrete.
#[cfg(any(feature = "embassy-crypto-aes128-cmac", feature = "embassy-crypto-aes256-cmac"))]
macro_rules! define_cmac_process {
    ($name:ident, $key_size:literal) => {
        fn $name(hw: &mut Hw, key: &[u8; $key_size], state: &mut [u8; 16], block: &[u8; 16]) {
            let mut block = *block;
            for i in 0..16 {
                block[i] ^= state[i];
            }
            run_blocks(hw, &AesEcb::new(key), Direction::Encrypt, &mut block);
            *state = block;
        }
    };
}

#[cfg(feature = "embassy-crypto-aes128-cmac")]
define_cmac_process!(cmac_process_16, 16);
#[cfg(feature = "embassy-crypto-aes256-cmac")]
#[cfg(not(aes_v1))]
define_cmac_process!(cmac_process_32, 32);

#[cfg(any(feature = "embassy-crypto-aes128-cmac", feature = "embassy-crypto-aes256-cmac"))]
macro_rules! define_cmac_impl {
    ($trait:ident, $key_size:literal, $process:ident) => {
        impl embassy_crypto::driver::$trait for AesDriver {
            type Context = CmacContext<$key_size>;

            fn init(key: &[u8; $key_size]) -> Self::Context {
                let mut driver = lock();
                let hw = &mut *driver;
                // Subkeys K1 = 2L and K2 = 2K1, with L = AES_k(0) (§6.1).
                let mut l = [0u8; 16];
                run_blocks(hw, &AesEcb::new(key), Direction::Encrypt, &mut l);
                let k1 = cmac_double(&l);
                let k2 = cmac_double(&k1);
                CmacContext {
                    key: *key,
                    k1,
                    k2,
                    state: [0; 16],
                    buf: [0; 16],
                    buf_len: 0,
                }
            }

            fn update(ctx: &mut Self::Context, mut data: &[u8]) {
                if data.is_empty() {
                    return;
                }
                let mut driver = lock();
                let hw = &mut *driver;
                // A buffered full block was only possibly the last one; with
                // more data arriving it no longer is, so fold it in.
                if ctx.buf_len == 16 {
                    $process(hw, &ctx.key, &mut ctx.state, &ctx.buf);
                    ctx.buf_len = 0;
                }
                // Top up a partial block; if it fills and more data follows,
                // it is not the last block either.
                if ctx.buf_len > 0 {
                    let n = core::cmp::min(16 - ctx.buf_len, data.len());
                    ctx.buf[ctx.buf_len..ctx.buf_len + n].copy_from_slice(&data[..n]);
                    ctx.buf_len += n;
                    data = &data[n..];
                    if data.is_empty() {
                        return;
                    }
                    $process(hw, &ctx.key, &mut ctx.state, &ctx.buf);
                    ctx.buf_len = 0;
                }
                // Fold in all but the last full block, which stays buffered:
                // only finalize knows whether it is XORed with K1 or padded
                // and XORed with K2.
                while data.len() > 16 {
                    let block: [u8; 16] = data[..16].try_into().unwrap();
                    $process(hw, &ctx.key, &mut ctx.state, &block);
                    data = &data[16..];
                }
                ctx.buf[..data.len()].copy_from_slice(data);
                ctx.buf_len = data.len();
            }

            fn finalize(mut ctx: Self::Context, out: &mut [u8; 16]) {
                Self::finalize_reset(&mut ctx, out);
            }

            fn finalize_reset(ctx: &mut Self::Context, out: &mut [u8; 16]) {
                let mut driver = lock();
                let hw = &mut *driver;
                let mut last = [0u8; 16];
                last[..ctx.buf_len].copy_from_slice(&ctx.buf[..ctx.buf_len]);
                if ctx.buf_len == 16 {
                    // Complete final block: no padding, XOR K1.
                    for i in 0..16 {
                        last[i] ^= ctx.k1[i];
                    }
                } else {
                    // Partial final block: pad with 10*, then XOR K2.
                    last[ctx.buf_len] ^= 0x80;
                    for i in 0..16 {
                        last[i] ^= ctx.k2[i];
                    }
                }
                let mut block = last;
                for i in 0..16 {
                    block[i] ^= ctx.state[i];
                }
                run_blocks(hw, &AesEcb::new(&ctx.key), Direction::Encrypt, &mut block);
                *out = block;
                Self::reset(ctx);
            }

            fn reset(ctx: &mut Self::Context) {
                ctx.state = [0; 16];
                ctx.buf = [0; 16];
                ctx.buf_len = 0;
            }
        }
    };
}

#[cfg(feature = "embassy-crypto-aes128-cmac")]
define_cmac_impl!(Aes128Cmac, 16, cmac_process_16);
#[cfg(feature = "embassy-crypto-aes256-cmac")]
#[cfg(not(aes_v1))]
define_cmac_impl!(Aes256Cmac, 32, cmac_process_32);

#[cfg(feature = "embassy-crypto-aes128-ecb")]
embassy_crypto::aes128_ecb_impl!(AesDriver);
#[cfg(feature = "embassy-crypto-aes256-ecb")]
#[cfg(not(aes_v1))]
embassy_crypto::aes256_ecb_impl!(AesDriver);
#[cfg(feature = "embassy-crypto-aes128-cbc")]
embassy_crypto::aes128_cbc_impl!(AesDriver);
#[cfg(feature = "embassy-crypto-aes256-cbc")]
#[cfg(not(aes_v1))]
embassy_crypto::aes256_cbc_impl!(AesDriver);
#[cfg(feature = "embassy-crypto-aes128-gcm")]
#[cfg(not(any(cryp_v1, aes_v1, all(feature = "embassy-crypto-saes", saes_v1b))))]
embassy_crypto::aes128_gcm_impl!(AesDriver);
#[cfg(feature = "embassy-crypto-aes256-gcm")]
#[cfg(not(any(cryp_v1, aes_v1, all(feature = "embassy-crypto-saes", saes_v1b))))]
embassy_crypto::aes256_gcm_impl!(AesDriver);
#[cfg(feature = "embassy-crypto-aes128-ccm")]
#[cfg(not(any(cryp_v1, aes_v1, all(feature = "embassy-crypto-saes", saes_v1b))))]
embassy_crypto::aes128_ccm_impl!(AesDriver);
#[cfg(feature = "embassy-crypto-aes256-ccm")]
#[cfg(not(any(cryp_v1, aes_v1, all(feature = "embassy-crypto-saes", saes_v1b))))]
embassy_crypto::aes256_ccm_impl!(AesDriver);
#[cfg(feature = "embassy-crypto-aes128-ctr")]
#[cfg(not(all(feature = "embassy-crypto-saes", saes_v1b)))]
embassy_crypto::aes128_ctr_impl!(AesDriver);
#[cfg(feature = "embassy-crypto-aes256-ctr")]
#[cfg(not(all(feature = "embassy-crypto-saes", saes_v1b)))]
#[cfg(not(aes_v1))]
embassy_crypto::aes256_ctr_impl!(AesDriver);
#[cfg(feature = "embassy-crypto-aes128-cmac")]
embassy_crypto::aes128_cmac_impl!(AesDriver);
#[cfg(feature = "embassy-crypto-aes256-cmac")]
#[cfg(not(aes_v1))]
embassy_crypto::aes256_cmac_impl!(AesDriver);
