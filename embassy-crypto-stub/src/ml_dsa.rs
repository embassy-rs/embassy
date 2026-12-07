use embassy_crypto::Error;
use embassy_crypto::driver::{MlDsa65Signature, MlDsa65SigningKey, MlDsa65VerifyingKey};

struct Driver;

impl embassy_crypto::driver::MlDsa65 for Driver {
    fn public_key(_: &MlDsa65SigningKey) -> Result<MlDsa65VerifyingKey, Error> {
        unreachable!()
    }

    fn sign(_: &MlDsa65SigningKey, _: &[u8], _: &[u8], _: bool) -> Result<MlDsa65Signature, Error> {
        unreachable!()
    }

    fn sign_mu(_: &MlDsa65SigningKey, _: &[u8; 64], _: bool) -> Result<MlDsa65Signature, Error> {
        unreachable!()
    }

    fn verify(_: &MlDsa65VerifyingKey, _: &[u8], _: &[u8], _: &MlDsa65Signature) -> Result<(), Error> {
        unreachable!()
    }

    fn verify_mu(_: &MlDsa65VerifyingKey, _: &[u8; 64], _: &MlDsa65Signature) -> Result<(), Error> {
        unreachable!()
    }
}

embassy_crypto::ml_dsa_65_impl!(Driver);
