use core::convert::Infallible;

use embassy_crypto::driver::{MlDsa65Signature, MlDsa65SigningKey, MlDsa65VerifyingKey};
use embassy_crypto::{Error, rng_fill_bytes};
use ml_dsa::signature::rand_core::{TryCryptoRng, TryRng};
use ml_dsa::{EncodedSignature, EncodedVerifyingKey, ExpandedSigningKey, MlDsa65, Signature, VerifyingKey};

/// Longest context string of FIPS 204.
const MAX_CONTEXT_SIZE: usize = 255;

/// `ML-DSA.KeyGen_internal(ξ)`: the expanded signing key of the seed. Every
/// seed is valid, so there is nothing to check.
fn signing_key(sk: &MlDsa65SigningKey) -> ExpandedSigningKey<MlDsa65> {
    ExpandedSigningKey::from_seed(&sk.0.into())
}

fn verifying_key(pk: &MlDsa65VerifyingKey) -> Result<VerifyingKey<MlDsa65>, Error> {
    let bytes = EncodedVerifyingKey::<MlDsa65>::try_from(&pk.0[..]).map_err(|_| Error::InvalidInput)?;
    Ok(VerifyingKey::decode(&bytes))
}

/// `sigDecode` with the checks of FIPS 204 Algorithms 21 and 8: the hint
/// encoding and the norm of `z`.
fn signature(sig: &MlDsa65Signature) -> Result<Signature<MlDsa65>, Error> {
    let bytes = EncodedSignature::<MlDsa65>::try_from(&sig.0[..]).map_err(|_| Error::InvalidInput)?;
    Signature::decode(&bytes).ok_or(Error::InvalidSignature)
}

fn encode(sig: &Signature<MlDsa65>) -> MlDsa65Signature {
    MlDsa65Signature(sig.encode().into())
}

/// The source of the signing randomness `rnd`, served to the crate through
/// its RNG interface: the randomized entry points report a failed rejection
/// loop as an error, where `sign_mu_deterministic` panics, so both variants
/// go through them.
enum Rnd {
    /// Hedged: fresh bytes from the registered [`embassy_crypto::driver::Rng`].
    Rng,
    /// Deterministic: all zero.
    Zero,
}

impl Rnd {
    fn new(deterministic: bool) -> Self {
        if deterministic { Self::Zero } else { Self::Rng }
    }
}

impl TryRng for Rnd {
    type Error = Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Infallible> {
        let mut b = [0u8; 4];
        self.try_fill_bytes(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }

    fn try_next_u64(&mut self) -> Result<u64, Infallible> {
        let mut b = [0u8; 8];
        self.try_fill_bytes(&mut b)?;
        Ok(u64::from_le_bytes(b))
    }

    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Infallible> {
        match self {
            Self::Rng => rng_fill_bytes(dst),
            Self::Zero => dst.fill(0),
        }
        Ok(())
    }
}

impl TryCryptoRng for Rnd {}

struct Driver;

impl embassy_crypto::driver::MlDsa65 for Driver {
    fn public_key(sk: &MlDsa65SigningKey) -> Result<MlDsa65VerifyingKey, Error> {
        Ok(MlDsa65VerifyingKey(signing_key(sk).verifying_key().encode().into()))
    }

    fn sign(sk: &MlDsa65SigningKey, ctx: &[u8], msg: &[u8], deterministic: bool) -> Result<MlDsa65Signature, Error> {
        if ctx.len() > MAX_CONTEXT_SIZE {
            return Err(Error::InvalidInput);
        }
        // With the context length checked and `Rnd` infallible, the only
        // failure left is a rejection loop that ran out of attempts, which no
        // realistic input causes.
        let sig = signing_key(sk)
            .sign_randomized(msg, ctx, &mut Rnd::new(deterministic))
            .map_err(|_| Error::InvalidInput)?;
        Ok(encode(&sig))
    }

    fn sign_mu(sk: &MlDsa65SigningKey, mu: &[u8; 64], deterministic: bool) -> Result<MlDsa65Signature, Error> {
        let sig = signing_key(sk)
            .sign_mu_randomized(&(*mu).into(), &mut Rnd::new(deterministic))
            .map_err(|_| Error::InvalidInput)?;
        Ok(encode(&sig))
    }

    fn verify(pk: &MlDsa65VerifyingKey, ctx: &[u8], msg: &[u8], sig: &MlDsa65Signature) -> Result<(), Error> {
        if ctx.len() > MAX_CONTEXT_SIZE {
            return Err(Error::InvalidInput);
        }
        let vk = verifying_key(pk)?;
        let sig = signature(sig)?;
        if vk.verify_with_context(msg, ctx, &sig) {
            Ok(())
        } else {
            Err(Error::InvalidSignature)
        }
    }

    fn verify_mu(pk: &MlDsa65VerifyingKey, mu: &[u8; 64], sig: &MlDsa65Signature) -> Result<(), Error> {
        let vk = verifying_key(pk)?;
        let sig = signature(sig)?;
        if vk.verify_mu(&(*mu).into(), &sig) {
            Ok(())
        } else {
            Err(Error::InvalidSignature)
        }
    }
}

embassy_crypto::ml_dsa_65_impl!(Driver);
