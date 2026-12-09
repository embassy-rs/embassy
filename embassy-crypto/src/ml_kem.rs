//! ML-KEM (FIPS 203), the key encapsulation mechanism built on module lattices.
//!
//! Only ML-KEM-768 (security category 3) is provided, by [`driver::MlKem768`].
//!
//! The holder of a [`DecapsulationKey`] publishes the [`EncapsulationKey`]
//! embedded in it. Anyone can then encapsulate a fresh [`SharedSecret`] to
//! that public key, getting a [`Ciphertext`] to send back; the holder
//! decapsulates it and recovers the same secret. The shared secret is not a
//! key: feed it to a KDF.
//!
//! # Example
//!
//! ```ignore
//! use embassy_crypto::ml_kem::DecapsulationKey;
//!
//! // The receiver.
//! let dk = DecapsulationKey::generate()?;
//! let ek = dk.encapsulation_key();
//! // ... publish ek, wait for a ciphertext ...
//!
//! // The sender, with `ek` in hand.
//! let (ct, ss) = ek.encapsulate()?;
//! // ... send ct ...
//!
//! // The receiver: `ss` exists on both sides now.
//! let ss = dk.decapsulate(&ct)?;
//! ```

use crate::driver::{self, MlKem768Ciphertext, MlKem768DecapsulationKey, MlKem768EncapsulationKey, RngImpl};
use crate::{Error, ct};

/// Size of `dk_PKE` in a decapsulation key, the offset of the embedded
/// encapsulation key: `384k` bytes, `k = 3` for ML-KEM-768.
const DK_PKE_SIZE: usize = 1152;

/// An ML-KEM-768 encapsulation key (`ek`), the public half of a key pair.
///
/// Load it with [`from_bytes`](Self::from_bytes); the key itself is checked
/// when it is used.
#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct EncapsulationKey(MlKem768EncapsulationKey);

impl EncapsulationKey {
    /// Size of the encapsulation key, in bytes.
    pub const KEY_SIZE: usize = 1184;

    /// Load an encapsulation key. Every 1184-byte string parses: the key is
    /// checked when used, and [`encapsulate`](Self::encapsulate) returns
    /// [`Error::InvalidKey`] for one that fails the modulus check of FIPS 203
    /// section 7.2.
    #[inline]
    pub fn from_bytes(bytes: &[u8; Self::KEY_SIZE]) -> Self {
        Self(MlKem768EncapsulationKey(*bytes))
    }

    /// The key bytes.
    #[inline]
    pub fn to_bytes(&self) -> [u8; Self::KEY_SIZE] {
        self.0.0
    }

    /// The key bytes.
    #[inline]
    pub fn as_bytes(&self) -> &[u8; Self::KEY_SIZE] {
        &self.0.0
    }

    /// Encapsulate a fresh shared secret to this key.
    ///
    /// The randomness is drawn from [`driver::RngImpl`].
    #[inline]
    pub fn encapsulate(&self) -> Result<(Ciphertext, SharedSecret), Error> {
        let mut m = [0u8; 32];
        RngImpl::fill_bytes(&mut m);
        self.encapsulate_deterministic(&m)
    }

    /// Encapsulate with the explicit randomness `m` (`ML-KEM.Encaps_internal`).
    ///
    /// `m` must be 32 fresh uniform bytes: reusing it for two encapsulations
    /// to the same key breaks the scheme. This is the entry point of
    /// known-answer tests and of callers that keep their own DRBG.
    #[inline]
    pub fn encapsulate_deterministic(&self, m: &[u8; 32]) -> Result<(Ciphertext, SharedSecret), Error> {
        let (ct, ss) = driver::MlKem768Impl::encapsulate(&self.0, m)?;
        Ok((Ciphertext(ct), SharedSecret(ss)))
    }
}

/// An ML-KEM-768 decapsulation key (`dk`), the private half of a key pair.
///
/// Zeroed on drop.
#[derive(Clone)]
pub struct DecapsulationKey(MlKem768DecapsulationKey);

impl DecapsulationKey {
    /// Size of the decapsulation key, in bytes.
    pub const KEY_SIZE: usize = 2400;

    /// Size of the seed of [`from_seed`](Self::from_seed), in bytes.
    pub const SEED_SIZE: usize = 64;

    /// Generate a fresh key pair from [`driver::RngImpl`].
    #[inline]
    pub fn generate() -> Result<Self, Error> {
        let mut seed = [0u8; Self::SEED_SIZE];
        RngImpl::fill_bytes(&mut seed);
        Self::from_seed(&seed)
    }

    /// Key generation from the 64-byte seed `d ‖ z` (`ML-KEM.KeyGen_internal`).
    ///
    /// Every seed gives a valid key pair. Use [`generate`](Self::generate)
    /// unless there is a reason to pick the seed: a known-answer test, or a
    /// DRBG the caller keeps itself.
    #[inline]
    pub fn from_seed(seed: &[u8; Self::SEED_SIZE]) -> Result<Self, Error> {
        let (d, z) = seed.split_at(32);
        let d: &[u8; 32] = d.try_into().map_err(|_| Error::InvalidInput)?;
        let z: &[u8; 32] = z.try_into().map_err(|_| Error::InvalidInput)?;
        Ok(Self(driver::MlKem768Impl::keygen(d, z)?))
    }

    /// Load a decapsulation key in the FIPS 203 serialization
    /// `dk_PKE ‖ ek ‖ H(ek) ‖ Z`.
    ///
    /// Every 2400-byte string parses: [`decapsulate`](Self::decapsulate)
    /// returns [`Error::InvalidKey`] for a key that fails the checks of FIPS
    /// 203 section 7.3.
    #[inline]
    pub fn from_bytes(bytes: &[u8; Self::KEY_SIZE]) -> Self {
        Self(MlKem768DecapsulationKey(*bytes))
    }

    /// The key bytes.
    #[inline]
    pub fn to_bytes(&self) -> [u8; Self::KEY_SIZE] {
        self.0.0
    }

    /// The encapsulation key of this pair, ready to publish.
    ///
    /// `dk` is `dk_PKE ‖ ek ‖ H(ek) ‖ Z` (`ML-KEM.KeyGen_internal`), so `ek`
    /// sits right after the `DK_PKE_SIZE` bytes of `dk_PKE`.
    #[inline]
    pub fn encapsulation_key(&self) -> EncapsulationKey {
        let mut ek = [0u8; EncapsulationKey::KEY_SIZE];
        ek.copy_from_slice(&self.0.0[DK_PKE_SIZE..DK_PKE_SIZE + EncapsulationKey::KEY_SIZE]);
        EncapsulationKey::from_bytes(&ek)
    }

    /// Decapsulate the shared secret of `ct` (`ML-KEM.Decaps`).
    ///
    /// FIPS 203 makes this operation total: a `ct` that does not decrypt under
    /// this key yields the implicit rejection secret instead of failing. The
    /// only error is a decapsulation key that fails the checks of FIPS 203
    /// section 7.3, reported as [`Error::InvalidKey`].
    #[inline]
    pub fn decapsulate(&self, ct: &Ciphertext) -> Result<SharedSecret, Error> {
        Ok(SharedSecret(driver::MlKem768Impl::decapsulate(&self.0, &ct.0)?))
    }
}

impl Drop for DecapsulationKey {
    #[inline]
    fn drop(&mut self) {
        ct::zeroize(&mut self.0.0);
    }
}

impl core::fmt::Debug for DecapsulationKey {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("DecapsulationKey(..)")
    }
}

/// An ML-KEM-768 ciphertext (`c`): an encapsulated shared secret, ready to send.
#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Ciphertext(MlKem768Ciphertext);

impl Ciphertext {
    /// Size of the ciphertext, in bytes.
    pub const CIPHERTEXT_SIZE: usize = 1088;

    /// Load a ciphertext. Every 1088-byte string is a ciphertext; one that was
    /// not produced by [`encapsulate`](EncapsulationKey::encapsulate) with the
    /// same key still decapsulates, to the implicit rejection secret.
    #[inline]
    pub fn from_bytes(bytes: &[u8; Self::CIPHERTEXT_SIZE]) -> Self {
        Self(MlKem768Ciphertext(*bytes))
    }

    /// The ciphertext bytes.
    #[inline]
    pub fn to_bytes(&self) -> [u8; Self::CIPHERTEXT_SIZE] {
        self.0.0
    }

    /// The ciphertext bytes.
    #[inline]
    pub fn as_bytes(&self) -> &[u8; Self::CIPHERTEXT_SIZE] {
        &self.0.0
    }
}

/// An ML-KEM-768 shared secret: 32 bytes, agreed on by both parties.
///
/// It is not a key: feed it to a KDF. Zeroed on drop.
pub struct SharedSecret([u8; 32]);

impl SharedSecret {
    /// Size of the shared secret, in bytes.
    pub const SECRET_SIZE: usize = 32;

    /// The raw shared secret.
    #[inline]
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl Drop for SharedSecret {
    #[inline]
    fn drop(&mut self) {
        ct::zeroize(&mut self.0);
    }
}

impl core::fmt::Debug for SharedSecret {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("SharedSecret(..)")
    }
}
