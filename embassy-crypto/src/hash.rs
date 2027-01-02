//! Hash functions and HMAC.

use crate::driver;

macro_rules! impl_digest {
    ($(#[$meta:meta])* $name:ident, $drv:ident, $ctx:ident, $size:literal) => {
        $(#[$meta])*
        ///
        /// Served by the driver registered for it; see [`driver`].
        ///
        /// # Example
        ///
        /// ```ignore
        #[doc = concat!("let digest = ", stringify!($name), "::digest(b\"hello world\");")]
        ///
        /// // Or incrementally:
        #[doc = concat!("let mut hasher = ", stringify!($name), "::new();")]
        /// hasher.update(b"hello ");
        /// hasher.update(b"world");
        /// assert_eq!(hasher.finalize(), digest);
        /// ```
        #[derive(Clone)]
        pub struct $name {
            ctx: driver::$ctx,
        }

        impl $name {
            /// Size of the digest, in bytes.
            pub const OUTPUT_SIZE: usize = $size;

            /// Start a new hash computation.
            #[inline]
            pub fn new() -> Self {
                Self {
                    ctx: driver::$drv::init(),
                }
            }

            /// Absorb `data`.
            #[inline]
            pub fn update(&mut self, data: &[u8]) {
                driver::$drv::update(&mut self.ctx, data);
            }

            /// Finish the computation and return the digest.
            #[inline]
            pub fn finalize(self) -> [u8; $size] {
                let mut out = [0u8; $size];
                driver::$drv::finalize(self.ctx, &mut out);
                out
            }

            /// Compute the digest of `data` in one call.
            #[inline]
            pub fn digest(data: &[u8]) -> [u8; $size] {
                let mut h = Self::new();
                h.update(data);
                h.finalize()
            }
        }

        impl Default for $name {
            #[inline]
            fn default() -> Self {
                Self::new()
            }
        }

        impl core::fmt::Debug for $name {
            #[inline]
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.debug_struct(stringify!($name)).finish_non_exhaustive()
            }
        }
    };
}

macro_rules! impl_hmac {
    ($(#[$meta:meta])* $name:ident, $drv:ident, $ctx:ident, $size:literal) => {
        $(#[$meta])*
        ///
        /// Keys of any length are accepted. Served by the driver registered for
        /// it; see [`driver`].
        ///
        /// # Example
        ///
        /// ```ignore
        #[doc = concat!("let tag = ", stringify!($name), "::mac(b\"my key\", b\"hello world\");")]
        ///
        /// // Verification, in constant time:
        #[doc = concat!("let mut mac = ", stringify!($name), "::new(b\"my key\");")]
        /// mac.update(b"hello world");
        /// mac.verify(&tag).unwrap();
        /// ```
        #[derive(Clone)]
        pub struct $name {
            ctx: driver::$ctx,
        }

        impl $name {
            /// Size of the tag, in bytes.
            pub const OUTPUT_SIZE: usize = $size;

            /// Start a new MAC computation with `key`.
            #[inline]
            pub fn new(key: &[u8]) -> Self {
                Self {
                    ctx: driver::$drv::init(key),
                }
            }

            /// Absorb `data`.
            #[inline]
            pub fn update(&mut self, data: &[u8]) {
                driver::$drv::update(&mut self.ctx, data);
            }

            /// Finish the computation and return the tag.
            #[inline]
            pub fn finalize(self) -> [u8; $size] {
                let mut out = [0u8; $size];
                driver::$drv::finalize(self.ctx, &mut out);
                out
            }

            /// Finish the computation and compare the tag with `tag` in constant time.
            ///
            /// A truncated `tag` (shorter than the full tag) is compared against
            /// the corresponding prefix; an empty one never verifies.
            #[inline]
            pub fn verify(self, tag: &[u8]) -> Result<(), crate::Error> {
                let out = self.finalize();
                if tag.is_empty() || tag.len() > out.len() || !crate::ct::eq(&out[..tag.len()], tag) {
                    return Err(crate::Error::InvalidSignature);
                }
                Ok(())
            }

            /// Compute the tag of `data` under `key` in one call.
            #[inline]
            pub fn mac(key: &[u8], data: &[u8]) -> [u8; $size] {
                let mut m = Self::new(key);
                m.update(data);
                m.finalize()
            }
        }

        impl core::fmt::Debug for $name {
            #[inline]
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.debug_struct(stringify!($name)).finish_non_exhaustive()
            }
        }
    };
}

impl_digest!(
    /// MD5.
    ///
    /// Broken as a cryptographic hash; provided for legacy protocols only.
    Md5,
    Md5Impl,
    Md5ImplContext,
    16
);
impl_digest!(
    /// SHA-1.
    ///
    /// Collision-broken; provided for legacy protocols (HMAC-SHA-1 remains sound).
    Sha1,
    Sha1Impl,
    Sha1ImplContext,
    20
);
impl_digest!(
    /// SHA-224.
    Sha224,
    Sha224Impl,
    Sha224ImplContext,
    28
);
impl_digest!(
    /// SHA-256.
    Sha256,
    Sha256Impl,
    Sha256ImplContext,
    32
);
impl_digest!(
    /// SHA-384.
    Sha384,
    Sha384Impl,
    Sha384ImplContext,
    48
);
impl_digest!(
    /// SHA-512/224.
    Sha512_224,
    Sha512_224Impl,
    Sha512_224ImplContext,
    28
);
impl_digest!(
    /// SHA-512/256.
    Sha512_256,
    Sha512_256Impl,
    Sha512_256ImplContext,
    32
);
impl_digest!(
    /// SHA-512.
    Sha512,
    Sha512Impl,
    Sha512ImplContext,
    64
);
impl_digest!(
    /// SHA3-224 (FIPS 202).
    ///
    /// One of the six Keccak-based functions of the SHA-3 family, as used by
    /// the post-quantum ML-KEM, ML-DSA and SLH-DSA standards.
    Sha3_224,
    Sha3_224Impl,
    Sha3_224ImplContext,
    28
);
impl_digest!(
    /// SHA3-256 (FIPS 202).
    ///
    /// One of the six Keccak-based functions of the SHA-3 family, as used by
    /// the post-quantum ML-KEM, ML-DSA and SLH-DSA standards.
    Sha3_256,
    Sha3_256Impl,
    Sha3_256ImplContext,
    32
);
impl_digest!(
    /// SHA3-384 (FIPS 202).
    ///
    /// One of the six Keccak-based functions of the SHA-3 family, as used by
    /// the post-quantum ML-KEM, ML-DSA and SLH-DSA standards.
    Sha3_384,
    Sha3_384Impl,
    Sha3_384ImplContext,
    48
);
impl_digest!(
    /// SHA3-512 (FIPS 202).
    ///
    /// One of the six Keccak-based functions of the SHA-3 family, as used by
    /// the post-quantum ML-KEM, ML-DSA and SLH-DSA standards.
    Sha3_512,
    Sha3_512Impl,
    Sha3_512ImplContext,
    64
);

impl_hmac!(
    /// HMAC-SHA-1.
    HmacSha1,
    HmacSha1Impl,
    HmacSha1ImplContext,
    20
);
impl_hmac!(
    /// HMAC-SHA-224.
    HmacSha224,
    HmacSha224Impl,
    HmacSha224ImplContext,
    28
);
impl_hmac!(
    /// HMAC-SHA-256.
    HmacSha256,
    HmacSha256Impl,
    HmacSha256ImplContext,
    32
);
impl_hmac!(
    /// HMAC-SHA-384.
    HmacSha384,
    HmacSha384Impl,
    HmacSha384ImplContext,
    48
);
impl_hmac!(
    /// HMAC-SHA-512/224.
    HmacSha512_224,
    HmacSha512_224Impl,
    HmacSha512_224ImplContext,
    28
);
impl_hmac!(
    /// HMAC-SHA-512/256.
    HmacSha512_256,
    HmacSha512_256Impl,
    HmacSha512_256ImplContext,
    32
);
impl_hmac!(
    /// HMAC-SHA-512.
    HmacSha512,
    HmacSha512Impl,
    HmacSha512ImplContext,
    64
);
impl_hmac!(
    /// HMAC-SHA3-224 (FIPS 202).
    HmacSha3_224,
    HmacSha3_224Impl,
    HmacSha3_224ImplContext,
    28
);
impl_hmac!(
    /// HMAC-SHA3-256 (FIPS 202).
    HmacSha3_256,
    HmacSha3_256Impl,
    HmacSha3_256ImplContext,
    32
);
impl_hmac!(
    /// HMAC-SHA3-384 (FIPS 202).
    HmacSha3_384,
    HmacSha3_384Impl,
    HmacSha3_384ImplContext,
    48
);
impl_hmac!(
    /// HMAC-SHA3-512 (FIPS 202).
    HmacSha3_512,
    HmacSha3_512Impl,
    HmacSha3_512ImplContext,
    64
);

macro_rules! impl_xof {
    ($(#[$meta:meta])* $name:ident, $reader:ident, $drv:ident, $ctx:ident, $rctx:ident) => {
        $(#[$meta])*
        ///
        /// Absorb with [`update`](Self::update), then use [`finalize_into`](Self::finalize_into)
        /// to fill a single buffer or [`finalize`](Self::finalize) to squeeze
        /// output incrementally from the returned reader.
        ///
        /// Served by the driver registered for it; see [`driver`].
        ///
        /// # Example
        ///
        /// ```ignore
        #[doc = concat!("let mut xof = ", stringify!($name), "::new();")]
        /// xof.update(b"hello ");
        /// xof.update(b"world");
        /// let mut out = [0u8; 64];
        /// xof.finalize_into(&mut out);
        /// ```
        #[derive(Clone)]
        pub struct $name {
            ctx: driver::$ctx,
        }

        impl $name {
            /// Start a new hash computation.
            #[inline]
            pub fn new() -> Self {
                Self {
                    ctx: driver::$drv::init(),
                }
            }

            /// Absorb `data`.
            #[inline]
            pub fn update(&mut self, data: &[u8]) {
                driver::$drv::update(&mut self.ctx, data);
            }

            /// Finish absorbing, applying the padding, and return the reader
            /// that output is squeezed from.
            #[inline]
            pub fn finalize(self) -> $reader {
                $reader {
                    reader: driver::$drv::finalize(self.ctx),
                }
            }

            /// Finish absorbing and squeeze exactly `out.len()` bytes into `out`.
            ///
            /// Equivalent to `self.finalize().squeeze(out)`, but the driver
            /// can avoid saving the state for further output.
            #[inline]
            pub fn finalize_into(self, out: &mut [u8]) {
                driver::$drv::finalize_into(self.ctx, out);
            }
        }

        impl Default for $name {
            #[inline]
            fn default() -> Self {
                Self::new()
            }
        }

        impl core::fmt::Debug for $name {
            #[inline]
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.debug_struct(stringify!($name)).finish_non_exhaustive()
            }
        }

        /// The output side of a computation.
        ///
        /// The sponge state lives here, so squeezing is incremental: each
        /// `squeeze` call returns the next `out.len()` bytes of the stream.
        #[derive(Clone)]
        pub struct $reader {
            reader: driver::$rctx,
        }

        impl $reader {
            /// Squeeze the next `out.len()` bytes of output.
            #[inline]
            pub fn squeeze(&mut self, out: &mut [u8]) {
                driver::$drv::squeeze(&mut self.reader, out);
            }
        }

        impl core::fmt::Debug for $reader {
            #[inline]
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.debug_struct(stringify!($reader)).finish_non_exhaustive()
            }
        }
    };
}

impl_xof!(
    /// SHAKE128 (FIPS 202), the extendable-output function with a 128-bit
    /// capacity. Used by the post-quantum ML-KEM and ML-DSA standards.
    Shake128,
    Shake128Reader,
    Shake128Impl,
    Shake128ImplContext,
    Shake128ImplReader
);
impl_xof!(
    /// SHAKE256 (FIPS 202), the extendable-output function with a 256-bit
    /// capacity. Used by the post-quantum ML-KEM, ML-DSA and SLH-DSA standards.
    Shake256,
    Shake256Reader,
    Shake256Impl,
    Shake256ImplContext,
    Shake256ImplReader
);
