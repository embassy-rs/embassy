use embassy_crypto::Error;
use embassy_crypto::driver::{MlKem768Ciphertext, MlKem768DecapsulationKey, MlKem768EncapsulationKey};
// The expanded (FIPS 203) decapsulation key format: deprecated upstream in
// favour of the 64-byte seed, but it is the format that crosses this boundary.
#[allow(deprecated)]
use ml_kem::ExpandedKeyEncoding;
use ml_kem::array::Array;
use ml_kem::{Decapsulate, DecapsulationKey, EncapsulationKey, FromSeed, MlKem768};

struct Driver;

impl embassy_crypto::driver::MlKem768 for Driver {
    fn keygen(d: &[u8; 32], z: &[u8; 32]) -> Result<MlKem768DecapsulationKey, Error> {
        let mut seed = [0u8; 64];
        seed[..32].copy_from_slice(d);
        seed[32..].copy_from_slice(z);

        let (dk, _ek) = MlKem768::from_seed(&Array::from(seed));
        // The expanded form is what crosses the driver boundary; the crate
        // prefers the seed, but that is not reversible from an expanded key.
        #[allow(deprecated)]
        let expanded = dk.to_expanded_bytes();
        Ok(MlKem768DecapsulationKey(expanded.into()))
    }

    fn encapsulate(ek: &MlKem768EncapsulationKey, m: &[u8; 32]) -> Result<(MlKem768Ciphertext, [u8; 32]), Error> {
        let bytes = Array::try_from(&ek.0[..]).map_err(|_| Error::InvalidInput)?;
        // `new` runs the modulus check of FIPS 203 section 7.2.
        let ek = EncapsulationKey::<MlKem768>::new(&bytes).map_err(|_| Error::InvalidKey)?;
        let (ct, ss) = ek.encapsulate_deterministic(&Array::from(*m));
        Ok((MlKem768Ciphertext(ct.into()), ss.into()))
    }

    fn decapsulate(dk: &MlKem768DecapsulationKey, ct: &MlKem768Ciphertext) -> Result<[u8; 32], Error> {
        let bytes = Array::try_from(&dk.0[..]).map_err(|_| Error::InvalidInput)?;
        // `from_expanded_bytes` checks the embedded encapsulation key and its
        // hash, as FIPS 203 section 7.3 requires.
        #[allow(deprecated)]
        let dk = DecapsulationKey::<MlKem768>::from_expanded_bytes(&bytes).map_err(|_| Error::InvalidKey)?;
        let ct = Array::try_from(&ct.0[..]).map_err(|_| Error::InvalidInput)?;
        Ok(dk.decapsulate(&ct).into())
    }
}

embassy_crypto::ml_kem_768_impl!(Driver);
