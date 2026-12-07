//! ML-DSA (FIPS 204), the digital signature algorithm built on module lattices.
//!
//! Only ML-DSA-65 (security category 3) is provided, by [`driver::MlDsa65`],
//! and only pure ML-DSA: the message is signed as is, under an optional
//! context string of at most 255 bytes. Signing is hedged by default, mixing
//! fresh randomness from the registered [`driver::Rng`] into the signature.
//!
//! # Example
//!
//! ```ignore
//! use embassy_crypto::ml_dsa::SigningKey;
//!
//! let sk = SigningKey::generate()?;
//! let vk = sk.verifying_key()?;
//! let sig = sk.sign(b"hello")?;
//! vk.verify(b"hello", &sig)?;
//! ```

use crate::driver::{self, MlDsa65Signature, MlDsa65SigningKey, MlDsa65VerifyingKey, RngImpl};
use crate::{Error, ct};

/// Size of the message representative `μ` of the external-`μ` entry points,
/// in bytes.
pub const MU_SIZE: usize = 64;

/// Longest context string FIPS 204 allows, in bytes.
pub const MAX_CONTEXT_SIZE: usize = 255;

/// An ML-DSA-65 signing key, the private half of a key pair, held as its
/// 32-byte seed `ξ`.
///
/// The seed is the whole key: the driver derives the expanded key from it as
/// it signs. The expanded FIPS 204 encoding (`skEncode`, 4032 bytes) is not
/// supported, for import or export.
///
/// Zeroed on drop.
#[derive(Clone)]
pub struct SigningKey(MlDsa65SigningKey);

impl SigningKey {
    /// Size of the seed `ξ`, in bytes.
    pub const SEED_SIZE: usize = 32;

    /// Generate a fresh key pair from the registered [`driver::Rng`].
    pub fn generate() -> Result<Self, Error> {
        let mut seed = [0u8; Self::SEED_SIZE];
        RngImpl::fill_bytes(&mut seed);
        let sk = Self::from_seed(&seed);
        ct::zeroize(&mut seed);
        Ok(sk)
    }

    /// The key pair of the seed `ξ` (`ML-DSA.KeyGen_internal`).
    ///
    /// Every seed gives a valid key pair. Use [`generate`](Self::generate)
    /// for a fresh key; this is the way to load a stored one, and the entry
    /// point of known-answer tests and of callers that keep their own DRBG.
    pub fn from_seed(seed: &[u8; Self::SEED_SIZE]) -> Self {
        Self(MlDsa65SigningKey(*seed))
    }

    /// The seed `ξ`, the form in which to store the key.
    pub fn to_seed(&self) -> [u8; Self::SEED_SIZE] {
        self.0.0
    }

    /// The verifying key of this pair, ready to publish.
    ///
    /// The driver derives it from the seed: keep the result rather than
    /// calling this repeatedly.
    pub fn verifying_key(&self) -> Result<VerifyingKey, Error> {
        driver::MlDsa65Impl::public_key(&self.0).map(VerifyingKey)
    }

    /// Sign a message with an empty context string.
    ///
    /// The signature is hedged: randomness drawn from the registered [`driver::Rng`] is
    /// mixed in, so signing the same message twice gives different
    /// signatures.
    pub fn sign(&self, msg: &[u8]) -> Result<Signature, Error> {
        self.sign_with_context(msg, &[])
    }

    /// Sign a message under the context string `ctx`, at most
    /// [`MAX_CONTEXT_SIZE`] bytes.
    ///
    /// The signature is hedged, as with [`sign`](Self::sign).
    pub fn sign_with_context(&self, msg: &[u8], ctx: &[u8]) -> Result<Signature, Error> {
        driver::MlDsa65Impl::sign(&self.0, ctx, msg, false).map(Signature)
    }

    /// Sign a message under the context string `ctx` with the deterministic
    /// variant of FIPS 204: `rnd` is all zero, so the signature depends on
    /// the key, the message and the context only.
    ///
    /// This is the entry point of known-answer tests. Prefer the hedged
    /// [`sign_with_context`](Self::sign_with_context) otherwise: FIPS 204
    /// recommends it, as fresh randomness protects against fault and
    /// side-channel attacks that a repeatable signature exposes.
    pub fn sign_deterministic(&self, msg: &[u8], ctx: &[u8]) -> Result<Signature, Error> {
        driver::MlDsa65Impl::sign(&self.0, ctx, msg, true).map(Signature)
    }

    /// Sign the message representative `μ` computed by the caller (FIPS 204
    /// section 6.2, external `μ`), with hedging randomness from
    /// the registered [`driver::Rng`].
    ///
    /// `μ` is `SHAKE256(tr ‖ M′, 64)`, where `tr = SHAKE256(pk, 64)` and
    /// `M′ = 0 ‖ |ctx| ‖ ctx ‖ M` for pure ML-DSA.
    pub fn sign_mu(&self, mu: &[u8; MU_SIZE]) -> Result<Signature, Error> {
        driver::MlDsa65Impl::sign_mu(&self.0, mu, false).map(Signature)
    }

    /// Sign the message representative `μ` with the deterministic variant of
    /// FIPS 204 (`ML-DSA.Sign_internal` with an all-zero `rnd`); see
    /// [`sign_deterministic`](Self::sign_deterministic).
    pub fn sign_mu_deterministic(&self, mu: &[u8; MU_SIZE]) -> Result<Signature, Error> {
        driver::MlDsa65Impl::sign_mu(&self.0, mu, true).map(Signature)
    }
}

impl Drop for SigningKey {
    fn drop(&mut self) {
        ct::zeroize(&mut self.0.0);
    }
}

impl core::fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("SigningKey(..)")
    }
}

/// An ML-DSA-65 verifying key (`pk`), the public half of a key pair:
/// `ρ ‖ t1`, 1952 bytes.
#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct VerifyingKey(MlDsa65VerifyingKey);

impl VerifyingKey {
    /// Size of the verifying key, in bytes.
    pub const KEY_SIZE: usize = 1952;

    /// Load a verifying key. Every 1952-byte string is a verifying key.
    pub fn from_bytes(bytes: &[u8; Self::KEY_SIZE]) -> Self {
        Self(MlDsa65VerifyingKey(*bytes))
    }

    /// The key bytes.
    pub fn to_bytes(&self) -> [u8; Self::KEY_SIZE] {
        self.0.0
    }

    /// The key bytes.
    pub fn as_bytes(&self) -> &[u8; Self::KEY_SIZE] {
        &self.0.0
    }

    /// Verify the signature of a message made with an empty context string.
    ///
    /// Fails with [`Error::InvalidSignature`] if the signature does not
    /// verify, a malformed encoding included.
    pub fn verify(&self, msg: &[u8], signature: &Signature) -> Result<(), Error> {
        self.verify_with_context(msg, &[], signature)
    }

    /// Verify the signature of a message made under the context string `ctx`.
    ///
    /// Fails with [`Error::InvalidInput`] if `ctx` is longer than
    /// [`MAX_CONTEXT_SIZE`], and with [`Error::InvalidSignature`] if the
    /// signature does not verify.
    pub fn verify_with_context(&self, msg: &[u8], ctx: &[u8], signature: &Signature) -> Result<(), Error> {
        driver::MlDsa65Impl::verify(&self.0, ctx, msg, &signature.0)
    }

    /// Verify a signature of the message representative `μ` (FIPS 204
    /// section 6.2, external `μ`): see [`SigningKey::sign_mu`].
    pub fn verify_mu(&self, mu: &[u8; MU_SIZE], signature: &Signature) -> Result<(), Error> {
        driver::MlDsa65Impl::verify_mu(&self.0, mu, &signature.0)
    }
}

/// An ML-DSA-65 signature: `c̃ ‖ z ‖ h`, 3309 bytes.
#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Signature(MlDsa65Signature);

impl Signature {
    /// Size of the signature, in bytes.
    pub const SIGNATURE_SIZE: usize = 3309;

    /// Load a signature.
    ///
    /// Not validated here: a malformed hint encoding or an out-of-range `z`
    /// is rejected by verification.
    pub fn from_bytes(bytes: &[u8; Self::SIGNATURE_SIZE]) -> Self {
        Self(MlDsa65Signature(*bytes))
    }

    /// The signature bytes.
    pub fn to_bytes(&self) -> [u8; Self::SIGNATURE_SIZE] {
        self.0.0
    }

    /// The signature bytes.
    pub fn as_bytes(&self) -> &[u8; Self::SIGNATURE_SIZE] {
        &self.0.0
    }
}
