//! Known-answer test suites for [`embassy-crypto`](embassy_crypto) drivers.
//!
//! Every suite here drives the public `embassy_crypto` API, so whichever driver
//! an application links, software or hardware, is what gets tested: a host
//! test and a hardware-in-the-loop binary call the same functions.
//!
//! The vectors come from [Wycheproof](https://github.com/C2SP/wycheproof)
//! where it has a file for the algorithm, and are generated at build time with
//! the RustCrypto crates otherwise (plain digests, AES-ECB, AES-CTR, ChaCha,
//! ChaCha-Poly1305, curve arithmetic, X25519 key generation, Ed25519
//! signing). See `build.rs`.
//!
//! Each suite returns an [`Outcome`]: the number of cases that passed and were
//! skipped, or the first failure with the Wycheproof `tcId` (or the index into
//! the generated table) so it can be looked up upstream. A case is skipped when
//! the API cannot express its parameters, such as a GCM nonce that is not 12
//! bytes.
//!
//! ```ignore
//! use embassy_crypto_rustcrypto as _; // or a HAL that registers drivers
//!
//! embassy_crypto_test::sha256().unwrap();
//! embassy_crypto_test::aes128_gcm().unwrap();
//! ```

#![no_std]
#![warn(missing_docs)]

use embassy_crypto::Error;

pub mod vectors;
use vectors::*;

// =============================================================================
// Results
// =============================================================================

/// Counts of a suite that ran to completion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Stats {
    /// Cases whose outcome matched the expectation.
    pub passed: u32,
    /// Cases the API could not express.
    pub skipped: u32,
}

/// The first case of a suite whose outcome did not match the expectation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Failure {
    /// The suite, named after its Wycheproof file or generated table.
    pub suite: &'static str,
    /// The Wycheproof `tcId`, or the index for a generated table.
    pub tc_id: u32,
    /// What went wrong.
    pub what: &'static str,
}

/// The result of running a suite.
pub type Outcome = Result<Stats, Failure>;

/// What a single case did.
enum Verdict {
    Pass,
    Skip,
}

type CaseResult = Result<Verdict, &'static str>;

fn run<T>(suite: &Suite<T>, tc_id: impl Fn(usize, &T) -> u32, mut f: impl FnMut(&T) -> CaseResult) -> Outcome {
    let mut stats = Stats::default();
    for (i, case) in suite.cases.iter().enumerate() {
        match f(case) {
            Ok(Verdict::Pass) => stats.passed += 1,
            Ok(Verdict::Skip) => stats.skipped += 1,
            Err(what) => {
                return Err(Failure {
                    suite: suite.name,
                    tc_id: tc_id(i, case),
                    what,
                });
            }
        }
    }
    Ok(stats)
}

/// Whether an operation that was accepted (with the right output) or rejected
/// matches the expectation.
fn judge(expected: Expected, accepted: bool) -> CaseResult {
    match (expected, accepted) {
        (Expected::Valid, false) => Err("valid case rejected"),
        (Expected::Invalid, true) => Err("invalid case accepted"),
        _ => Ok(Verdict::Pass),
    }
}

/// Deterministic xorshift generator, registered as the global [`embassy_crypto::driver::Rng`]:
/// the suites need arbitrary values, not secure ones.
#[cfg(feature = "rng")]
struct TestRng;

#[cfg(feature = "rng")]
static RNG_LO: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0x7F4A_7C15);
#[cfg(feature = "rng")]
static RNG_HI: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0x9E37_79B9);

#[cfg(feature = "rng")]
impl embassy_crypto::driver::Rng for TestRng {
    fn fill_bytes(buf: &mut [u8]) {
        use core::sync::atomic::Ordering;
        let mut x = (u64::from(RNG_HI.load(Ordering::Relaxed)) << 32) | u64::from(RNG_LO.load(Ordering::Relaxed));
        for b in buf {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = x as u8;
        }
        RNG_LO.store(x as u32, Ordering::Relaxed);
        RNG_HI.store((x >> 32) as u32, Ordering::Relaxed);
    }
}

#[cfg(feature = "rng")]
embassy_crypto::rng_impl!(TestRng);

/// The message all generated vectors are computed over.
const MAX_MSG: usize = 2048;

// =============================================================================
// Digests
// =============================================================================

/// A digest type of `embassy_crypto`.
pub trait Digest: Clone {
    /// Size of the output.
    const OUTPUT_SIZE: usize;
    /// See `embassy_crypto::Sha256::new`.
    fn new() -> Self;
    /// See `embassy_crypto::Sha256::update`.
    fn update(&mut self, data: &[u8]);
    /// `finalize`, written to `out` (of `OUTPUT_SIZE` bytes).
    fn finalize_into(self, out: &mut [u8]);
}

macro_rules! impl_digest {
    ($($t:ident),* $(,)?) => {$(
        impl Digest for embassy_crypto::$t {
            const OUTPUT_SIZE: usize = embassy_crypto::$t::OUTPUT_SIZE;
            fn new() -> Self {
                embassy_crypto::$t::new()
            }
            fn update(&mut self, data: &[u8]) {
                embassy_crypto::$t::update(self, data)
            }
            fn finalize_into(self, out: &mut [u8]) {
                out.copy_from_slice(&embassy_crypto::$t::finalize(self))
            }
        }
    )*};
}
impl_digest!(
    Md5, Sha1, Sha224, Sha256, Sha384, Sha512, Sha512_224, Sha512_256, Sha3_224, Sha3_256, Sha3_384, Sha3_512
);

/// Run a digest suite: one-shot, in odd-sized chunks with a second hasher of
/// the same type interleaved, and with the state cloned mid-way.
pub fn digest<D: Digest>(suite: &Suite<vectors::Digest>) -> Outcome {
    run(
        suite,
        |i, _| i as u32,
        |case| {
            let msg = &MESSAGE[..case.len];
            let mut out = [0u8; 64];
            let out = &mut out[..D::OUTPUT_SIZE];

            let mut h = D::new();
            h.update(msg);
            h.finalize_into(out);
            if out != case.digest {
                return Err("one-shot digest mismatch");
            }

            let mut a = D::new();
            let mut b = D::new();
            for (i, chunk) in msg.chunks(37).enumerate() {
                if i % 2 == 0 {
                    a.update(chunk);
                    b.update(chunk);
                } else {
                    b.update(chunk);
                    a.update(chunk);
                }
            }
            let fork = a.clone();
            a.update(b"more");
            fork.finalize_into(out);
            if out != case.digest {
                return Err("cloned state digest mismatch");
            }
            b.finalize_into(out);
            if out != case.digest {
                return Err("interleaved digest mismatch");
            }
            a.finalize_into(out);
            if out == case.digest {
                return Err("digest unchanged by extra data");
            }
            Ok(Verdict::Pass)
        },
    )
}

// =============================================================================
// Extendable output
// =============================================================================

/// The output side of an XOF type of `embassy_crypto`.
pub trait XofReader {
    /// See `embassy_crypto::Shake128Reader::squeeze`.
    fn squeeze(&mut self, out: &mut [u8]);
}

/// A SHAKE-style extendable-output function of `embassy_crypto`.
pub trait Xof: Clone {
    /// The output side of the computation.
    type Reader: XofReader;
    /// See `embassy_crypto::Shake128::new`.
    fn new() -> Self;
    /// See `embassy_crypto::Shake128::update`.
    fn update(&mut self, data: &[u8]);
    /// See `embassy_crypto::Shake128::finalize`.
    fn finalize(self) -> Self::Reader;
}

macro_rules! impl_xof {
    ($($t:ident => $r:ident),* $(,)?) => {$(
        impl Xof for embassy_crypto::$t {
            type Reader = embassy_crypto::$r;
            fn new() -> Self {
                embassy_crypto::$t::new()
            }
            fn update(&mut self, data: &[u8]) {
                embassy_crypto::$t::update(self, data)
            }
            fn finalize(self) -> Self::Reader {
                embassy_crypto::$t::finalize(self)
            }
        }
        impl XofReader for embassy_crypto::$r {
            fn squeeze(&mut self, out: &mut [u8]) {
                embassy_crypto::$r::squeeze(self, out)
            }
        }
    )*};
}
impl_xof!(Shake128 => Shake128Reader, Shake256 => Shake256Reader);

/// Run an XOF suite: the output squeezed in one go and in chunks around the
/// sponge rate, over odd-sized absorb chunks with a second hasher of the same
/// type interleaved, and with the state cloned mid-way.
pub fn xof<X: Xof>(suite: &Suite<vectors::Digest>) -> Outcome {
    run(
        suite,
        |i, _| i as u32,
        |case| {
            let msg = &MESSAGE[..case.len];
            let expected = case.digest;
            if expected.len() > 256 {
                return Err("vector longer than the runner's buffer");
            }
            let mut buf = [0u8; 256];
            let out = &mut buf[..expected.len()];

            // One-shot absorb and squeeze.
            let mut h = X::new();
            h.update(msg);
            h.finalize().squeeze(out);
            if out != expected {
                return Err("one-shot output mismatch");
            }

            // Odd-sized absorb chunks with a second hasher interleaved, and a
            // clone finalized after extra data.
            let mut a = X::new();
            let mut b = X::new();
            for (i, chunk) in msg.chunks(37).enumerate() {
                if i % 2 == 0 {
                    a.update(chunk);
                    b.update(chunk);
                } else {
                    b.update(chunk);
                    a.update(chunk);
                }
            }
            let fork = a.clone();
            a.update(b"more");
            fork.finalize().squeeze(out);
            if out != expected {
                return Err("cloned state output mismatch");
            }
            b.finalize().squeeze(out);
            if out != expected {
                return Err("interleaved output mismatch");
            }
            a.finalize().squeeze(out);
            if out == expected {
                return Err("output unchanged by extra data");
            }

            // Output squeezed in chunks around the sponge rate.
            let mut h = X::new();
            h.update(msg);
            let mut reader = h.finalize();
            let mut pos = 0;
            for n in [1usize, 7, 168, 169, 33] {
                if pos + n > out.len() {
                    break;
                }
                reader.squeeze(&mut out[pos..pos + n]);
                pos += n;
            }
            reader.squeeze(&mut out[pos..]);
            if out != expected {
                return Err("chunked squeeze mismatch");
            }
            Ok(Verdict::Pass)
        },
    )
}

// =============================================================================
// MACs
// =============================================================================

/// An HMAC or CMAC type of `embassy_crypto`.
pub trait Mac: Clone {
    /// Size of the tag.
    const OUTPUT_SIZE: usize;
    /// See `embassy_crypto::HmacSha256::new`. `None` if the key size is not accepted.
    fn new(key: &[u8]) -> Option<Self>;
    /// See `embassy_crypto::HmacSha256::update`.
    fn update(&mut self, data: &[u8]);
    /// `finalize`, written to `out` (of `OUTPUT_SIZE` bytes).
    fn finalize_into(self, out: &mut [u8]);
    /// See `embassy_crypto::HmacSha256::verify`.
    fn verify(self, tag: &[u8]) -> Result<(), Error>;
}

macro_rules! impl_hmac {
    ($($t:ident),* $(,)?) => {$(
        impl Mac for embassy_crypto::$t {
            const OUTPUT_SIZE: usize = embassy_crypto::$t::OUTPUT_SIZE;
            fn new(key: &[u8]) -> Option<Self> {
                Some(embassy_crypto::$t::new(key))
            }
            fn update(&mut self, data: &[u8]) {
                embassy_crypto::$t::update(self, data)
            }
            fn finalize_into(self, out: &mut [u8]) {
                out.copy_from_slice(&embassy_crypto::$t::finalize(self))
            }
            fn verify(self, tag: &[u8]) -> Result<(), Error> {
                embassy_crypto::$t::verify(self, tag)
            }
        }
    )*};
}
impl_hmac!(
    HmacSha1,
    HmacSha224,
    HmacSha256,
    HmacSha384,
    HmacSha512,
    HmacSha512_224,
    HmacSha512_256,
    HmacSha3_224,
    HmacSha3_256,
    HmacSha3_384,
    HmacSha3_512
);

macro_rules! impl_cmac {
    ($($t:ident),* $(,)?) => {$(
        impl Mac for embassy_crypto::$t {
            const OUTPUT_SIZE: usize = embassy_crypto::$t::OUTPUT_SIZE;
            fn new(key: &[u8]) -> Option<Self> {
                Some(embassy_crypto::$t::new(key.try_into().ok()?))
            }
            fn update(&mut self, data: &[u8]) {
                embassy_crypto::$t::update(self, data)
            }
            fn finalize_into(self, out: &mut [u8]) {
                out.copy_from_slice(&embassy_crypto::$t::finalize(self))
            }
            fn verify(self, tag: &[u8]) -> Result<(), Error> {
                embassy_crypto::$t::verify(self, tag)
            }
        }
    )*};
}
impl_cmac!(Aes128Cmac, Aes256Cmac);

/// Run a MAC suite. Tags in the vectors may be truncated; they are compared
/// against the prefix of the computed tag and through `verify`.
pub fn mac<M: Mac>(suite: &Suite<vectors::Mac>) -> Outcome {
    run(
        suite,
        |_, c| c.tc_id,
        |case| {
            let Some(m) = M::new(case.key) else {
                return judge(case.result, false);
            };
            let mut out = [0u8; 64];
            let out = &mut out[..M::OUTPUT_SIZE];

            let mut one_shot = m.clone();
            one_shot.update(case.msg);
            one_shot.finalize_into(out);
            let tag_matches = case.tag.len() <= out.len() && out[..case.tag.len()] == *case.tag;

            let mut chunked = m.clone();
            for chunk in case.msg.chunks(13) {
                chunked.update(chunk);
            }
            let verified = chunked.verify(case.tag).is_ok();

            if tag_matches != verified {
                return Err("finalize and verify disagree");
            }
            judge(case.result, verified)
        },
    )
}

/// Run a Poly1305 suite: the tag computed in one shot, in odd-sized chunks and
/// at awkward split points around the 16-byte block must all agree, `verify`
/// must accept the expected tag, and a tampered tag must be rejected.
pub fn poly1305_mac(suite: &Suite<vectors::Mac>) -> Outcome {
    run(
        suite,
        |_, c| c.tc_id,
        |case| {
            let key: &[u8; 32] = case.key.try_into().map_err(|_| "bad key length")?;
            let tag: &[u8; 16] = case.tag.try_into().map_err(|_| "bad tag length")?;

            let one_shot = embassy_crypto::Poly1305::mac(key, case.msg);
            if one_shot != *tag {
                return Err("one-shot tag mismatch");
            }

            let mut chunked = embassy_crypto::Poly1305::new(key);
            for chunk in case.msg.chunks(13) {
                chunked.update(chunk);
            }
            if chunked.finalize() != one_shot {
                return Err("chunked tag mismatch");
            }

            let mut split = embassy_crypto::Poly1305::new(key);
            let mut pos = 0;
            for len in [1usize, 7, 15, 16, 17, 3, 100, 33] {
                if pos + len > case.msg.len() {
                    break;
                }
                split.update(&case.msg[pos..pos + len]);
                pos += len;
            }
            split.update(&case.msg[pos..]);
            if split.finalize() != one_shot {
                return Err("awkward-split tag mismatch");
            }

            let mut v = embassy_crypto::Poly1305::new(key);
            v.update(case.msg);
            if v.verify(tag).is_err() {
                return Err("verify rejected the valid tag");
            }

            let mut bad = *tag;
            bad[15] ^= 1;
            if embassy_crypto::Poly1305::new(key).verify(&bad) != Err(Error::InvalidSignature) {
                return Err("tampered tag verified");
            }
            Ok(Verdict::Pass)
        },
    )
}

// =============================================================================
// HKDF
// =============================================================================

/// An HKDF type of `embassy_crypto`.
pub trait Hkdf: Sized {
    /// Size of the pseudorandom key.
    const PRK_SIZE: usize;
    /// See `embassy_crypto::HkdfSha256::new`.
    fn new(salt: &[u8], ikm: &[u8]) -> Self;
    /// `extract`, with the pseudorandom key written to `prk` (of `PRK_SIZE` bytes).
    fn extract_into(salt: &[u8], ikm: &[u8], prk: &mut [u8]);
    /// See `embassy_crypto::HkdfSha256::from_prk`.
    fn from_prk(prk: &[u8]) -> Result<Self, Error>;
    /// See `embassy_crypto::HkdfSha256::expand`.
    fn expand(&self, info: &[u8], okm: &mut [u8]) -> Result<(), Error>;
}

macro_rules! impl_hkdf {
    ($($t:ident),* $(,)?) => {$(
        impl Hkdf for embassy_crypto::$t {
            const PRK_SIZE: usize = embassy_crypto::$t::PRK_SIZE;
            fn new(salt: &[u8], ikm: &[u8]) -> Self {
                embassy_crypto::$t::new(salt, ikm)
            }
            fn extract_into(salt: &[u8], ikm: &[u8], prk: &mut [u8]) {
                prk.copy_from_slice(&embassy_crypto::$t::extract(salt, ikm).0)
            }
            fn from_prk(prk: &[u8]) -> Result<Self, Error> {
                embassy_crypto::$t::from_prk(prk)
            }
            fn expand(&self, info: &[u8], okm: &mut [u8]) -> Result<(), Error> {
                embassy_crypto::$t::expand(self, info, okm)
            }
        }
    )*};
}
impl_hkdf!(HkdfSha256, HkdfSha384);

/// Run an HKDF suite, through both `new` and `extract` + `from_prk`.
pub fn hkdf<H: Hkdf>(suite: &Suite<vectors::Hkdf>) -> Outcome {
    const MAX: usize = 256;

    run(
        suite,
        |_, c| c.tc_id,
        |case| {
            if case.size > MAX {
                return Ok(Verdict::Skip);
            }
            let (mut a, mut b) = ([0u8; MAX], [0u8; MAX]);
            let (a, b) = (&mut a[..case.size], &mut b[..case.size]);

            let accepted = H::new(case.salt, case.ikm).expand(case.info, a).is_ok();
            let mut prk = [0u8; 64];
            let prk = &mut prk[..H::PRK_SIZE];
            H::extract_into(case.salt, case.ikm, prk);
            let accepted_prk = H::from_prk(prk)
                .map_err(|_| "extracted key rejected")?
                .expand(case.info, b)
                .is_ok();
            if accepted != accepted_prk || a != b {
                return Err("new and from_prk disagree");
            }

            let verdict = judge(case.result, accepted)?;
            if accepted && *a != *case.okm {
                return Err("wrong output");
            }
            Ok(verdict)
        },
    )
}

// =============================================================================
// AES
// =============================================================================

/// A raw block cipher type of `embassy_crypto`.
pub trait BlockCipher {
    /// Size of the key.
    const KEY_SIZE: usize;
    /// See `embassy_crypto::Aes128::new`. `None` if the key size is not accepted.
    fn new(key: &[u8]) -> Option<Self>
    where
        Self: Sized;
    /// See `embassy_crypto::Aes128::encrypt_blocks`.
    fn encrypt_blocks(&self, blocks: &mut [u8]) -> Result<(), Error>;
    /// See `embassy_crypto::Aes128::decrypt_blocks`.
    fn decrypt_blocks(&self, blocks: &mut [u8]) -> Result<(), Error>;
    /// See `embassy_crypto::Aes128::encrypt_blocks_to`.
    fn encrypt_blocks_to(&self, input: &[u8], output: &mut [u8]) -> Result<(), Error>;
    /// See `embassy_crypto::Aes128::decrypt_blocks_to`.
    fn decrypt_blocks_to(&self, input: &[u8], output: &mut [u8]) -> Result<(), Error>;
}

macro_rules! impl_block_cipher {
    ($($t:ident),* $(,)?) => {$(
        impl BlockCipher for embassy_crypto::$t {
            const KEY_SIZE: usize = embassy_crypto::$t::KEY_SIZE;
            fn new(key: &[u8]) -> Option<Self> {
                Some(embassy_crypto::$t::new(key.try_into().ok()?))
            }
            fn encrypt_blocks(&self, blocks: &mut [u8]) -> Result<(), Error> {
                embassy_crypto::$t::encrypt_blocks(self, blocks)
            }
            fn decrypt_blocks(&self, blocks: &mut [u8]) -> Result<(), Error> {
                embassy_crypto::$t::decrypt_blocks(self, blocks)
            }
            fn encrypt_blocks_to(&self, input: &[u8], output: &mut [u8]) -> Result<(), Error> {
                embassy_crypto::$t::encrypt_blocks_to(self, input, output)
            }
            fn decrypt_blocks_to(&self, input: &[u8], output: &mut [u8]) -> Result<(), Error> {
                embassy_crypto::$t::decrypt_blocks_to(self, input, output)
            }
        }
    )*};
}
impl_block_cipher!(Aes128, Aes256);

/// Run an ECB suite: in place and to a separate buffer, both directions, plus
/// rejection of a partial block.
pub fn aes_ecb<C: BlockCipher>(suite: &Suite<Ecb>) -> Outcome {
    run(
        suite,
        |i, _| i as u32,
        |case| {
            let aes = C::new(case.key).ok_or("key rejected")?;
            let pt = &MESSAGE[..case.pt_len];
            // Offset by one byte: a DMA driver must cope with unaligned buffers.
            let mut buf = [0u8; MAX_MSG + 1];
            let buf = &mut buf[1..1 + case.pt_len];
            let mut out = [0u8; MAX_MSG + 3];
            let out = &mut out[3..3 + case.pt_len];

            buf.copy_from_slice(pt);
            aes.encrypt_blocks(buf).map_err(|_| "encrypt failed")?;
            if buf != case.ct {
                return Err("ciphertext mismatch");
            }
            aes.decrypt_blocks(buf).map_err(|_| "decrypt failed")?;
            if buf != pt {
                return Err("decrypted plaintext mismatch");
            }

            aes.encrypt_blocks_to(pt, out).map_err(|_| "encrypt_to failed")?;
            if out != case.ct {
                return Err("ciphertext mismatch (separate buffers)");
            }
            aes.decrypt_blocks_to(case.ct, out).map_err(|_| "decrypt_to failed")?;
            if out != pt {
                return Err("decrypted plaintext mismatch (separate buffers)");
            }

            if aes.encrypt_blocks(&mut buf[..15]) != Err(Error::InvalidInput) {
                return Err("partial block accepted");
            }
            if aes.encrypt_blocks_to(&buf[..16], out) != Err(Error::InvalidInput) {
                return Err("mismatched buffer lengths accepted");
            }
            Ok(Verdict::Pass)
        },
    )
}

/// A CBC encryptor type of `embassy_crypto`.
pub trait CbcEncrypt {
    /// See `embassy_crypto::Aes128CbcEncrypt::new`. `None` if the key size is not accepted.
    fn new(key: &[u8], iv: &[u8; 16]) -> Option<Self>
    where
        Self: Sized;
    /// See `embassy_crypto::Aes128CbcEncrypt::encrypt`.
    fn encrypt(&mut self, blocks: &mut [u8]) -> Result<(), Error>;
    /// See `embassy_crypto::Aes128CbcEncrypt::encrypt_to`.
    fn encrypt_to(&mut self, input: &[u8], output: &mut [u8]) -> Result<(), Error>;
}

/// A CBC decryptor type of `embassy_crypto`.
pub trait CbcDecrypt {
    /// See `embassy_crypto::Aes128CbcDecrypt::new`. `None` if the key size is not accepted.
    fn new(key: &[u8], iv: &[u8; 16]) -> Option<Self>
    where
        Self: Sized;
    /// See `embassy_crypto::Aes128CbcDecrypt::decrypt`.
    fn decrypt(&mut self, blocks: &mut [u8]) -> Result<(), Error>;
    /// See `embassy_crypto::Aes128CbcDecrypt::decrypt_to`.
    fn decrypt_to(&mut self, input: &[u8], output: &mut [u8]) -> Result<(), Error>;
}

macro_rules! impl_cbc {
    ($($enc:ident / $dec:ident),* $(,)?) => {$(
        impl CbcEncrypt for embassy_crypto::$enc {
            fn new(key: &[u8], iv: &[u8; 16]) -> Option<Self> {
                Some(embassy_crypto::$enc::new(key.try_into().ok()?, iv))
            }
            fn encrypt(&mut self, blocks: &mut [u8]) -> Result<(), Error> {
                embassy_crypto::$enc::encrypt(self, blocks)
            }
            fn encrypt_to(&mut self, input: &[u8], output: &mut [u8]) -> Result<(), Error> {
                embassy_crypto::$enc::encrypt_to(self, input, output)
            }
        }
        impl CbcDecrypt for embassy_crypto::$dec {
            fn new(key: &[u8], iv: &[u8; 16]) -> Option<Self> {
                Some(embassy_crypto::$dec::new(key.try_into().ok()?, iv))
            }
            fn decrypt(&mut self, blocks: &mut [u8]) -> Result<(), Error> {
                embassy_crypto::$dec::decrypt(self, blocks)
            }
            fn decrypt_to(&mut self, input: &[u8], output: &mut [u8]) -> Result<(), Error> {
                embassy_crypto::$dec::decrypt_to(self, input, output)
            }
        }
    )*};
}
impl_cbc!(Aes128CbcEncrypt / Aes128CbcDecrypt, Aes256CbcEncrypt / Aes256CbcDecrypt);

/// Length of the PKCS#7 payload of `buf`, or `None` if the padding is malformed.
fn unpad(buf: &[u8]) -> Option<usize> {
    let &last = buf.last()?;
    let n = last as usize;
    if n == 0 || n > 16 || n > buf.len() || buf[buf.len() - n..].iter().any(|&b| b != last) {
        return None;
    }
    Some(buf.len() - n)
}

/// Run a CBC suite. The vectors are PKCS#7 padded, and `embassy_crypto` does
/// not pad, so the padding is applied and checked here: invalid cases are
/// ciphertexts whose padding must not check out.
pub fn aes_cbc<E: CbcEncrypt, D: CbcDecrypt>(suite: &Suite<Cbc>) -> Outcome {
    const MAX: usize = 256;
    run(
        suite,
        |_, c| c.tc_id,
        |case| {
            let Ok(iv) = <&[u8; 16]>::try_from(case.iv) else {
                return judge(case.result, false);
            };
            let (Some(mut enc), Some(mut dec)) = (E::new(case.key, iv), D::new(case.key, iv)) else {
                return judge(case.result, false);
            };
            if case.msg.len() + 16 > MAX || case.ct.len() > MAX {
                return Ok(Verdict::Skip);
            }

            // Decrypt the ciphertext and check the padding: every case has a ciphertext.
            let mut buf = [0u8; MAX];
            let buf = &mut buf[..case.ct.len()];
            buf.copy_from_slice(case.ct);
            let accepted = match dec.decrypt(buf) {
                Ok(()) => unpad(buf).is_some_and(|n| buf[..n] == *case.msg),
                Err(_) => false,
            };
            if case.result != Expected::Valid {
                return judge(case.result, accepted);
            }
            if !accepted {
                return Err("valid ciphertext rejected");
            }

            // Encrypt the padded message, chaining across calls.
            let pad = 16 - case.msg.len() % 16;
            let len = case.msg.len() + pad;
            let mut buf = [0u8; MAX];
            let buf = &mut buf[..len];
            buf[..case.msg.len()].copy_from_slice(case.msg);
            buf[case.msg.len()..].fill(pad as u8);
            let padded = {
                let mut p = [0u8; MAX];
                p[..len].copy_from_slice(buf);
                p
            };
            let padded = &padded[..len];
            enc.encrypt(&mut buf[..16]).map_err(|_| "encrypt failed")?;
            enc.encrypt(&mut buf[16..]).map_err(|_| "encrypt failed")?;
            if buf != case.ct {
                return Err("ciphertext mismatch");
            }

            // Separate buffers, both directions, chaining across calls.
            let mut out = [0u8; MAX];
            let out = &mut out[..len];
            let mut enc = E::new(case.key, iv).unwrap();
            let split = if len > 16 { 16 } else { 0 };
            enc.encrypt_to(&padded[..split], &mut out[..split])
                .map_err(|_| "encrypt_to failed")?;
            enc.encrypt_to(&padded[split..], &mut out[split..])
                .map_err(|_| "encrypt_to failed")?;
            if out != case.ct {
                return Err("ciphertext mismatch (separate buffers)");
            }
            let mut dec = D::new(case.key, iv).unwrap();
            dec.decrypt_to(&case.ct[..split], &mut out[..split])
                .map_err(|_| "decrypt_to failed")?;
            dec.decrypt_to(&case.ct[split..], &mut out[split..])
                .map_err(|_| "decrypt_to failed")?;
            if out != &padded[..len] {
                return Err("plaintext mismatch (separate buffers)");
            }
            Ok(Verdict::Pass)
        },
    )
}

/// A CTR type of `embassy_crypto`.
pub trait Ctr {
    /// See `embassy_crypto::Aes128Ctr::new`. `None` if the key size is not accepted.
    fn new(key: &[u8], iv: &[u8; 16]) -> Option<Self>
    where
        Self: Sized;
    /// See `embassy_crypto::Aes128Ctr::apply_keystream`.
    fn apply_keystream(&mut self, buf: &mut [u8]);
    /// See `embassy_crypto::Aes128Ctr::apply_keystream_to`.
    fn apply_keystream_to(&mut self, input: &[u8], output: &mut [u8]) -> Result<(), Error>;
}

macro_rules! impl_ctr {
    ($($t:ident),* $(,)?) => {$(
        impl Ctr for embassy_crypto::$t {
            fn new(key: &[u8], iv: &[u8; 16]) -> Option<Self> {
                Some(embassy_crypto::$t::new(key.try_into().ok()?, iv))
            }
            fn apply_keystream(&mut self, buf: &mut [u8]) {
                embassy_crypto::$t::apply_keystream(self, buf)
            }
            fn apply_keystream_to(&mut self, input: &[u8], output: &mut [u8]) -> Result<(), Error> {
                embassy_crypto::$t::apply_keystream_to(self, input, output)
            }
        }
    )*};
}
impl_ctr!(Aes128Ctr, Aes256Ctr);

/// Run a CTR suite: the keystream applied in odd-sized chunks and in one go,
/// in place and to a separate buffer.
pub fn aes_ctr<C: Ctr>(suite: &Suite<vectors::Ctr>) -> Outcome {
    run(
        suite,
        |i, _| i as u32,
        |case| {
            let iv: &[u8; 16] = case.iv.try_into().map_err(|_| "bad iv length")?;
            let pt = &MESSAGE[..case.pt_len];
            // Offset by one byte: a DMA driver must cope with unaligned buffers.
            let mut buf = [0u8; MAX_MSG + 1];
            let buf = &mut buf[1..1 + case.pt_len];

            buf.copy_from_slice(pt);
            let mut ctr = C::new(case.key, iv).ok_or("key rejected")?;
            let mut pos = 0;
            for len in [1usize, 7, 16, 20, 3, 17, 100, 33] {
                if pos + len > buf.len() {
                    break;
                }
                ctr.apply_keystream(&mut buf[pos..pos + len]);
                pos += len;
            }
            ctr.apply_keystream(&mut buf[pos..]);
            if buf != case.ct {
                return Err("ciphertext mismatch (chunked)");
            }
            C::new(case.key, iv).unwrap().apply_keystream(buf);
            if buf != pt {
                return Err("decrypted plaintext mismatch");
            }

            let mut out = [0u8; MAX_MSG + 3];
            let out = &mut out[3..3 + case.pt_len];
            let mut ctr = C::new(case.key, iv).unwrap();
            ctr.apply_keystream_to(&pt[..5], &mut out[..5])
                .map_err(|_| "apply_keystream_to failed")?;
            ctr.apply_keystream_to(&pt[5..], &mut out[5..])
                .map_err(|_| "apply_keystream_to failed")?;
            if out != case.ct {
                return Err("ciphertext mismatch (separate buffers)");
            }
            if ctr.apply_keystream_to(&pt[..16], &mut out[..15]) != Err(Error::InvalidInput) {
                return Err("mismatched buffer lengths accepted");
            }
            Ok(Verdict::Pass)
        },
    )
}

/// A ChaCha stream cipher type of `embassy_crypto`.
pub trait ChaChaStream {
    /// See `embassy_crypto::ChaCha20::with_counter`.
    fn with_counter(key: &[u8; 32], nonce: &[u8; 12], counter: u32) -> Self
    where
        Self: Sized;
    /// See `embassy_crypto::ChaCha20::apply_keystream`.
    fn apply_keystream(&mut self, buf: &mut [u8]);
    /// See `embassy_crypto::ChaCha20::apply_keystream_to`.
    fn apply_keystream_to(&mut self, input: &[u8], output: &mut [u8]) -> Result<(), Error>;
}

macro_rules! impl_chacha {
    ($($t:ident),* $(,)?) => {$(
        impl ChaChaStream for embassy_crypto::$t {
            fn with_counter(key: &[u8; 32], nonce: &[u8; 12], counter: u32) -> Self {
                embassy_crypto::$t::with_counter(key, nonce, counter)
            }
            fn apply_keystream(&mut self, buf: &mut [u8]) {
                embassy_crypto::$t::apply_keystream(self, buf)
            }
            fn apply_keystream_to(&mut self, input: &[u8], output: &mut [u8]) -> Result<(), Error> {
                embassy_crypto::$t::apply_keystream_to(self, input, output)
            }
        }
    )*};
}
impl_chacha!(ChaCha8, ChaCha12, ChaCha20);

/// Run a ChaCha suite: the keystream applied in odd-sized chunks and in one go,
/// in place and to a separate buffer, on buffers that are not word aligned.
pub fn chacha<C: ChaChaStream>(suite: &Suite<vectors::ChaCha>) -> Outcome {
    run(
        suite,
        |i, _| i as u32,
        |case| {
            let key: &[u8; 32] = case.key.try_into().map_err(|_| "bad key length")?;
            let nonce: &[u8; 12] = case.nonce.try_into().map_err(|_| "bad nonce length")?;
            let pt = &MESSAGE[..case.pt_len];
            let mut buf = [0u8; MAX_MSG + 1];
            let buf = &mut buf[1..1 + case.pt_len];

            buf.copy_from_slice(pt);
            let mut c = C::with_counter(key, nonce, case.counter);
            let mut pos = 0;
            for len in [1usize, 7, 63, 64, 65, 3, 100, 33] {
                if pos + len > buf.len() {
                    break;
                }
                c.apply_keystream(&mut buf[pos..pos + len]);
                pos += len;
            }
            c.apply_keystream(&mut buf[pos..]);
            if buf != case.ct {
                return Err("ciphertext mismatch (chunked)");
            }
            C::with_counter(key, nonce, case.counter).apply_keystream(buf);
            if buf != pt {
                return Err("decrypted plaintext mismatch");
            }

            let mut out = [0u8; MAX_MSG + 3];
            let out = &mut out[3..3 + case.pt_len];
            let mut c = C::with_counter(key, nonce, case.counter);
            let split = case.pt_len.min(5);
            c.apply_keystream_to(&pt[..split], &mut out[..split])
                .map_err(|_| "apply_keystream_to failed")?;
            c.apply_keystream_to(&pt[split..], &mut out[split..])
                .map_err(|_| "apply_keystream_to failed")?;
            if out != case.ct {
                return Err("ciphertext mismatch (separate buffers)");
            }
            if c.apply_keystream_to(&pt[..1], &mut []) != Err(Error::InvalidInput) {
                return Err("mismatched buffer lengths accepted");
            }
            Ok(Verdict::Pass)
        },
    )
}

/// A ChaCha20 DJB-layout stream cipher type of `embassy_crypto`.
pub trait ChaChaDjbStream {
    /// See `embassy_crypto::ChaCha20Djb::with_counter`.
    fn with_counter(key: &[u8; 32], nonce: &[u8; 8], counter: u64) -> Self
    where
        Self: Sized;
    /// See `embassy_crypto::ChaCha20Djb::apply_keystream`.
    fn apply_keystream(&mut self, buf: &mut [u8]);
    /// See `embassy_crypto::ChaCha20Djb::apply_keystream_to`.
    fn apply_keystream_to(&mut self, input: &[u8], output: &mut [u8]) -> Result<(), Error>;
}

macro_rules! impl_chacha_djb {
    ($($t:ident),* $(,)?) => {$(
        impl ChaChaDjbStream for embassy_crypto::$t {
            fn with_counter(key: &[u8; 32], nonce: &[u8; 8], counter: u64) -> Self {
                embassy_crypto::$t::with_counter(key, nonce, counter)
            }
            fn apply_keystream(&mut self, buf: &mut [u8]) {
                embassy_crypto::$t::apply_keystream(self, buf)
            }
            fn apply_keystream_to(&mut self, input: &[u8], output: &mut [u8]) -> Result<(), Error> {
                embassy_crypto::$t::apply_keystream_to(self, input, output)
            }
        }
    )*};
}
impl_chacha_djb!(ChaCha20Djb);

/// Run a ChaCha20 DJB-layout suite: the keystream applied in odd-sized chunks
/// and in one go, in place and to a separate buffer, on buffers that are not
/// word aligned, including block counters that cross the 32-bit word boundary.
pub fn chacha_djb<C: ChaChaDjbStream>(suite: &Suite<vectors::ChaChaDjb>) -> Outcome {
    run(
        suite,
        |i, _| i as u32,
        |case| {
            let key: &[u8; 32] = case.key.try_into().map_err(|_| "bad key length")?;
            let nonce: &[u8; 8] = case.nonce.try_into().map_err(|_| "bad nonce length")?;
            let pt = &MESSAGE[..case.pt_len];
            let mut buf = [0u8; MAX_MSG + 1];
            let buf = &mut buf[1..1 + case.pt_len];

            buf.copy_from_slice(pt);
            let mut c = C::with_counter(key, nonce, case.counter);
            let mut pos = 0;
            for len in [1usize, 7, 63, 64, 65, 3, 100, 33] {
                if pos + len > buf.len() {
                    break;
                }
                c.apply_keystream(&mut buf[pos..pos + len]);
                pos += len;
            }
            c.apply_keystream(&mut buf[pos..]);
            if buf != case.ct {
                return Err("ciphertext mismatch (chunked)");
            }
            C::with_counter(key, nonce, case.counter).apply_keystream(buf);
            if buf != pt {
                return Err("decrypted plaintext mismatch");
            }

            let mut out = [0u8; MAX_MSG + 3];
            let out = &mut out[3..3 + case.pt_len];
            let mut c = C::with_counter(key, nonce, case.counter);
            let split = case.pt_len.min(5);
            c.apply_keystream_to(&pt[..split], &mut out[..split])
                .map_err(|_| "apply_keystream_to failed")?;
            c.apply_keystream_to(&pt[split..], &mut out[split..])
                .map_err(|_| "apply_keystream_to failed")?;
            if out != case.ct {
                return Err("ciphertext mismatch (separate buffers)");
            }
            if c.apply_keystream_to(&pt[..1], &mut []) != Err(Error::InvalidInput) {
                return Err("mismatched buffer lengths accepted");
            }
            Ok(Verdict::Pass)
        },
    )
}

/// Run an OpenSSH `chacha20-poly1305@openssh.com` packet suite: the packet
/// length encrypted under the header key (second key half), the payload under
/// the main key (first key half) at block counter 1, and a Poly1305 tag over
/// the whole ciphertext, keyed by the first 32 bytes of the main-key
/// keystream at block counter 0. `seq` is XORed into the first half of the
/// nonce, big-endian. Invalid cases carry a tampered tag and must not verify.
pub fn openssh(suite: &Suite<vectors::OpenSsh>) -> Outcome {
    run(
        suite,
        |_, c| c.tc_id,
        |case| {
            let key: &[u8; 64] = case.key.try_into().map_err(|_| "bad key length")?;
            let nonce: &[u8; 8] = case.nonce.try_into().map_err(|_| "bad nonce length")?;
            let tag: &[u8; 16] = case.tag.try_into().map_err(|_| "bad tag length")?;
            let main: &[u8; 32] = key[..32].try_into().unwrap();
            let header: &[u8; 32] = key[32..].try_into().unwrap();

            // The sequence number goes into the first half of the nonce.
            let mut n = *nonce;
            for (b, s) in n.iter_mut().zip(case.seq.to_be_bytes()) {
                *b ^= s;
            }

            // Encrypt: length under the header key, payload under the main key.
            let mut packet = [0u8; MAX_MSG + 4];
            packet[..case.msg.len()].copy_from_slice(case.msg);
            let (len, payload) = packet[..case.msg.len()].split_at_mut(4);
            let mut hdr = embassy_crypto::ChaCha20Djb::new(header, &n);
            hdr.apply_keystream(len);
            let mut main_ks = embassy_crypto::ChaCha20Djb::with_counter(main, &n, 1);
            main_ks.apply_keystream(payload);
            if packet[..case.msg.len()] != *case.ct {
                return Err("packet mismatch");
            }

            // The Poly1305 key is the first keystream block of the main key.
            let mut poly_key = [0u8; 32];
            embassy_crypto::ChaCha20Djb::new(main, &n).apply_keystream(&mut poly_key);
            let mut poly = embassy_crypto::Poly1305::new(&poly_key);
            poly.update(case.ct);
            match case.result {
                Expected::Valid => {
                    if poly.verify(tag).is_err() {
                        return Err("tag mismatch");
                    }
                }
                Expected::Invalid => {
                    if poly.verify(tag) != Err(Error::InvalidSignature) {
                        return Err("tampered tag verified");
                    }
                }
                Expected::Acceptable => return Err("unreachable: generated case"),
            }
            Ok(Verdict::Pass)
        },
    )
}

/// An AEAD type of `embassy_crypto` with a 12-byte nonce and a 16-byte tag:
/// AES-GCM or ChaCha-Poly1305.
pub trait Aead {
    /// See `embassy_crypto::Aes128Gcm::new`. `None` if the key size is not accepted.
    fn new(key: &[u8]) -> Option<Self>
    where
        Self: Sized;
    /// See `embassy_crypto::Aes128Gcm::encrypt`.
    fn encrypt(&self, nonce: &[u8; 12], aad: &[u8], buf: &mut [u8]) -> Result<[u8; 16], Error>;
    /// See `embassy_crypto::Aes128Gcm::encrypt_to`.
    fn encrypt_to(&self, nonce: &[u8; 12], aad: &[u8], input: &[u8], output: &mut [u8]) -> Result<[u8; 16], Error>;
    /// See `embassy_crypto::Aes128Gcm::decrypt`.
    fn decrypt(&self, nonce: &[u8; 12], aad: &[u8], buf: &mut [u8], tag: &[u8; 16]) -> Result<(), Error>;
    /// See `embassy_crypto::Aes128Gcm::decrypt_to`.
    fn decrypt_to(
        &self,
        nonce: &[u8; 12],
        aad: &[u8],
        input: &[u8],
        output: &mut [u8],
        tag: &[u8; 16],
    ) -> Result<(), Error>;
}

macro_rules! impl_aead {
    ($($t:ident),* $(,)?) => {$(
        impl Aead for embassy_crypto::$t {
            fn new(key: &[u8]) -> Option<Self> {
                Some(embassy_crypto::$t::new(key.try_into().ok()?))
            }
            fn encrypt(&self, nonce: &[u8; 12], aad: &[u8], buf: &mut [u8]) -> Result<[u8; 16], Error> {
                embassy_crypto::$t::encrypt(self, nonce, aad, buf)
            }
            fn encrypt_to(&self, nonce: &[u8; 12], aad: &[u8], input: &[u8], output: &mut [u8]) -> Result<[u8; 16], Error> {
                embassy_crypto::$t::encrypt_to(self, nonce, aad, input, output)
            }
            fn decrypt(&self, nonce: &[u8; 12], aad: &[u8], buf: &mut [u8], tag: &[u8; 16]) -> Result<(), Error> {
                embassy_crypto::$t::decrypt(self, nonce, aad, buf, tag)
            }
            fn decrypt_to(&self, nonce: &[u8; 12], aad: &[u8], input: &[u8], output: &mut [u8], tag: &[u8; 16]) -> Result<(), Error> {
                embassy_crypto::$t::decrypt_to(self, nonce, aad, input, output, tag)
            }
        }
    )*};
}
impl_aead!(
    Aes128Gcm,
    Aes256Gcm,
    ChaCha8Poly1305,
    ChaCha12Poly1305,
    ChaCha20Poly1305
);

/// Run a GCM or ChaCha-Poly1305 suite, in place and to a separate buffer,
/// on buffers that are not word aligned. Cases with a nonce that is not 12
/// bytes are skipped.
pub fn aead<A: Aead>(suite: &Suite<vectors::Aead>) -> Outcome {
    const MAX: usize = 1024;
    run(
        suite,
        |_, c| c.tc_id,
        |case| {
            let aead = A::new(case.key).ok_or("key rejected")?;
            let Ok(nonce) = <&[u8; 12]>::try_from(case.nonce) else {
                return Ok(Verdict::Skip);
            };
            let Ok(tag) = <&[u8; 16]>::try_from(case.tag) else {
                return Ok(Verdict::Skip);
            };
            if case.msg.len() > MAX {
                return Ok(Verdict::Skip);
            }
            // Offset by one byte: a DMA driver must cope with unaligned buffers.
            let mut buf = [0u8; MAX + 1];
            let buf = &mut buf[1..1 + case.ct.len()];
            let mut out = [0u8; MAX + 3];
            let out = &mut out[3..3 + case.ct.len()];

            // Every case: decrypt, in place and to a separate buffer.
            buf.copy_from_slice(case.ct);
            let accepted = aead.decrypt(nonce, case.aad, buf, tag).is_ok() && buf == case.msg;
            let accepted_to = aead.decrypt_to(nonce, case.aad, case.ct, out, tag).is_ok() && out == case.msg;
            if accepted != accepted_to {
                return Err("in-place and separate-buffer decrypt disagree");
            }
            if case.result != Expected::Valid {
                return judge(case.result, accepted);
            }
            if !accepted {
                return Err("valid ciphertext rejected");
            }

            // Valid cases: encrypt too.
            buf.copy_from_slice(case.msg);
            let t = aead.encrypt(nonce, case.aad, buf).map_err(|_| "encrypt failed")?;
            if buf != case.ct || t != *tag {
                return Err("ciphertext or tag mismatch");
            }
            let t = aead
                .encrypt_to(nonce, case.aad, case.msg, out)
                .map_err(|_| "encrypt_to failed")?;
            if out != case.ct || t != *tag {
                return Err("ciphertext or tag mismatch (separate buffers)");
            }
            let mut bad = *tag;
            bad[0] ^= 1;
            buf.copy_from_slice(case.ct);
            if aead.decrypt(nonce, case.aad, buf, &bad) != Err(Error::InvalidSignature) {
                return Err("modified tag accepted");
            }
            Ok(Verdict::Pass)
        },
    )
}

/// A CCM type of `embassy_crypto`.
pub trait Ccm {
    /// See `embassy_crypto::Aes128Ccm::new`. `None` if the key size is not accepted.
    fn new(key: &[u8]) -> Option<Self>
    where
        Self: Sized;
    /// See `embassy_crypto::Aes128Ccm::encrypt`.
    fn encrypt(&self, nonce: &[u8], aad: &[u8], buf: &mut [u8], tag: &mut [u8]) -> Result<(), Error>;
    /// See `embassy_crypto::Aes128Ccm::encrypt_to`.
    fn encrypt_to(
        &self,
        nonce: &[u8],
        aad: &[u8],
        input: &[u8],
        output: &mut [u8],
        tag: &mut [u8],
    ) -> Result<(), Error>;
    /// See `embassy_crypto::Aes128Ccm::decrypt`.
    fn decrypt(&self, nonce: &[u8], aad: &[u8], buf: &mut [u8], tag: &[u8]) -> Result<(), Error>;
    /// See `embassy_crypto::Aes128Ccm::decrypt_to`.
    fn decrypt_to(&self, nonce: &[u8], aad: &[u8], input: &[u8], output: &mut [u8], tag: &[u8]) -> Result<(), Error>;
}

macro_rules! impl_ccm {
    ($($t:ident),* $(,)?) => {$(
        impl Ccm for embassy_crypto::$t {
            fn new(key: &[u8]) -> Option<Self> {
                Some(embassy_crypto::$t::new(key.try_into().ok()?))
            }
            fn encrypt(&self, nonce: &[u8], aad: &[u8], buf: &mut [u8], tag: &mut [u8]) -> Result<(), Error> {
                embassy_crypto::$t::encrypt(self, nonce, aad, buf, tag)
            }
            fn encrypt_to(&self, nonce: &[u8], aad: &[u8], input: &[u8], output: &mut [u8], tag: &mut [u8]) -> Result<(), Error> {
                embassy_crypto::$t::encrypt_to(self, nonce, aad, input, output, tag)
            }
            fn decrypt(&self, nonce: &[u8], aad: &[u8], buf: &mut [u8], tag: &[u8]) -> Result<(), Error> {
                embassy_crypto::$t::decrypt(self, nonce, aad, buf, tag)
            }
            fn decrypt_to(&self, nonce: &[u8], aad: &[u8], input: &[u8], output: &mut [u8], tag: &[u8]) -> Result<(), Error> {
                embassy_crypto::$t::decrypt_to(self, nonce, aad, input, output, tag)
            }
        }
    )*};
}
impl_ccm!(Aes128Ccm, Aes256Ccm);

/// Run a CCM suite, in place and to a separate buffer, on buffers that are
/// not word aligned. Invalid nonce and tag sizes are part of the vectors: the
/// driver must reject them.
pub fn aes_ccm<C: Ccm>(suite: &Suite<vectors::Aead>) -> Outcome {
    const MAX: usize = 1024;
    run(
        suite,
        |_, c| c.tc_id,
        |case| {
            let ccm = C::new(case.key).ok_or("key rejected")?;
            if case.msg.len() > MAX || case.tag.len() > 16 {
                return Ok(Verdict::Skip);
            }
            // Offset by one byte: a DMA driver must cope with unaligned buffers.
            let mut buf = [0u8; MAX + 1];
            let buf = &mut buf[1..1 + case.ct.len()];
            let mut out = [0u8; MAX + 3];
            let out = &mut out[3..3 + case.ct.len()];

            buf.copy_from_slice(case.ct);
            let accepted = ccm.decrypt(case.nonce, case.aad, buf, case.tag).is_ok() && buf == case.msg;
            let accepted_to = ccm.decrypt_to(case.nonce, case.aad, case.ct, out, case.tag).is_ok() && out == case.msg;
            if accepted != accepted_to {
                return Err("in-place and separate-buffer decrypt disagree");
            }
            if case.result != Expected::Valid {
                return judge(case.result, accepted);
            }
            if !accepted {
                return Err("valid ciphertext rejected");
            }

            let mut tag = [0u8; 16];
            let tag = &mut tag[..case.tag.len()];
            buf.copy_from_slice(case.msg);
            ccm.encrypt(case.nonce, case.aad, buf, tag)
                .map_err(|_| "encrypt failed")?;
            if buf != case.ct || tag != case.tag {
                return Err("ciphertext or tag mismatch");
            }
            tag.fill(0);
            ccm.encrypt_to(case.nonce, case.aad, case.msg, out, tag)
                .map_err(|_| "encrypt_to failed")?;
            if out != case.ct || tag != case.tag {
                return Err("ciphertext or tag mismatch (separate buffers)");
            }
            tag[0] ^= 1;
            buf.copy_from_slice(case.ct);
            if ccm.decrypt(case.nonce, case.aad, buf, tag) != Err(Error::InvalidSignature) {
                return Err("modified tag accepted");
            }
            Ok(Verdict::Pass)
        },
    )
}

// =============================================================================
// Curves
// =============================================================================

/// Left-align a big-endian integer of any length into `N` bytes, or `None` if
/// it does not fit.
fn fixed<const N: usize>(bytes: &[u8]) -> Option<[u8; N]> {
    let start = bytes.iter().position(|&b| b != 0).unwrap_or(bytes.len());
    let bytes = &bytes[start..];
    if bytes.len() > N {
        return None;
    }
    let mut out = [0u8; N];
    out[N - bytes.len()..].copy_from_slice(bytes);
    Some(out)
}

macro_rules! curve_suites {
    ($mod:ident, $n:literal, $doc:literal) => {
        #[doc = $doc]
        pub mod $mod {
            use embassy_crypto::Error;
            use embassy_crypto::$mod::{Point, PublicKey, Scalar, SecretKey, Signature, SigningKey, VerifyingKey};

            use super::*;

            const N: usize = $n;

            /// A point from a test vector: an uncompressed SEC1 encoding, or
            /// nothing for the point at infinity.
            fn point(bytes: &[u8]) -> Result<Point, &'static str> {
                if bytes.is_empty() {
                    return Ok(Point::identity());
                }
                let sec1: &[u8; 2 * N + 1] = bytes.try_into().map_err(|_| "bad point length in vector")?;
                Point::from_sec1(sec1).map_err(|_| "vector point rejected")
            }

            fn scalar(bytes: &[u8]) -> Result<Scalar, &'static str> {
                let bytes: &[u8; N] = bytes.try_into().map_err(|_| "bad scalar length in vector")?;
                Scalar::from_bytes(bytes).map_err(|_| "vector scalar rejected")
            }

            /// Run the arithmetic suite: scalar field operations, point
            /// multiplication and addition including results at infinity, and
            /// the edge cases of parsing.
            pub fn arith(suite: &Suite<EcArith>) -> Outcome {
                run(
                    suite,
                    |i, _| i as u32,
                    |case| {
                        let a = scalar(case.a)?;
                        let b = scalar(case.b)?;
                        if a.add(&b) != scalar(case.a_plus_b)? {
                            return Err("scalar add mismatch");
                        }
                        if a.sub(&b) != scalar(case.a_minus_b)? {
                            return Err("scalar sub mismatch");
                        }
                        if a.mul(&b) != scalar(case.a_times_b)? {
                            return Err("scalar mul mismatch");
                        }
                        if a.invert() != Some(scalar(case.a_inv)?) {
                            return Err("scalar invert mismatch");
                        }
                        if a.to_bytes() != *case.a || a.as_bytes() != case.a {
                            return Err("scalar round trip mismatch");
                        }

                        let g = Point::generator();
                        let p = point(case.a_g)?;
                        let q = point(case.b_g)?;
                        if Point::mul_base(&a) != p {
                            return Err("base point multiplication mismatch");
                        }
                        if g.mul(&b) != q {
                            return Err("point multiplication mismatch");
                        }
                        if p.is_identity() || q.is_identity() {
                            return Err("vector point at infinity for a nonzero scalar");
                        }
                        if p.add(&q) != point(case.sum)? {
                            return Err("point addition mismatch");
                        }
                        if q.mul(&a) != point(case.a_times_b_g)? {
                            return Err("variable-base multiplication mismatch");
                        }
                        let expected = point(case.lincomb)?;
                        if Point::lincomb(&a, &g, &b, &q) != expected {
                            return Err("linear combination mismatch");
                        }
                        if Point::lincomb_vartime(&a, &g, &b, &q) != expected {
                            return Err("variable-time linear combination mismatch");
                        }
                        // The same sum with a negated term, and as separate operations.
                        let minus_b = Scalar::ZERO.sub(&b);
                        let minus_q = q.neg();
                        if Point::lincomb(&a, &g, &minus_b, &minus_q) != expected {
                            return Err("negated linear combination mismatch");
                        }
                        if Point::lincomb_vartime(&a, &g, &minus_b, &minus_q) != expected {
                            return Err("negated variable-time linear combination mismatch");
                        }
                        if g.mul(&a).add(&q.mul(&b)) != expected {
                            return Err("linear combination from separate operations mismatch");
                        }
                        let (Some(q_aff), Some(minus_q_aff)) = (q.to_affine(), minus_q.to_affine()) else {
                            return Err("negation of a finite point is infinity");
                        };
                        if minus_q_aff.x != q_aff.x || !minus_q.add(&q).is_identity() || g.mul(&minus_b) != minus_q {
                            return Err("point negation mismatch");
                        }
                        let Some(p_aff) = p.to_affine() else {
                            return Err("finite point converts to infinity");
                        };
                        if p.to_sec1().as_ref().map(|s| &s[..]) != Some(case.a_g)
                            || Point::from_xy(&p_aff.x, &p_aff.y) != Ok(p)
                        {
                            return Err("point round trip mismatch");
                        }
                        Ok(Verdict::Pass)
                    },
                )?;

                // Parsing and identities that need no vector.
                let suite_name = suite.name;
                let check = |ok: bool, what: &'static str| {
                    if ok {
                        Ok(())
                    } else {
                        Err(Failure {
                            suite: suite_name,
                            tc_id: u32::MAX,
                            what,
                        })
                    }
                };
                let g = Point::generator();
                let g_aff = g.to_affine().ok_or(Failure {
                    suite: suite_name,
                    tc_id: u32::MAX,
                    what: "generator is infinity",
                })?;
                check(
                    Point::from_xy(&g_aff.x, &g_aff.y) == Ok(g),
                    "generator not on curve",
                )?;
                let mut y = g_aff.y;
                y[N - 1] ^= 1;
                check(
                    Point::from_xy(&g_aff.x, &y) == Err(Error::InvalidKey),
                    "off-curve point accepted",
                )?;
                let mut sec1 = g.to_sec1().unwrap();
                sec1[0] = 0x02;
                check(Point::from_sec1(&sec1).is_err(), "compressed point tag accepted")?;
                check(
                    Scalar::from_bytes(&embassy_crypto::$mod::ORDER) == Err(Error::InvalidKey),
                    "scalar equal to the order accepted",
                )?;
                check(
                    Scalar::from_bytes(&[0xff; N]).is_err(),
                    "scalar above the order accepted",
                )?;
                check(Scalar::ZERO.invert().is_none(), "zero inverted")?;
                let inf = Point::identity();
                check(inf.is_identity() && !g.is_identity(), "is_identity mismatch")?;
                check(
                    inf.to_affine().is_none() && inf.to_sec1().is_none(),
                    "infinity has coordinates",
                )?;
                check(
                    inf == Point::identity() && inf != g,
                    "infinity comparison mismatch",
                )?;
                check(
                    Point::mul_base(&Scalar::ZERO).is_identity(),
                    "0 * G is not infinity",
                )?;
                check(g.mul(&Scalar::ZERO).is_identity(), "0 * P is not infinity")?;
                check(inf.add(&g) == g && g.add(&inf) == g, "P + infinity is not P")?;
                check(inf.add(&inf).is_identity(), "infinity + infinity is not infinity")?;
                check(inf.neg().is_identity(), "-infinity is not infinity")?;
                let one = Scalar::from_bytes(&{
                    let mut b = [0u8; N];
                    b[N - 1] = 1;
                    b
                })
                .unwrap();
                let two = one.add(&one);
                let three = two.add(&one);
                check(inf.mul(&one).is_identity(), "1 * infinity is not infinity")?;
                check(Point::mul_base(&one) == g, "1 * G is not G")?;
                check(g.mul(&one) == g, "1 * P is not P")?;
                let n_minus_1 = Scalar::ZERO.sub(&one);
                let minus_g = g.mul(&n_minus_1);
                check(!minus_g.is_identity(), "(n-1) * G is infinity")?;
                check(g.add(&minus_g).is_identity(), "G + (-G) is not infinity")?;
                check(g.add(&g) == Point::mul_base(&two), "G + G != 2G")?;
                check(g.add(&g).add(&g) == Point::mul_base(&three), "G + G + G != 3G")?;
                check(g.neg() == minus_g, "-G != (n-1) * G")?;
                check(g.neg().neg() == g, "--G != G")?;
                check(
                    Point::lincomb(&one, &g, &n_minus_1, &g).is_identity(),
                    "G - G through lincomb is not infinity",
                )?;
                check(
                    Point::lincomb_vartime(&one, &g, &n_minus_1, &g).is_identity(),
                    "G - G through lincomb_vartime is not infinity",
                )?;
                check(
                    Point::lincomb(&Scalar::ZERO, &g, &Scalar::ZERO, &g).is_identity(),
                    "0 * G + 0 * G through lincomb is not infinity",
                )?;
                check(
                    Point::lincomb_vartime(&Scalar::ZERO, &g, &Scalar::ZERO, &g).is_identity(),
                    "0 * G + 0 * G through lincomb_vartime is not infinity",
                )?;
                check(
                    Point::lincomb(&one, &g, &Scalar::ZERO, &g) == g
                        && Point::lincomb(&Scalar::ZERO, &g, &one, &g) == g,
                    "one-sided lincomb is not 1 * G",
                )?;
                check(
                    Point::lincomb_vartime(&one, &g, &Scalar::ZERO, &g) == g
                        && Point::lincomb_vartime(&Scalar::ZERO, &g, &one, &g) == g,
                    "one-sided lincomb_vartime is not 1 * G",
                )?;
                check(
                    Point::lincomb(&one, &inf, &one, &g) == g && Point::lincomb_vartime(&one, &g, &one, &inf) == g,
                    "lincomb with an infinity term is not the other term",
                )?;
                check(
                    Point::lincomb(&two, &g, &one, &g) == Point::mul_base(&three),
                    "2G + G through lincomb is not 3G",
                )?;
                check(
                    Point::lincomb_vartime(&one, &g, &two, &g) == Point::mul_base(&three),
                    "G + 2G through lincomb_vartime is not 3G",
                )?;
                Ok(Stats {
                    passed: suite.cases.len() as u32,
                    skipped: 0,
                })
            }

            /// Run the ECDH suite. Invalid cases are points off the curve, on
            /// the wrong curve or malformed, which must be rejected.
            pub fn ecdh(suite: &Suite<Dh>) -> Outcome {
                run(
                    suite,
                    |_, c| c.tc_id,
                    |case| {
                        let sk = fixed::<N>(case.private).and_then(|b| SecretKey::from_bytes(&b).ok());
                        let pk = <&[u8; 2 * N + 1]>::try_from(case.public)
                            .ok()
                            .and_then(|b| PublicKey::from_sec1(b).ok());
                        let (Some(sk), Some(pk)) = (sk, pk) else {
                            return judge(case.result, false);
                        };
                        let Ok(shared) = sk.diffie_hellman(&pk) else {
                            return judge(case.result, false);
                        };
                        if shared.as_bytes() != case.shared {
                            return Err("shared secret mismatch");
                        }
                        if case.result == Expected::Valid {
                            // The peer point validates, and so does our own public key.
                            Point::try_from(pk).map_err(|_| "valid peer point rejected")?;
                            let own = sk.public_key().map_err(|_| "public key derivation failed")?;
                            Point::try_from(own).map_err(|_| "derived public key not on curve")?;
                            if PublicKey::from_sec1(&own.to_sec1()) != Ok(own) {
                                return Err("public key round trip mismatch");
                            }
                            if SecretKey::from_bytes(&sk.to_bytes()).map(|k| k.to_bytes()) != Ok(sk.to_bytes()) {
                                return Err("secret key round trip mismatch");
                            }
                        }
                        judge(case.result, true)
                    },
                )
            }

            /// Run the point decompression suite: compressed SEC1 round trips
            /// of the arithmetic vectors' points, both roots of each X
            /// coordinate, and rejection of malformed encodings.
            pub fn decompress(suite: &Suite<EcArith>) -> Outcome {
                let stats = run(
                    suite,
                    |i, _| i as u32,
                    |case| {
                        for bytes in [case.a_g, case.b_g, case.sum, case.a_times_b_g, case.lincomb] {
                            if bytes.is_empty() {
                                continue;
                            }
                            let sec1: &[u8; 2 * N + 1] = bytes.try_into().map_err(|_| "bad point length in vector")?;
                            let pk = PublicKey::from_sec1(sec1).map_err(|_| "vector point rejected")?;
                            let enc = pk.to_sec1_compressed();
                            if enc[0] != 0x02 | (sec1[2 * N] & 1) || enc[1..] != sec1[1..1 + N] {
                                return Err("compression mismatch");
                            }
                            if PublicKey::from_sec1_compressed(&enc) != Ok(pk) {
                                return Err("public key decompression mismatch");
                            }
                            let vk = VerifyingKey::from_sec1(sec1).map_err(|_| "vector point rejected")?;
                            if VerifyingKey::from_sec1_compressed(&enc).map(|k| k.to_sec1()) != Ok(vk.to_sec1()) {
                                return Err("verifying key decompression mismatch");
                            }

                            let mut other = enc;
                            other[0] ^= 1;
                            let neg = PublicKey::from_sec1_compressed(&other).map_err(|_| "other root rejected")?;
                            if neg.x() != pk.x() || neg.y() == pk.y() || neg.to_sec1_compressed() != other {
                                return Err("other root mismatch");
                            }
                        }
                        Ok(Verdict::Pass)
                    },
                )?;

                let reject = |enc: &[u8; N + 1], what: &'static str| {
                    if PublicKey::from_sec1_compressed(enc) == Err(Error::InvalidKey)
                        && VerifyingKey::from_sec1_compressed(enc).is_err()
                    {
                        Ok(())
                    } else {
                        Err(Failure {
                            suite: suite.name,
                            tc_id: u32::MAX,
                            what,
                        })
                    }
                };
                // A valid X coordinate behind each bad tag.
                let mut enc = [0u8; N + 1];
                enc[1..].copy_from_slice(&suite.cases[0].a_g[1..1 + N]);
                for tag in [0x00, 0x01, 0x04, 0x06, 0x07, 0xff] {
                    enc[0] = tag;
                    reject(&enc, "bad tag accepted")?;
                }
                // x >= p.
                let mut enc = [0xffu8; N + 1];
                enc[0] = 0x02;
                reject(&enc, "x out of range accepted")?;
                // x = 1 gives a non-residue on P-256 and P-384.
                let mut enc = [0u8; N + 1];
                enc[0] = 0x02;
                enc[N] = 1;
                reject(&enc, "x not on curve accepted")?;
                Ok(stats)
            }

            /// Run the ECDSA suite: verification against the vectors, plus a
            /// sign-and-verify round trip through the signing API.
            pub fn ecdsa(suite: &Suite<Ecdsa>) -> Outcome {
                let stats = run(
                    suite,
                    |_, c| c.tc_id,
                    |case| {
                        let vk = <&[u8; 2 * N + 1]>::try_from(case.public)
                            .ok()
                            .and_then(|b| VerifyingKey::from_sec1(b).ok())
                            .ok_or("vector public key rejected")?;
                        let digest: &[u8; N] = case
                            .digest
                            .try_into()
                            .map_err(|_| "bad digest length in vector")?;
                        let sig = <&[u8; 2 * N]>::try_from(case.sig)
                            .ok()
                            .and_then(|b| Signature::from_bytes(b).ok());
                        let Some(sig) = sig else {
                            return judge(case.result, false);
                        };
                        if sig.to_bytes() != *case.sig {
                            return Err("signature round trip mismatch");
                        }
                        judge(case.result, vk.verify_prehash(digest, &sig).is_ok())
                    },
                )?;

                let fail = |what| Failure {
                    suite: suite.name,
                    tc_id: u32::MAX,
                    what,
                };
                let sk = SigningKey::generate().map_err(|_| fail("key generation failed"))?;
                let vk = sk
                    .verifying_key()
                    .map_err(|_| fail("verifying key derivation failed"))?;
                Point::try_from(vk).map_err(|_| fail("derived verifying key not on curve"))?;
                let digest: &[u8; N] = suite.cases[0].digest.try_into().unwrap();
                let sig = sk.sign_prehash(digest).map_err(|_| fail("signing failed"))?;
                vk.verify_prehash(digest, &sig)
                    .map_err(|_| fail("own signature does not verify"))?;
                // Signatures are randomized: a second one differs and also verifies.
                let sig2 = sk.sign_prehash(digest).map_err(|_| fail("signing failed"))?;
                if sig2 == sig {
                    return Err(fail("two signatures of the same digest are equal"));
                }
                vk.verify_prehash(digest, &sig2)
                    .map_err(|_| fail("own signature does not verify"))?;
                let mut other = *digest;
                other[0] ^= 1;
                if vk.verify_prehash(&other, &sig) != Err(Error::InvalidSignature) {
                    return Err(fail("signature verifies for another digest"));
                }
                let mut bytes = sig.to_bytes();
                bytes[N + 3] ^= 1;
                let bad = Signature::from_bytes(&bytes).map_err(|_| fail("modified signature unparsable"))?;
                if vk.verify_prehash(digest, &bad) != Err(Error::InvalidSignature) {
                    return Err(fail("modified signature verifies"));
                }
                bytes[..N].fill(0);
                if Signature::from_bytes(&bytes).is_ok() {
                    return Err(fail("zero r accepted"));
                }
                let mut sec1 = vk.to_sec1();
                sec1[2 * N] ^= 1;
                let bad_vk = VerifyingKey::from_sec1(&sec1).unwrap();
                if bad_vk.verify_prehash(digest, &sig) != Err(Error::InvalidKey) {
                    return Err(fail("off-curve verifying key accepted"));
                }
                Ok(stats)
            }
        }
    };
}

curve_suites!(p256, 32, "P-256 suites.");
curve_suites!(p384, 48, "P-384 suites.");

/// X25519 suites.
pub mod x25519 {
    use embassy_crypto::x25519::{PublicKey, SecretKey};

    use super::*;

    /// Run the Diffie-Hellman suite. Acceptable cases are low-order or
    /// non-canonical peer keys: they may be rejected, or must give the listed
    /// shared secret.
    pub fn dh(suite: &Suite<Dh>) -> Outcome {
        run(
            suite,
            |_, c| c.tc_id,
            |case| {
                let private: &[u8; 32] = case
                    .private
                    .try_into()
                    .map_err(|_| "bad private key length in vector")?;
                let public: &[u8; 32] = case.public.try_into().map_err(|_| "bad public key length in vector")?;
                let sk = SecretKey::from_bytes(private);
                let pk = PublicKey::from_bytes(public);
                let Ok(shared) = sk.diffie_hellman(&pk) else {
                    return judge(case.result, false);
                };
                if shared.as_bytes() != case.shared {
                    return Err("shared secret mismatch");
                }
                judge(case.result, true)
            },
        )
    }

    /// Run the key generation suite, plus a two-party agreement.
    pub fn keygen(suite: &Suite<KeyPair>) -> Outcome {
        let stats = run(
            suite,
            |i, _| i as u32,
            |case| {
                let private: &[u8; 32] = case
                    .private
                    .try_into()
                    .map_err(|_| "bad private key length in vector")?;
                let sk = SecretKey::from_bytes(private);
                let pk = sk.public_key().map_err(|_| "public key derivation failed")?;
                if pk.as_bytes() != case.public {
                    return Err("public key mismatch");
                }
                if sk.to_bytes() != *private {
                    return Err("secret key round trip mismatch");
                }
                Ok(Verdict::Pass)
            },
        )?;

        let fail = |what| Failure {
            suite: suite.name,
            tc_id: u32::MAX,
            what,
        };
        let a = SecretKey::generate().map_err(|_| fail("key generation failed"))?;
        let b = SecretKey::generate().map_err(|_| fail("key generation failed"))?;
        let pa = a.public_key().map_err(|_| fail("public key derivation failed"))?;
        let pb = b.public_key().map_err(|_| fail("public key derivation failed"))?;
        let sab = a.diffie_hellman(&pb).map_err(|_| fail("agreement failed"))?;
        let sba = b.diffie_hellman(&pa).map_err(|_| fail("agreement failed"))?;
        if sab.as_bytes() != sba.as_bytes() {
            return Err(fail("shared secrets differ"));
        }
        if a.diffie_hellman(&PublicKey::from_bytes(&[0u8; 32])).is_ok() {
            return Err(fail("all-zero peer key accepted"));
        }
        Ok(stats)
    }
}

/// Ed25519 suites.
pub mod ed25519 {
    use embassy_crypto::ed25519::{Signature, SigningKey, VerifyingKey};

    use super::*;

    /// Run the verification suite. Signatures of the wrong length are
    /// rejected by the API's fixed-size parsing and count as rejected.
    pub fn verify(suite: &Suite<Eddsa>) -> Outcome {
        run(
            suite,
            |_, c| c.tc_id,
            |case| {
                let public: &[u8; 32] = case.public.try_into().map_err(|_| "bad public key length in vector")?;
                let vk = VerifyingKey::from_bytes(public);
                let Ok(sig) = <&[u8; 64]>::try_from(case.sig) else {
                    return judge(case.result, false);
                };
                let sig = Signature::from_bytes(sig);
                if sig.to_bytes() != *case.sig {
                    return Err("signature round trip mismatch");
                }
                judge(case.result, vk.verify(case.msg, &sig).is_ok())
            },
        )
    }

    /// Run the signing suite: key derivation and deterministic signatures
    /// against the vectors, plus a sign-and-verify round trip with a fresh key.
    pub fn sign(suite: &Suite<Sign>) -> Outcome {
        let stats = run(
            suite,
            |i, _| i as u32,
            |case| {
                let private: &[u8; 32] = case
                    .private
                    .try_into()
                    .map_err(|_| "bad private key length in vector")?;
                let sk = SigningKey::from_bytes(private);
                if sk.to_bytes() != *private {
                    return Err("signing key round trip mismatch");
                }
                let vk = sk.verifying_key().map_err(|_| "verifying key derivation failed")?;
                if vk.as_bytes() != case.public {
                    return Err("verifying key mismatch");
                }
                let msg = &MESSAGE[..case.msg_len];
                let sig = sk.sign(msg).map_err(|_| "signing failed")?;
                if sig.as_bytes() != case.sig {
                    return Err("signature mismatch");
                }
                vk.verify(msg, &sig).map_err(|_| "own signature does not verify")?;
                Ok(Verdict::Pass)
            },
        )?;

        let fail = |what| Failure {
            suite: suite.name,
            tc_id: u32::MAX,
            what,
        };
        let sk = SigningKey::generate().map_err(|_| fail("key generation failed"))?;
        let vk = sk
            .verifying_key()
            .map_err(|_| fail("verifying key derivation failed"))?;
        let msg = &MESSAGE[..100];
        let sig = sk.sign(msg).map_err(|_| fail("signing failed"))?;
        vk.verify(msg, &sig)
            .map_err(|_| fail("own signature does not verify"))?;
        let sig2 = sk.sign(msg).map_err(|_| fail("signing failed"))?;
        if sig2 != sig {
            return Err(fail("signatures are not deterministic"));
        }
        if vk.verify(&MESSAGE[..101], &sig) != Err(Error::InvalidSignature) {
            return Err(fail("signature verifies for another message"));
        }
        let mut bytes = sig.to_bytes();
        bytes[40] ^= 1;
        if vk.verify(msg, &Signature::from_bytes(&bytes)) != Err(Error::InvalidSignature) {
            return Err(fail("modified signature verifies"));
        }
        let other = SigningKey::generate().map_err(|_| fail("key generation failed"))?;
        let other_vk = other
            .verifying_key()
            .map_err(|_| fail("verifying key derivation failed"))?;
        if other_vk.verify(msg, &sig) != Err(Error::InvalidSignature) {
            return Err(fail("signature verifies under another key"));
        }
        // Not a point on the curve: for y = 2, x^2 = (y^2 - 1) / (d y^2 + 1) is not a square.
        let mut bad = [0u8; 32];
        bad[0] = 2;
        if VerifyingKey::from_bytes(&bad).verify(msg, &sig) != Err(Error::InvalidKey) {
            return Err(fail("undecodable verifying key accepted"));
        }
        Ok(stats)
    }
}

// =============================================================================
// ML-KEM
// =============================================================================

/// ML-KEM-768 suites.
pub mod ml_kem {
    use embassy_crypto::ml_kem::{Ciphertext, DecapsulationKey, EncapsulationKey};

    use super::*;

    /// Run the key generation suite: key pairs from the seeds, checked against
    /// both halves of the vector, plus a generated pair that encapsulates to
    /// itself and back through the expanded serialization.
    pub fn keygen(suite: &Suite<KemKeyGen>) -> Outcome {
        let stats = run(
            suite,
            |_, c| c.tc_id,
            |case| {
                let Ok(seed) = <&[u8; DecapsulationKey::SEED_SIZE]>::try_from(case.seed) else {
                    return judge(case.result, false);
                };
                let Ok(dk) = DecapsulationKey::from_seed(seed) else {
                    return judge(case.result, false);
                };
                if dk.encapsulation_key().as_bytes() != case.ek {
                    return Err("encapsulation key mismatch");
                }
                if dk.to_bytes() != case.dk {
                    return Err("decapsulation key mismatch");
                }
                judge(case.result, true)
            },
        )?;

        let fail = |what| Failure {
            suite: suite.name,
            tc_id: u32::MAX,
            what,
        };

        // A generated pair: the encapsulation key embedded in the
        // decapsulation key is the one that encapsulates to it.
        let dk = DecapsulationKey::generate().map_err(|_| fail("key generation failed"))?;
        let ek = dk.encapsulation_key();
        let (ct, ss) = ek.encapsulate().map_err(|_| fail("encapsulation failed"))?;
        let ss2 = dk.decapsulate(&ct).map_err(|_| fail("decapsulation failed"))?;
        if ss.as_bytes() != ss2.as_bytes() {
            return Err(fail("shared secrets differ"));
        }

        // The expanded serialization round trips, and a tampered ciphertext
        // decapsulates to the implicit rejection secret rather than to `ss`.
        let loaded = DecapsulationKey::from_bytes(&dk.to_bytes());
        let reloaded = loaded.decapsulate(&ct).map_err(|_| fail("reloaded key rejected"))?;
        if reloaded.as_bytes() != ss.as_bytes() {
            return Err(fail("reloaded key decapsulates differently"));
        }
        let mut tampered = ct.to_bytes();
        tampered[0] ^= 1;
        let rejected = loaded
            .decapsulate(&Ciphertext::from_bytes(&tampered))
            .map_err(|_| fail("decapsulation failed"))?;
        if rejected.as_bytes() == ss.as_bytes() {
            return Err(fail("tampered ciphertext decapsulated to the shared secret"));
        }
        Ok(stats)
    }

    /// Run the encapsulation suite: `c` and `k` against the vectors with `m`
    /// as the explicit randomness, and rejection of the malformed
    /// encapsulation keys the vectors carry.
    pub fn encaps(suite: &Suite<KemEncaps>) -> Outcome {
        run(
            suite,
            |_, c| c.tc_id,
            |case| {
                let (Ok(m), Ok(ek)) = (
                    <&[u8; 32]>::try_from(case.m),
                    <&[u8; EncapsulationKey::KEY_SIZE]>::try_from(case.ek),
                ) else {
                    return judge(case.result, false);
                };
                let Ok((ct, ss)) = EncapsulationKey::from_bytes(ek).encapsulate_deterministic(m) else {
                    return judge(case.result, false);
                };
                if case.result != Expected::Valid {
                    return judge(case.result, true);
                }
                if ct.as_bytes() != case.c {
                    return Err("ciphertext mismatch");
                }
                if ss.as_bytes() != case.k {
                    return Err("shared secret mismatch");
                }
                Ok(Verdict::Pass)
            },
        )
    }

    /// Run the decapsulation suite, from a seed or from an expanded key.
    /// Malformed seeds, keys and ciphertexts are part of the vectors: the
    /// fixed-size parsing and the key checks must reject them.
    pub fn decaps(suite: &Suite<KemDecaps>) -> Outcome {
        run(
            suite,
            |_, c| c.tc_id,
            |case| {
                let dk = if case.seed.is_empty() {
                    let Ok(bytes) = <&[u8; DecapsulationKey::KEY_SIZE]>::try_from(case.dk) else {
                        return judge(case.result, false);
                    };
                    DecapsulationKey::from_bytes(bytes)
                } else {
                    let Ok(seed) = <&[u8; DecapsulationKey::SEED_SIZE]>::try_from(case.seed) else {
                        return judge(case.result, false);
                    };
                    let Ok(dk) = DecapsulationKey::from_seed(seed) else {
                        return judge(case.result, false);
                    };
                    dk
                };
                let Ok(ct) = <&[u8; Ciphertext::CIPHERTEXT_SIZE]>::try_from(case.c) else {
                    return judge(case.result, false);
                };
                let Ok(ss) = dk.decapsulate(&Ciphertext::from_bytes(ct)) else {
                    return judge(case.result, false);
                };
                if case.result != Expected::Valid {
                    return judge(case.result, true);
                }
                if dk.encapsulation_key().as_bytes() != case.ek {
                    return Err("encapsulation key mismatch");
                }
                if ss.as_bytes() != case.k {
                    return Err("shared secret mismatch");
                }
                Ok(Verdict::Pass)
            },
        )
    }
}

// =============================================================================
// ML-DSA
// =============================================================================

/// ML-DSA-65 suites.
pub mod ml_dsa {
    use embassy_crypto::ml_dsa::{MAX_CONTEXT_SIZE, MU_SIZE, Signature, SigningKey, VerifyingKey};

    use super::*;

    /// Run the signing suite: deterministic signatures from the vectors'
    /// seeds, checked byte for byte, against the verifying key where the
    /// vector has one, and through the external-`μ` entry points where it
    /// carries `μ`. The driver draws hedged randomness itself, so a vector
    /// with an explicit `rnd` cannot be reproduced: its key signs hedged and
    /// the signature must verify. Malformed seeds and contexts must be
    /// rejected. Then a generated pair signs and verifies round trip.
    pub fn sign(suite: &Suite<DsaSign>) -> Outcome {
        let stats = run(
            suite,
            |_, c| c.tc_id,
            |case| {
                let Ok(seed) = <&[u8; SigningKey::SEED_SIZE]>::try_from(case.seed) else {
                    return judge(case.result, false);
                };
                let sk = SigningKey::from_seed(seed);
                let deterministic = case.rnd.is_empty();
                let mu = <&[u8; MU_SIZE]>::try_from(case.mu).ok();

                let signed = match (case.msg, mu, deterministic) {
                    (Some(msg), _, true) => sk.sign_deterministic(msg, case.ctx),
                    (Some(msg), _, false) => sk.sign_with_context(msg, case.ctx),
                    (None, Some(mu), true) => sk.sign_mu_deterministic(mu),
                    (None, Some(mu), false) => sk.sign_mu(mu),
                    (None, None, _) => return Err("neither msg nor mu"),
                };
                let Ok(sig) = signed else {
                    return judge(case.result, false);
                };
                if case.result != Expected::Valid {
                    return judge(case.result, true);
                }

                if deterministic {
                    if sig.as_bytes() != case.sig {
                        return Err("signature mismatch");
                    }
                    // `μ` is the message representative of `msg`: signing it
                    // directly gives the same signature.
                    if let (Some(_), Some(mu)) = (case.msg, mu) {
                        let via_mu = sk.sign_mu_deterministic(mu).map_err(|_| "external mu signing failed")?;
                        if via_mu != sig {
                            return Err("external mu signature mismatch");
                        }
                    }
                } else if case.pk.is_empty() {
                    return Err("hedged vector without a verifying key");
                }

                if let Ok(pk) = <&[u8; VerifyingKey::KEY_SIZE]>::try_from(case.pk) {
                    let vk = sk.verifying_key().map_err(|_| "verifying key derivation failed")?;
                    if vk.as_bytes() != pk {
                        return Err("verifying key mismatch");
                    }
                    let verified = match (case.msg, mu) {
                        (Some(msg), _) => vk.verify_with_context(msg, case.ctx, &sig),
                        (None, Some(mu)) => vk.verify_mu(mu, &sig),
                        (None, None) => unreachable!(),
                    };
                    if verified.is_err() {
                        return Err("own signature rejected");
                    }
                }
                Ok(Verdict::Pass)
            },
        )?;
        roundtrip(suite.name)?;
        Ok(stats)
    }

    /// A generated pair: hedged signatures differ and verify, under the right
    /// context and key only; deterministic signatures repeat; a tampered
    /// signature, message or `μ` is rejected with [`Error::InvalidSignature`];
    /// an overlong context is [`Error::InvalidInput`] on both sides; and the
    /// signing key survives its serialization as a seed.
    fn roundtrip(name: &'static str) -> Result<(), Failure> {
        let fail = |what| Failure {
            suite: name,
            tc_id: u32::MAX,
            what,
        };

        let sk = SigningKey::generate().map_err(|_| fail("key generation failed"))?;
        let vk = sk
            .verifying_key()
            .map_err(|_| fail("verifying key derivation failed"))?;
        let msg = b"embassy-crypto ML-DSA round trip";

        // Hedged: two signatures of the same message differ, and both verify.
        let sig = sk.sign(msg).map_err(|_| fail("signing failed"))?;
        vk.verify(msg, &sig).map_err(|_| fail("own signature rejected"))?;
        let sig2 = sk.sign(msg).map_err(|_| fail("signing failed"))?;
        if sig2 == sig {
            return Err(fail("two hedged signatures of the same message are equal"));
        }
        vk.verify(msg, &sig2).map_err(|_| fail("own signature rejected"))?;

        // Deterministic: the same signature twice.
        let det = sk
            .sign_deterministic(msg, &[])
            .map_err(|_| fail("deterministic signing failed"))?;
        let det2 = sk
            .sign_deterministic(msg, &[])
            .map_err(|_| fail("deterministic signing failed"))?;
        if det != det2 {
            return Err(fail("deterministic signatures differ"));
        }
        vk.verify(msg, &det)
            .map_err(|_| fail("own deterministic signature rejected"))?;

        if vk.verify(&msg[1..], &sig) != Err(Error::InvalidSignature) {
            return Err(fail("signature verified for another message"));
        }
        let mut tampered = sig.to_bytes();
        tampered[0] ^= 1;
        if vk.verify(msg, &Signature::from_bytes(&tampered)) != Err(Error::InvalidSignature) {
            return Err(fail("tampered signature verified"));
        }

        // Another key pair does not accept the signature.
        let other = SigningKey::generate()
            .and_then(|k| k.verifying_key())
            .map_err(|_| fail("key generation failed"))?;
        if other.verify(msg, &sig) != Err(Error::InvalidSignature) {
            return Err(fail("signature verified under another key"));
        }

        // Contexts: bound into the signature, and at most 255 bytes.
        let sig = sk
            .sign_with_context(msg, b"ctx")
            .map_err(|_| fail("signing with a context failed"))?;
        vk.verify_with_context(msg, b"ctx", &sig)
            .map_err(|_| fail("own signature rejected under its context"))?;
        if vk.verify(msg, &sig) != Err(Error::InvalidSignature) {
            return Err(fail("signature verified under another context"));
        }
        let long = [0u8; 256];
        if sk.sign_with_context(msg, &long).err() != Some(Error::InvalidInput) {
            return Err(fail("overlong context accepted by signing"));
        }
        if vk.verify_with_context(msg, &long, &sig) != Err(Error::InvalidInput) {
            return Err(fail("overlong context accepted by verification"));
        }
        let max = [0u8; MAX_CONTEXT_SIZE];
        let sig = sk
            .sign_with_context(msg, &max)
            .map_err(|_| fail("signing with a 255-byte context failed"))?;
        vk.verify_with_context(msg, &max, &sig)
            .map_err(|_| fail("own signature rejected under a 255-byte context"))?;

        // External `μ`: verifies for its own `μ` only, and a tampered
        // signature is rejected.
        let mu = [0x5a; MU_SIZE];
        let sig = sk.sign_mu(&mu).map_err(|_| fail("external mu signing failed"))?;
        vk.verify_mu(&mu, &sig)
            .map_err(|_| fail("own external mu signature rejected"))?;
        let mut other_mu = mu;
        other_mu[MU_SIZE - 1] ^= 1;
        if vk.verify_mu(&other_mu, &sig) != Err(Error::InvalidSignature) {
            return Err(fail("external mu signature verified for another mu"));
        }
        let mut tampered = sig.to_bytes();
        tampered[Signature::SIGNATURE_SIZE / 2] ^= 1;
        if vk.verify_mu(&mu, &Signature::from_bytes(&tampered)) != Err(Error::InvalidSignature) {
            return Err(fail("tampered external mu signature verified"));
        }

        let loaded = SigningKey::from_seed(&sk.to_seed());
        let sig = loaded.sign(msg).map_err(|_| fail("reloaded key rejected"))?;
        vk.verify(msg, &sig)
            .map_err(|_| fail("reloaded key signs for another verifying key"))?;

        Ok(())
    }

    /// Run the verification suite. Malformed keys, signatures and contexts
    /// are part of the vectors: the fixed-size parsing and the signature
    /// checks must reject them.
    pub fn verify(suite: &Suite<DsaVerify>) -> Outcome {
        run(
            suite,
            |_, c| c.tc_id,
            |case| {
                let (Ok(pk), Ok(sig)) = (
                    <&[u8; VerifyingKey::KEY_SIZE]>::try_from(case.pk),
                    <&[u8; Signature::SIGNATURE_SIZE]>::try_from(case.sig),
                ) else {
                    return judge(case.result, false);
                };
                let verified =
                    VerifyingKey::from_bytes(pk).verify_with_context(case.msg, case.ctx, &Signature::from_bytes(sig));
                judge(case.result, verified.is_ok())
            },
        )
    }
}

// =============================================================================
// Named suites
// =============================================================================

macro_rules! named {
    ($($(#[$meta:meta])* $name:ident => $f:expr;)*) => {$(
        $(#[$meta])*
        pub fn $name() -> Outcome {
            $f
        }
    )*};
}

named! {
    /// MD5 (generated).
    md5 => digest::<embassy_crypto::Md5>(&MD5);
    /// SHA-1 (generated).
    sha1 => digest::<embassy_crypto::Sha1>(&SHA1);
    /// SHA-224 (generated).
    sha224 => digest::<embassy_crypto::Sha224>(&SHA224);
    /// SHA-256 (generated).
    sha256 => digest::<embassy_crypto::Sha256>(&SHA256);
    /// SHA-384 (generated).
    sha384 => digest::<embassy_crypto::Sha384>(&SHA384);
    /// SHA-512 (generated).
    sha512 => digest::<embassy_crypto::Sha512>(&SHA512);
    /// SHA-512/224 (generated).
    sha512_224 => digest::<embassy_crypto::Sha512_224>(&SHA512_224);
    /// SHA-512/256 (generated).
    sha512_256 => digest::<embassy_crypto::Sha512_256>(&SHA512_256);
    /// SHA3-224 (generated).
    sha3_224 => digest::<embassy_crypto::Sha3_224>(&SHA3_224);
    /// SHA3-256 (generated).
    sha3_256 => digest::<embassy_crypto::Sha3_256>(&SHA3_256);
    /// SHA3-384 (generated).
    sha3_384 => digest::<embassy_crypto::Sha3_384>(&SHA3_384);
    /// SHA3-512 (generated).
    sha3_512 => digest::<embassy_crypto::Sha3_512>(&SHA3_512);
    /// SHAKE128 (generated).
    shake128 => xof::<embassy_crypto::Shake128>(&SHAKE128);
    /// SHAKE256 (generated).
    shake256 => xof::<embassy_crypto::Shake256>(&SHAKE256);

    /// HMAC-SHA-1 (Wycheproof `hmac_sha1_test`).
    hmac_sha1 => mac::<embassy_crypto::HmacSha1>(&HMAC_SHA1);
    /// HMAC-SHA-224 (Wycheproof `hmac_sha224_test`).
    hmac_sha224 => mac::<embassy_crypto::HmacSha224>(&HMAC_SHA224);
    /// HMAC-SHA-256 (Wycheproof `hmac_sha256_test`).
    hmac_sha256 => mac::<embassy_crypto::HmacSha256>(&HMAC_SHA256);
    /// HMAC-SHA-384 (Wycheproof `hmac_sha384_test`).
    hmac_sha384 => mac::<embassy_crypto::HmacSha384>(&HMAC_SHA384);
    /// HMAC-SHA-512 (Wycheproof `hmac_sha512_test`).
    hmac_sha512 => mac::<embassy_crypto::HmacSha512>(&HMAC_SHA512);
    /// HMAC-SHA-512/224 (Wycheproof `hmac_sha512_224_test`).
    hmac_sha512_224 => mac::<embassy_crypto::HmacSha512_224>(&HMAC_SHA512_224);
    /// HMAC-SHA-512/256 (Wycheproof `hmac_sha512_256_test`).
    hmac_sha512_256 => mac::<embassy_crypto::HmacSha512_256>(&HMAC_SHA512_256);
    /// HMAC-SHA3-224 (Wycheproof `hmac_sha3_224_test`).
    hmac_sha3_224 => mac::<embassy_crypto::HmacSha3_224>(&HMAC_SHA3_224);
    /// HMAC-SHA3-256 (Wycheproof `hmac_sha3_256_test`).
    hmac_sha3_256 => mac::<embassy_crypto::HmacSha3_256>(&HMAC_SHA3_256);
    /// HMAC-SHA3-384 (Wycheproof `hmac_sha3_384_test`).
    hmac_sha3_384 => mac::<embassy_crypto::HmacSha3_384>(&HMAC_SHA3_384);
    /// HMAC-SHA3-512 (Wycheproof `hmac_sha3_512_test`).
    hmac_sha3_512 => mac::<embassy_crypto::HmacSha3_512>(&HMAC_SHA3_512);

    /// Poly1305 (generated; includes the RFC 8439 section 2.5.2 vector).
    poly1305 => poly1305_mac(&POLY1305);
    /// HKDF-SHA-256 (Wycheproof `hkdf_sha256_test`).
    hkdf_sha256 => hkdf::<embassy_crypto::HkdfSha256>(&HKDF_SHA256);
    /// HKDF-SHA-384 (Wycheproof `hkdf_sha384_test`).
    hkdf_sha384 => hkdf::<embassy_crypto::HkdfSha384>(&HKDF_SHA384);

    /// AES-128 ECB (generated).
    aes128_ecb => aes_ecb::<embassy_crypto::Aes128>(&AES_ECB_128);
    /// AES-256 ECB (generated).
    aes256_ecb => aes_ecb::<embassy_crypto::Aes256>(&AES_ECB_256);
    /// AES-128 CBC (Wycheproof `aes_cbc_pkcs5_test`).
    aes128_cbc => aes_cbc::<embassy_crypto::Aes128CbcEncrypt, embassy_crypto::Aes128CbcDecrypt>(&AES_CBC_128);
    /// AES-256 CBC (Wycheproof `aes_cbc_pkcs5_test`).
    aes256_cbc => aes_cbc::<embassy_crypto::Aes256CbcEncrypt, embassy_crypto::Aes256CbcDecrypt>(&AES_CBC_256);
    /// AES-128 CTR (generated).
    aes128_ctr => aes_ctr::<embassy_crypto::Aes128Ctr>(&AES_CTR_128);
    /// AES-256 CTR (generated).
    aes256_ctr => aes_ctr::<embassy_crypto::Aes256Ctr>(&AES_CTR_256);
    /// AES-128 GCM (Wycheproof `aes_gcm_test`).
    aes128_gcm => aead::<embassy_crypto::Aes128Gcm>(&AES_GCM_128);
    /// AES-256 GCM (Wycheproof `aes_gcm_test`).
    aes256_gcm => aead::<embassy_crypto::Aes256Gcm>(&AES_GCM_256);
    /// ChaCha8 (generated).
    chacha8 => chacha::<embassy_crypto::ChaCha8>(&CHACHA8);
    /// ChaCha12 (generated).
    chacha12 => chacha::<embassy_crypto::ChaCha12>(&CHACHA12);
    /// ChaCha20 (generated).
    chacha20 => chacha::<embassy_crypto::ChaCha20>(&CHACHA20);
    /// ChaCha20 with the original DJB layout, 64-bit nonce and counter (generated).
    chacha20_djb => chacha_djb::<embassy_crypto::ChaCha20Djb>(&CHACHA20_DJB);
    /// OpenSSH `chacha20-poly1305@openssh.com` packet handling (generated).
    openssh_chacha20_poly1305 => openssh(&OPENSSH_CHACHA20_POLY1305);

    /// ChaCha8-Poly1305 (generated).
    chacha8_poly1305 => aead::<embassy_crypto::ChaCha8Poly1305>(&CHACHA8_POLY1305);
    /// ChaCha12-Poly1305 (generated).
    chacha12_poly1305 => aead::<embassy_crypto::ChaCha12Poly1305>(&CHACHA12_POLY1305);
    /// ChaCha20-Poly1305 (Wycheproof `chacha20_poly1305_test`).
    chacha20_poly1305 => aead::<embassy_crypto::ChaCha20Poly1305>(&CHACHA20_POLY1305);
    /// AES-128 CCM (Wycheproof `aes_ccm_test`, plus generated cases with a long AAD).
    aes128_ccm => aes_ccm::<embassy_crypto::Aes128Ccm>(&AES_CCM_128);
    /// AES-256 CCM (Wycheproof `aes_ccm_test`).
    aes256_ccm => aes_ccm::<embassy_crypto::Aes256Ccm>(&AES_CCM_256);
    /// AES-128 CMAC (Wycheproof `aes_cmac_test`).
    aes128_cmac => mac::<embassy_crypto::Aes128Cmac>(&AES_CMAC_128);
    /// AES-256 CMAC (Wycheproof `aes_cmac_test`).
    aes256_cmac => mac::<embassy_crypto::Aes256Cmac>(&AES_CMAC_256);

    /// P-256 arithmetic (generated).
    p256_arith => p256::arith(&P256_ARITH);
    /// P-256 ECDH (Wycheproof `ecdh_secp256r1_ecpoint_test`).
    p256_ecdh => p256::ecdh(&P256_ECDH);
    /// P-256 ECDSA (Wycheproof `ecdsa_secp256r1_sha256_p1363_test`).
    p256_ecdsa => p256::ecdsa(&P256_ECDSA);
    /// P-256 compressed SEC1 point decompression (generated).
    p256_decompress => p256::decompress(&P256_ARITH);
    /// P-384 arithmetic (generated).
    p384_arith => p384::arith(&P384_ARITH);
    /// P-384 ECDH (Wycheproof `ecdh_secp384r1_ecpoint_test`).
    p384_ecdh => p384::ecdh(&P384_ECDH);
    /// P-384 ECDSA (Wycheproof `ecdsa_secp384r1_sha384_p1363_test`).
    p384_ecdsa => p384::ecdsa(&P384_ECDSA);
    /// P-384 compressed SEC1 point decompression (generated).
    p384_decompress => p384::decompress(&P384_ARITH);

    /// X25519 (Wycheproof `x25519_test`).
    x25519_dh => x25519::dh(&X25519);
    /// X25519 key generation (generated).
    x25519_keygen => x25519::keygen(&X25519_KEYGEN);

    /// Ed25519 verification (Wycheproof `ed25519_test`).
    ed25519_verify => ed25519::verify(&ED25519);
    /// Ed25519 key derivation and signing (generated).
    ed25519_sign => ed25519::sign(&ED25519_SIGN);

    /// ML-KEM-768 key generation (Wycheproof `mlkem_768_keygen_seed_test`).
    mlkem_768_keygen => ml_kem::keygen(&MLKEM_768_KEYGEN);
    /// ML-KEM-768 encapsulation (Wycheproof `mlkem_768_encaps_test`).
    mlkem_768_encaps => ml_kem::encaps(&MLKEM_768_ENCAPS);
    /// ML-KEM-768 decapsulation (Wycheproof `mlkem_768_test`).
    mlkem_768_decaps => ml_kem::decaps(&MLKEM_768_DECAPS);
    /// ML-KEM-768 decapsulation from an expanded key (Wycheproof `mlkem_768_semi_expanded_decaps_test`).
    mlkem_768_decaps_expanded => ml_kem::decaps(&MLKEM_768_DECAPS_EXPANDED);

    /// ML-DSA-65 signing from a seed (Wycheproof `mldsa_65_sign_seed_test`).
    mldsa_65_sign_seed => ml_dsa::sign(&MLDSA_65_SIGN_SEED);
    /// ML-DSA-65 verification (Wycheproof `mldsa_65_verify_test`).
    mldsa_65_verify => ml_dsa::verify(&MLDSA_65_VERIFY);
}
