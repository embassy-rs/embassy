#![no_std]
#![doc = include_str!("../README.md")]
#![warn(missing_docs)]

// The unit test binary links this crate's drivers, and they draw randomness
// through `embassy_crypto::rng_fill_bytes`, which resolves against a
// registration no Cargo feature provides. `embassy-crypto-test` registers one
// (its `TestRng`); cargo passes it to this target as a dev-dependency, but
// rustc links a crate only when something names it, so name it here.
#[cfg(test)]
use embassy_crypto_test as _;

#[cfg(any(
    feature = "embassy-crypto-md5",
    feature = "embassy-crypto-sha1",
    feature = "embassy-crypto-sha224",
    feature = "embassy-crypto-sha256",
    feature = "embassy-crypto-sha384",
    feature = "embassy-crypto-sha512",
    feature = "embassy-crypto-sha512-224",
    feature = "embassy-crypto-sha512-256",
    feature = "embassy-crypto-sha3-224",
    feature = "embassy-crypto-sha3-256",
    feature = "embassy-crypto-sha3-384",
    feature = "embassy-crypto-sha3-512",
    feature = "embassy-crypto-hmac-sha1",
    feature = "embassy-crypto-hmac-sha224",
    feature = "embassy-crypto-hmac-sha256",
    feature = "embassy-crypto-hmac-sha384",
    feature = "embassy-crypto-hmac-sha512",
    feature = "embassy-crypto-hmac-sha512-224",
    feature = "embassy-crypto-hmac-sha512-256",
    feature = "embassy-crypto-hmac-sha3-224",
    feature = "embassy-crypto-hmac-sha3-256",
    feature = "embassy-crypto-hmac-sha3-384",
    feature = "embassy-crypto-hmac-sha3-512",
    feature = "embassy-crypto-shake128",
    feature = "embassy-crypto-shake256",
))]
mod hash;

#[cfg(feature = "embassy-crypto-poly1305")]
mod poly1305;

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
mod aes;

#[cfg(any(feature = "embassy-crypto-aes128-ccm", feature = "embassy-crypto-aes256-ccm"))]
mod ccm;

#[cfg(any(
    feature = "embassy-crypto-p256-arith",
    feature = "embassy-crypto-p256-ecdh",
    feature = "embassy-crypto-p256-ecdsa",
    feature = "embassy-crypto-p384-arith",
    feature = "embassy-crypto-p384-ecdh",
    feature = "embassy-crypto-p384-ecdsa",
))]
mod ec;

#[cfg(any(
    feature = "embassy-crypto-chacha8",
    feature = "embassy-crypto-chacha12",
    feature = "embassy-crypto-chacha20",
    feature = "embassy-crypto-chacha8-poly1305",
    feature = "embassy-crypto-chacha12-poly1305",
    feature = "embassy-crypto-chacha20-poly1305",
    feature = "embassy-crypto-chacha20-djb",
))]
mod chacha;

#[cfg(feature = "embassy-crypto-x25519")]
mod x25519;

#[cfg(feature = "embassy-crypto-ed25519")]
mod ed25519;

#[cfg(feature = "embassy-crypto-ml-kem-768")]
mod ml_kem;

#[cfg(feature = "embassy-crypto-ml-dsa-65")]
mod ml_dsa;
