use embassy_crypto::Error;
use embassy_crypto::driver::{MlKem768Ciphertext, MlKem768DecapsulationKey, MlKem768EncapsulationKey};

struct Driver;

impl embassy_crypto::driver::MlKem768 for Driver {
    fn keygen(_: &[u8; 32], _: &[u8; 32]) -> Result<MlKem768DecapsulationKey, Error> {
        unreachable!()
    }

    fn encapsulate(_: &MlKem768EncapsulationKey, _: &[u8; 32]) -> Result<(MlKem768Ciphertext, [u8; 32]), Error> {
        unreachable!()
    }

    fn decapsulate(_: &MlKem768DecapsulationKey, _: &MlKem768Ciphertext) -> Result<[u8; 32], Error> {
        unreachable!()
    }
}

embassy_crypto::ml_kem_768_impl!(Driver);
