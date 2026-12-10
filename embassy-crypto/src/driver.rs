//! Driver interface

use core::fmt::{self, Display, Formatter};

/// Error type for crypto operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[non_exhaustive]
pub enum Error {
    /// The driver does not support the requested parameters.
    Unsupported,
    /// A key is malformed or out of range.
    InvalidKey,
    /// An input (length, nonce, tag size, ...) is invalid.
    InvalidInput,
    /// A signature or authentication tag did not verify.
    InvalidSignature,
    /// An output buffer is too small.
    BufferTooSmall,
    /// The hardware reported an error.
    HardwareError,
}

impl Display for Error {
    #[inline]
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unsupported => "Unsupported",
            Self::InvalidKey => "Invalid Key",
            Self::InvalidInput => "Invalid Input",
            Self::InvalidSignature => "Invalid Signature",
            Self::BufferTooSmall => "Buffer too small",
            Self::HardwareError => "Hardware Error",
        })
    }
}

impl core::error::Error for Error {}

/// Error returned when a pair of input/output slices have unequal lengths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct NotEqualError;

/// A buffer that is read from and written to, which may or may not alias.
///
/// Drivers receive one of these for every cipher operation, covering both the
/// in-place case (one buffer, encrypted in place) and the separate-buffer case
/// (plaintext in one buffer, ciphertext to another) with a single entry point.
pub struct InOutBuf<'inp, 'out, T> {
    in_ptr: *const T,
    out_ptr: *mut T,
    len: usize,
    _pd: core::marker::PhantomData<(&'inp T, &'out mut T)>,
}

impl<'a, T> From<&'a mut [T]> for InOutBuf<'a, 'a, T> {
    #[inline]
    fn from(buf: &'a mut [T]) -> Self {
        let p = buf.as_mut_ptr();
        Self {
            in_ptr: p,
            out_ptr: p,
            len: buf.len(),
            _pd: core::marker::PhantomData,
        }
    }
}

impl<'inp, 'out, T> InOutBuf<'inp, 'out, T> {
    /// Create an in/out buffer from separate input and output slices of equal length.
    #[inline]
    pub fn new(in_buf: &'inp [T], out_buf: &'out mut [T]) -> Result<Self, NotEqualError> {
        if in_buf.len() != out_buf.len() {
            return Err(NotEqualError);
        }

        Ok(Self {
            in_ptr: in_buf.as_ptr(),
            out_ptr: out_buf.as_mut_ptr(),
            len: in_buf.len(),
            _pd: core::marker::PhantomData,
        })
    }

    /// Construct from raw pointers.
    ///
    /// # Safety
    ///
    /// `in_ptr` must be valid for reads and `out_ptr` for writes of `len`
    /// elements for the respective lifetimes. They may be equal; otherwise the
    /// regions must not overlap.
    #[inline]
    pub unsafe fn from_raw(in_ptr: *const T, out_ptr: *mut T, len: usize) -> Self {
        Self {
            in_ptr,
            out_ptr,
            len,
            _pd: core::marker::PhantomData,
        }
    }

    /// The input side.
    #[inline]
    pub fn get_in(&self) -> &[T] {
        unsafe { core::slice::from_raw_parts(self.in_ptr, self.len) }
    }

    /// The output side.
    #[inline]
    pub fn get_out(&mut self) -> &mut [T] {
        unsafe { core::slice::from_raw_parts_mut(self.out_ptr, self.len) }
    }

    /// Whether the input and output are the same buffer.
    #[inline]
    pub fn is_in_place(&self) -> bool {
        core::ptr::eq(self.in_ptr, self.out_ptr)
    }

    /// Split into the input and output slices.
    ///
    /// When the buffer is in place, the returned slices alias. This is not
    /// exposed as safe API for that reason; use [`get_in`](Self::get_in),
    /// [`get_out`](Self::get_out) or [`into_out_with_copied_in`](Self::into_out_with_copied_in).
    ///
    /// # Safety
    ///
    /// The caller must not use both slices when [`is_in_place`](Self::is_in_place).
    #[inline]
    pub unsafe fn split(self) -> (&'inp [T], &'out mut [T]) {
        unsafe {
            (
                core::slice::from_raw_parts(self.in_ptr, self.len),
                core::slice::from_raw_parts_mut(self.out_ptr, self.len),
            )
        }
    }

    /// Return the output slice, after copying the input into it when they differ.
    ///
    /// The natural entry point for drivers that only operate in place.
    #[inline]
    pub fn into_out_with_copied_in(self) -> &'out mut [T]
    where
        T: Copy,
    {
        if !core::ptr::eq(self.in_ptr, self.out_ptr) {
            unsafe { core::ptr::copy(self.in_ptr, self.out_ptr, self.len) };
        }
        unsafe { core::slice::from_raw_parts_mut(self.out_ptr, self.len) }
    }

    /// Reborrow a sub-range of the buffer.
    #[inline]
    pub fn reborrow_range(&mut self, start: usize, end: usize) -> InOutBuf<'_, '_, T> {
        assert!(start <= end && end <= self.len);
        InOutBuf {
            in_ptr: unsafe { self.in_ptr.add(start) },
            out_ptr: unsafe { self.out_ptr.add(start) },
            len: end - start,
            _pd: core::marker::PhantomData,
        }
    }

    /// Consume the buffer and return the raw pointers.
    #[inline]
    pub fn into_raw(self) -> (*const T, *mut T) {
        (self.in_ptr, self.out_ptr)
    }

    /// Length of the buffer.
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the buffer is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

unitrait::unitrait! {
    /// Source of cryptographically secure random bytes.
    #[symbol_prefix = "_embassy_crypto_rng"]
    pub trait Rng {
        /// Fill `buf` with cryptographically secure random bytes.
        fn fill_bytes(buf: &mut [u8]);
    }

    /// The global [`Rng`] implementation.
    pub(crate) struct RngImpl;

    /// Register the global [`Rng`] implementation.
    macro rng_impl(path = $crate::driver);
}

// ===========================================================================
// Digests
// ===========================================================================

unitrait::unitrait! {
    /// MD5 driver.
    #[symbol_prefix = "_embassy_crypto_md5"]
    pub trait Md5 {
        /// Opaque storage for the implementation's hash state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-md5"), opaque(size = 256, align = 16))]
        #[opaque(size = 128, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new hash computation.
        fn init() -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the digest to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 16]);
    }

    /// The global [`Md5`] implementation.
    pub(crate) struct Md5Impl;

    /// Register the global [`Md5`] implementation.
    macro md5_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// SHA-1 driver.
    #[symbol_prefix = "_embassy_crypto_sha1"]
    pub trait Sha1 {
        /// Opaque storage for the implementation's hash state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-sha1"), opaque(size = 256, align = 16))]
        #[opaque(size = 128, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new hash computation.
        fn init() -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the digest to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 20]);
    }

    /// The global [`Sha1`] implementation.
    pub(crate) struct Sha1Impl;

    /// Register the global [`Sha1`] implementation.
    macro sha1_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// SHA-224 driver.
    #[symbol_prefix = "_embassy_crypto_sha224"]
    pub trait Sha224 {
        /// Opaque storage for the implementation's hash state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-sha224"), opaque(size = 256, align = 16))]
        #[opaque(size = 128, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new hash computation.
        fn init() -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the digest to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 28]);
    }

    /// The global [`Sha224`] implementation.
    pub(crate) struct Sha224Impl;

    /// Register the global [`Sha224`] implementation.
    macro sha224_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// SHA-256 driver.
    #[symbol_prefix = "_embassy_crypto_sha256"]
    pub trait Sha256 {
        /// Opaque storage for the implementation's hash state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-sha256"), opaque(size = 256, align = 16))]
        #[opaque(size = 128, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new hash computation.
        fn init() -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the digest to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 32]);
    }

    /// The global [`Sha256`] implementation.
    pub(crate) struct Sha256Impl;

    /// Register the global [`Sha256`] implementation.
    macro sha256_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// SHA-384 driver.
    #[symbol_prefix = "_embassy_crypto_sha384"]
    pub trait Sha384 {
        /// Opaque storage for the implementation's hash state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-sha384"), opaque(size = 640, align = 16))]
        #[opaque(size = 256, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new hash computation.
        fn init() -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the digest to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 48]);
    }

    /// The global [`Sha384`] implementation.
    pub(crate) struct Sha384Impl;

    /// Register the global [`Sha384`] implementation.
    macro sha384_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// SHA-512/224 driver.
    #[symbol_prefix = "_embassy_crypto_sha512_224"]
    pub trait Sha512_224 {
        /// Opaque storage for the implementation's hash state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-sha512-224"), opaque(size = 640, align = 16))]
        #[opaque(size = 256, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new hash computation.
        fn init() -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the digest to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 28]);
    }

    /// The global [`Sha512_224`] implementation.
    pub(crate) struct Sha512_224Impl;

    /// Register the global [`Sha512_224`] implementation.
    macro sha512_224_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// SHA-512/256 driver.
    #[symbol_prefix = "_embassy_crypto_sha512_256"]
    pub trait Sha512_256 {
        /// Opaque storage for the implementation's hash state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-sha512-256"), opaque(size = 640, align = 16))]
        #[opaque(size = 256, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new hash computation.
        fn init() -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the digest to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 32]);
    }

    /// The global [`Sha512_256`] implementation.
    pub(crate) struct Sha512_256Impl;

    /// Register the global [`Sha512_256`] implementation.
    macro sha512_256_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// SHA-512 driver.
    #[symbol_prefix = "_embassy_crypto_sha512"]
    pub trait Sha512 {
        /// Opaque storage for the implementation's hash state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-sha512"), opaque(size = 640, align = 16))]
        #[opaque(size = 256, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new hash computation.
        fn init() -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the digest to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 64]);
    }

    /// The global [`Sha512`] implementation.
    pub(crate) struct Sha512Impl;

    /// Register the global [`Sha512`] implementation.
    macro sha512_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// SHA3-224 driver (FIPS 202).
    #[symbol_prefix = "_embassy_crypto_sha3_224"]
    pub trait Sha3_224 {
        /// Opaque storage for the implementation's hash state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-sha3-224"), opaque(size = 640, align = 16))]
        #[opaque(size = 384, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new hash computation.
        fn init() -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the digest to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 28]);
    }

    /// The global [`Sha3_224`] implementation.
    pub(crate) struct Sha3_224Impl;

    /// Register the global [`Sha3_224`] implementation.
    macro sha3_224_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// SHA3-256 driver (FIPS 202).
    #[symbol_prefix = "_embassy_crypto_sha3_256"]
    pub trait Sha3_256 {
        /// Opaque storage for the implementation's hash state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-sha3-256"), opaque(size = 640, align = 16))]
        #[opaque(size = 384, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new hash computation.
        fn init() -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the digest to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 32]);
    }

    /// The global [`Sha3_256`] implementation.
    pub(crate) struct Sha3_256Impl;

    /// Register the global [`Sha3_256`] implementation.
    macro sha3_256_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// SHA3-384 driver (FIPS 202).
    #[symbol_prefix = "_embassy_crypto_sha3_384"]
    pub trait Sha3_384 {
        /// Opaque storage for the implementation's hash state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-sha3-384"), opaque(size = 640, align = 16))]
        #[opaque(size = 384, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new hash computation.
        fn init() -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the digest to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 48]);
    }

    /// The global [`Sha3_384`] implementation.
    pub(crate) struct Sha3_384Impl;

    /// Register the global [`Sha3_384`] implementation.
    macro sha3_384_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// SHA3-512 driver (FIPS 202).
    #[symbol_prefix = "_embassy_crypto_sha3_512"]
    pub trait Sha3_512 {
        /// Opaque storage for the implementation's hash state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-sha3-512"), opaque(size = 640, align = 16))]
        #[opaque(size = 384, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new hash computation.
        fn init() -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the digest to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 64]);
    }

    /// The global [`Sha3_512`] implementation.
    pub(crate) struct Sha3_512Impl;

    /// Register the global [`Sha3_512`] implementation.
    macro sha3_512_impl(path = $crate::driver);
}

// ===========================================================================
// HMAC
// ===========================================================================

unitrait::unitrait! {
    /// HMAC-SHA-1 driver.
    #[symbol_prefix = "_embassy_crypto_hmac_sha1"]
    pub trait HmacSha1 {
        /// Opaque storage for the implementation's MAC state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-hmac-sha1"), opaque(size = 512, align = 16))]
        #[opaque(size = 350, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new MAC computation with `key`.
        fn init(key: &[u8]) -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the tag to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 20]);
    }

    /// The global [`HmacSha1`] implementation.
    pub(crate) struct HmacSha1Impl;

    /// Register the global [`HmacSha1`] implementation.
    macro hmac_sha1_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// HMAC-SHA-224 driver.
    #[symbol_prefix = "_embassy_crypto_hmac_sha224"]
    pub trait HmacSha224 {
        /// Opaque storage for the implementation's MAC state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-hmac-sha224"), opaque(size = 512, align = 16))]
        #[opaque(size = 350, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new MAC computation with `key`.
        fn init(key: &[u8]) -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the tag to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 28]);
    }

    /// The global [`HmacSha224`] implementation.
    pub(crate) struct HmacSha224Impl;

    /// Register the global [`HmacSha224`] implementation.
    macro hmac_sha224_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// HMAC-SHA-256 driver.
    #[symbol_prefix = "_embassy_crypto_hmac_sha256"]
    pub trait HmacSha256 {
        /// Opaque storage for the implementation's MAC state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-hmac-sha256"), opaque(size = 512, align = 16))]
        #[opaque(size = 350, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new MAC computation with `key`.
        fn init(key: &[u8]) -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the tag to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 32]);
    }

    /// The global [`HmacSha256`] implementation.
    pub(crate) struct HmacSha256Impl;

    /// Register the global [`HmacSha256`] implementation.
    macro hmac_sha256_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// HMAC-SHA-384 driver.
    #[symbol_prefix = "_embassy_crypto_hmac_sha384"]
    pub trait HmacSha384 {
        /// Opaque storage for the implementation's MAC state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-hmac-sha384"), opaque(size = 1024, align = 16))]
        #[opaque(size = 600, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new MAC computation with `key`.
        fn init(key: &[u8]) -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the tag to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 48]);
    }

    /// The global [`HmacSha384`] implementation.
    pub(crate) struct HmacSha384Impl;

    /// Register the global [`HmacSha384`] implementation.
    macro hmac_sha384_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// HMAC-SHA-512/224 driver.
    #[symbol_prefix = "_embassy_crypto_hmac_sha512_224"]
    pub trait HmacSha512_224 {
        /// Opaque storage for the implementation's MAC state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-hmac-sha512-224"), opaque(size = 1024, align = 16))]
        #[opaque(size = 600, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new MAC computation with `key`.
        fn init(key: &[u8]) -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the tag to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 28]);
    }

    /// The global [`HmacSha512_224`] implementation.
    pub(crate) struct HmacSha512_224Impl;

    /// Register the global [`HmacSha512_224`] implementation.
    macro hmac_sha512_224_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// HMAC-SHA-512/256 driver.
    #[symbol_prefix = "_embassy_crypto_hmac_sha512_256"]
    pub trait HmacSha512_256 {
        /// Opaque storage for the implementation's MAC state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-hmac-sha512-256"), opaque(size = 1024, align = 16))]
        #[opaque(size = 600, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new MAC computation with `key`.
        fn init(key: &[u8]) -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the tag to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 32]);
    }

    /// The global [`HmacSha512_256`] implementation.
    pub(crate) struct HmacSha512_256Impl;

    /// Register the global [`HmacSha512_256`] implementation.
    macro hmac_sha512_256_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// HMAC-SHA-512 driver.
    #[symbol_prefix = "_embassy_crypto_hmac_sha512"]
    pub trait HmacSha512 {
        /// Opaque storage for the implementation's MAC state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-hmac-sha512"), opaque(size = 1024, align = 16))]
        #[opaque(size = 600, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new MAC computation with `key`.
        fn init(key: &[u8]) -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the tag to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 64]);
    }

    /// The global [`HmacSha512`] implementation.
    pub(crate) struct HmacSha512Impl;

    /// Register the global [`HmacSha512`] implementation.
    macro hmac_sha512_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// HMAC-SHA3-224 driver (FIPS 202).
    #[symbol_prefix = "_embassy_crypto_hmac_sha3_224"]
    pub trait HmacSha3_224 {
        /// Opaque storage for the implementation's MAC state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-hmac-sha3-224"), opaque(size = 1024, align = 16))]
        #[opaque(size = 576, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new MAC computation with `key`.
        fn init(key: &[u8]) -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the tag to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 28]);
    }

    /// The global [`HmacSha3_224`] implementation.
    pub(crate) struct HmacSha3_224Impl;

    /// Register the global [`HmacSha3_224`] implementation.
    macro hmac_sha3_224_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// HMAC-SHA3-256 driver (FIPS 202).
    #[symbol_prefix = "_embassy_crypto_hmac_sha3_256"]
    pub trait HmacSha3_256 {
        /// Opaque storage for the implementation's MAC state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-hmac-sha3-256"), opaque(size = 1024, align = 16))]
        #[opaque(size = 576, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new MAC computation with `key`.
        fn init(key: &[u8]) -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the tag to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 32]);
    }

    /// The global [`HmacSha3_256`] implementation.
    pub(crate) struct HmacSha3_256Impl;

    /// Register the global [`HmacSha3_256`] implementation.
    macro hmac_sha3_256_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// HMAC-SHA3-384 driver (FIPS 202).
    #[symbol_prefix = "_embassy_crypto_hmac_sha3_384"]
    pub trait HmacSha3_384 {
        /// Opaque storage for the implementation's MAC state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-hmac-sha3-384"), opaque(size = 1024, align = 16))]
        #[opaque(size = 576, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new MAC computation with `key`.
        fn init(key: &[u8]) -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the tag to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 48]);
    }

    /// The global [`HmacSha3_384`] implementation.
    pub(crate) struct HmacSha3_384Impl;

    /// Register the global [`HmacSha3_384`] implementation.
    macro hmac_sha3_384_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// HMAC-SHA3-512 driver (FIPS 202).
    #[symbol_prefix = "_embassy_crypto_hmac_sha3_512"]
    pub trait HmacSha3_512 {
        /// Opaque storage for the implementation's MAC state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-hmac-sha3-512"), opaque(size = 1024, align = 16))]
        #[opaque(size = 576, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Start a new MAC computation with `key`.
        fn init(key: &[u8]) -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the tag to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 64]);
    }

    /// The global [`HmacSha3_512`] implementation.
    pub(crate) struct HmacSha3_512Impl;

    /// Register the global [`HmacSha3_512`] implementation.
    macro hmac_sha3_512_impl(path = $crate::driver);
}

// ===========================================================================
// Extendable output (SHAKE)
// ===========================================================================

unitrait::unitrait! {
    /// SHAKE128 extendable-output driver (FIPS 202).
    ///
    /// `finalize` ends the absorbing phase and returns the reader; `squeeze`
    /// then extracts output of any length, so a driver may pull it a block at
    /// a time from hardware or from a Keccak permutation.
    #[symbol_prefix = "_embassy_crypto_shake128"]
    pub trait Shake128 {
        /// Opaque storage for the implementation's absorbing state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-shake128"), opaque(size = 768, align = 16))]
        #[opaque(size = 448, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Opaque storage for the implementation's squeezing state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-shake128"), opaque(size = 768, align = 16))]
        #[opaque(size = 448, align = 16)]
        pub type Reader: Send + Sync + Clone + Drop;

        /// Start a new hash computation.
        fn init() -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish absorbing, applying the padding, and return the reader.
        fn finalize(ctx: Self::Context) -> Self::Reader;

        /// Squeeze the next `out.len()` bytes of output.
        fn squeeze(reader: &mut Self::Reader, out: &mut [u8]);
    }

    /// The global [`Shake128`] implementation.
    pub(crate) struct Shake128Impl;

    /// Register the global [`Shake128`] implementation.
    macro shake128_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// SHAKE256 extendable-output driver (FIPS 202).
    ///
    /// `finalize` ends the absorbing phase and returns the reader; `squeeze`
    /// then extracts output of any length, so a driver may pull it a block at
    /// a time from hardware or from a Keccak permutation.
    #[symbol_prefix = "_embassy_crypto_shake256"]
    pub trait Shake256 {
        /// Opaque storage for the implementation's absorbing state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-shake256"), opaque(size = 768, align = 16))]
        #[opaque(size = 448, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Opaque storage for the implementation's squeezing state.
        #[cfg_attr(any(target_pointer_width = "64", feature = "large-shake256"), opaque(size = 768, align = 16))]
        #[opaque(size = 448, align = 16)]
        pub type Reader: Send + Sync + Clone + Drop;

        /// Start a new hash computation.
        fn init() -> Self::Context;

        /// Absorb `data`.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish absorbing, applying the padding, and return the reader.
        fn finalize(ctx: Self::Context) -> Self::Reader;

        /// Squeeze the next `out.len()` bytes of output.
        fn squeeze(reader: &mut Self::Reader, out: &mut [u8]);
    }

    /// The global [`Shake256`] implementation.
    pub(crate) struct Shake256Impl;

    /// Register the global [`Shake256`] implementation.
    macro shake256_impl(path = $crate::driver);
}

// ===========================================================================
// Poly1305
// ===========================================================================

unitrait::unitrait! {
    /// Poly1305 one-time authenticator driver.
    ///
    /// The key is single-use: authenticating two messages under the same key
    /// breaks the algorithm. The implementation must not retain the key past
    /// `finalize`.
    #[symbol_prefix = "_embassy_crypto_poly1305"]
    pub trait Poly1305 {
        /// Opaque storage for the implementation's MAC state.
        #[cfg_attr(
            any(target_pointer_width = "64", feature = "large-poly1305"),
            opaque(size = 640, align = 32)
        )]
        #[opaque(size = 96, align = 16)]
        pub type Context: Send + Sync + Drop;

        /// Start a new MAC computation with the 256-bit one-time `key`.
        fn init(key: &[u8; 32]) -> Self::Context;

        /// Absorb `data`.
        ///
        /// `data` may be of any length and need not be aligned to any block
        /// boundary.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the tag to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 16]);
    }

    /// The global [`Poly1305`] implementation.
    pub(crate) struct Poly1305Impl;

    /// Register the global [`Poly1305`] implementation.
    macro poly1305_impl(path = $crate::driver);
}

// ===========================================================================
// AES
// ===========================================================================

unitrait::unitrait! {
    /// AES-128 block cipher (ECB) driver.
    #[symbol_prefix = "_embassy_crypto_aes128ecb"]
    pub trait Aes128Ecb {
        /// Opaque storage for the implementation's key schedule.
        #[cfg_attr(target_pointer_width = "32", opaque(size = 384, align = 16))]
        #[opaque(size = 1024, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Initialize with a 128-bit key.
        fn init(key: &[u8; 16]) -> Self::Context;

        /// Encrypt `blocks`, a whole number of 16-byte blocks.
        fn encrypt_blocks(ctx: &Self::Context, blocks: InOutBuf<'_, '_, u8>);

        /// Decrypt `blocks`, a whole number of 16-byte blocks.
        fn decrypt_blocks(ctx: &Self::Context, blocks: InOutBuf<'_, '_, u8>);
    }

    /// The global [`Aes128Ecb`] implementation.
    pub(crate) struct Aes128EcbImpl;

    /// Register the global [`Aes128Ecb`] implementation.
    macro aes128_ecb_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// AES-128 CBC mode driver.
    #[symbol_prefix = "_embassy_crypto_aes128cbc"]
    pub trait Aes128Cbc {
        /// Opaque storage for the encryptor's key schedule and chaining state.
        #[cfg_attr(target_pointer_width = "32", opaque(size = 400, align = 16))]
        #[opaque(size = 1280, align = 16)]
        pub type EncryptContext: Send + Sync + Clone + Drop;

        /// Opaque storage for the decryptor's key schedule and chaining state.
        #[cfg_attr(target_pointer_width = "32", opaque(size = 400, align = 16))]
        #[opaque(size = 1280, align = 16)]
        pub type DecryptContext: Send + Sync + Clone + Drop;

        /// Initialize an encryptor with a 128-bit key and 128-bit IV.
        fn encrypt_init(key: &[u8; 16], iv: &[u8; 16]) -> Self::EncryptContext;

        /// Initialize a decryptor with a 128-bit key and 128-bit IV.
        fn decrypt_init(key: &[u8; 16], iv: &[u8; 16]) -> Self::DecryptContext;

        /// Encrypt `blocks`, a whole number of 16-byte blocks.
        ///
        /// The chaining state is carried in the context, so a message may be
        /// processed in several calls.
        fn encrypt_blocks(ctx: &mut Self::EncryptContext, blocks: InOutBuf<'_, '_, u8>);

        /// Decrypt `blocks`, a whole number of 16-byte blocks.
        ///
        /// The chaining state is carried in the context, so a message may be
        /// processed in several calls.
        fn decrypt_blocks(ctx: &mut Self::DecryptContext, blocks: InOutBuf<'_, '_, u8>);
    }

    /// The global [`Aes128Cbc`] implementation.
    pub(crate) struct Aes128CbcImpl;

    /// Register the global [`Aes128Cbc`] implementation.
    macro aes128_cbc_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// AES-128 CTR mode driver.
    #[symbol_prefix = "_embassy_crypto_aes128ctr"]
    pub trait Aes128Ctr {
        /// Opaque storage for the key schedule, counter and partial keystream.
        #[cfg_attr(target_pointer_width = "32", opaque(size = 432, align = 16))]
        #[opaque(size = 1280, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Initialize with a 128-bit key and 128-bit initial counter block.
        fn init(key: &[u8; 16], iv: &[u8; 16]) -> Self::Context;

        /// XOR the keystream into `buf`.
        ///
        /// The counter and any unused keystream are carried in the context, so
        /// `buf` need not be block-aligned.
        fn apply_keystream(ctx: &mut Self::Context, buf: InOutBuf<'_, '_, u8>);
    }

    /// The global [`Aes128Ctr`] implementation.
    pub(crate) struct Aes128CtrImpl;

    /// Register the global [`Aes128Ctr`] implementation.
    macro aes128_ctr_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// AES-128 GCM driver.
    ///
    #[symbol_prefix = "_embassy_crypto_aes128gcm"]
    pub trait Aes128Gcm {
        /// Opaque storage for the implementation's key schedule.
        #[cfg_attr(target_pointer_width = "32", opaque(size = 450, align = 16))]
        #[opaque(size = 1280, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Initialize with a 128-bit key.
        fn init(key: &[u8; 16]) -> Self::Context;

        /// Encrypt `buffer` and produce the authentication tag.
        fn encrypt(
            ctx: &Self::Context,
            nonce: &[u8; 12],
            aad: &[u8],
            buffer: InOutBuf<'_, '_, u8>,
            tag: &mut [u8; 16],
        ) -> Result<(), Error>;

        /// Verify the authentication tag and decrypt `buffer`.
        ///
        /// The tag is verified in constant time; on mismatch this returns
        /// [`Error::InvalidSignature`] and the buffer contents are unspecified.
        fn decrypt(
            ctx: &Self::Context,
            nonce: &[u8; 12],
            aad: &[u8],
            buffer: InOutBuf<'_, '_, u8>,
            tag: &[u8; 16],
        ) -> Result<(), Error>;
    }

    /// The global [`Aes128Gcm`] implementation.
    pub(crate) struct Aes128GcmImpl;

    /// Register the global [`Aes128Gcm`] implementation.
    macro aes128_gcm_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// AES-128 CCM driver.
    ///
    #[symbol_prefix = "_embassy_crypto_aes128ccm"]
    pub trait Aes128Ccm {
        /// Opaque storage for the implementation's key schedule.
        #[cfg_attr(target_pointer_width = "32", opaque(size = 512, align = 16))]
        #[opaque(size = 1024, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Initialize with a 128-bit key.
        fn init(key: &[u8; 16]) -> Self::Context;

        /// Encrypt `buffer` and produce the authentication tag.
        ///
        /// The tag length is the length of the `tag` slice. Nonce and tag
        /// lengths not allowed by the spec return [`Error::InvalidInput`].
        fn encrypt(
            ctx: &Self::Context,
            nonce: &[u8],
            aad: &[u8],
            buffer: InOutBuf<'_, '_, u8>,
            tag: &mut [u8],
        ) -> Result<(), Error>;

        /// Verify the authentication tag and decrypt `buffer`.
        ///
        /// The tag length is the length of the `tag` slice. Nonce and tag
        /// lengths not allowed by the spec return [`Error::InvalidInput`].
        /// The tag is verified in constant time; on mismatch this returns
        /// [`Error::InvalidSignature`] and the buffer contents are unspecified.
        fn decrypt(
            ctx: &Self::Context,
            nonce: &[u8],
            aad: &[u8],
            buffer: InOutBuf<'_, '_, u8>,
            tag: &[u8],
        ) -> Result<(), Error>;
    }

    /// The global [`Aes128Ccm`] implementation.
    pub(crate) struct Aes128CcmImpl;

    /// Register the global [`Aes128Ccm`] implementation.
    macro aes128_ccm_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// AES-128 CMAC driver (NIST SP 800-38B).
    #[symbol_prefix = "_embassy_crypto_aes128cmac"]
    pub trait Aes128Cmac {
        /// Opaque storage for the implementation's CMAC state.
        #[cfg_attr(target_pointer_width = "32", opaque(size = 432, align = 16))]
        #[opaque(size = 1280, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Initialize with a 128-bit key.
        fn init(key: &[u8; 16]) -> Self::Context;

        /// Absorb message data.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the tag to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 16]);

        /// Reset the context to its post-init, pre-message state.
        fn reset(ctx: &mut Self::Context);
    }

    /// The global [`Aes128Cmac`] implementation.
    pub(crate) struct Aes128CmacImpl;

    /// Register the global [`Aes128Cmac`] implementation.
    macro aes128_cmac_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// AES-256 block cipher (ECB) driver.
    #[symbol_prefix = "_embassy_crypto_aes256ecb"]
    pub trait Aes256Ecb {
        /// Opaque storage for the implementation's key schedule.
        #[cfg_attr(target_pointer_width = "32", opaque(size = 512, align = 16))]
        #[opaque(size = 1024, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Initialize with a 256-bit key.
        fn init(key: &[u8; 32]) -> Self::Context;

        /// Encrypt `blocks`, a whole number of 16-byte blocks.
        fn encrypt_blocks(ctx: &Self::Context, blocks: InOutBuf<'_, '_, u8>);

        /// Decrypt `blocks`, a whole number of 16-byte blocks.
        fn decrypt_blocks(ctx: &Self::Context, blocks: InOutBuf<'_, '_, u8>);
    }

    /// The global [`Aes256Ecb`] implementation.
    pub(crate) struct Aes256EcbImpl;

    /// Register the global [`Aes256Ecb`] implementation.
    macro aes256_ecb_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// AES-256 CBC mode driver.
    #[symbol_prefix = "_embassy_crypto_aes256cbc"]
    pub trait Aes256Cbc {
        /// Opaque storage for the encryptor's key schedule and chaining state.
        #[cfg_attr(target_pointer_width = "32", opaque(size = 528, align = 16))]
        #[opaque(size = 1280, align = 16)]
        pub type EncryptContext: Send + Sync + Clone + Drop;

        /// Opaque storage for the decryptor's key schedule and chaining state.
        #[cfg_attr(target_pointer_width = "32", opaque(size = 528, align = 16))]
        #[opaque(size = 1280, align = 16)]
        pub type DecryptContext: Send + Sync + Clone + Drop;

        /// Initialize an encryptor with a 256-bit key and 128-bit IV.
        fn encrypt_init(key: &[u8; 32], iv: &[u8; 16]) -> Self::EncryptContext;

        /// Initialize a decryptor with a 256-bit key and 128-bit IV.
        fn decrypt_init(key: &[u8; 32], iv: &[u8; 16]) -> Self::DecryptContext;

        /// Encrypt `blocks`, a whole number of 16-byte blocks.
        ///
        /// The chaining state is carried in the context, so a message may be
        /// processed in several calls.
        fn encrypt_blocks(ctx: &mut Self::EncryptContext, blocks: InOutBuf<'_, '_, u8>);

        /// Decrypt `blocks`, a whole number of 16-byte blocks.
        ///
        /// The chaining state is carried in the context, so a message may be
        /// processed in several calls.
        fn decrypt_blocks(ctx: &mut Self::DecryptContext, blocks: InOutBuf<'_, '_, u8>);
    }

    /// The global [`Aes256Cbc`] implementation.
    pub(crate) struct Aes256CbcImpl;

    /// Register the global [`Aes256Cbc`] implementation.
    macro aes256_cbc_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// AES-256 CTR mode driver.
    #[symbol_prefix = "_embassy_crypto_aes256ctr"]
    pub trait Aes256Ctr {
        /// Opaque storage for the key schedule, counter and partial keystream.
        #[cfg_attr(target_pointer_width = "32", opaque(size = 560, align = 16))]
        #[opaque(size = 1280, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Initialize with a 256-bit key and 128-bit initial counter block.
        fn init(key: &[u8; 32], iv: &[u8; 16]) -> Self::Context;

        /// XOR the keystream into `buf`.
        ///
        /// The counter and any unused keystream are carried in the context, so
        /// `buf` need not be block-aligned.
        fn apply_keystream(ctx: &mut Self::Context, buf: InOutBuf<'_, '_, u8>);
    }

    /// The global [`Aes256Ctr`] implementation.
    pub(crate) struct Aes256CtrImpl;

    /// Register the global [`Aes256Ctr`] implementation.
    macro aes256_ctr_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// AES-256 GCM driver.
    ///
    #[symbol_prefix = "_embassy_crypto_aes256gcm"]
    pub trait Aes256Gcm {
        /// Opaque storage for the implementation's key schedule.
        #[cfg_attr(target_pointer_width = "32", opaque(size = 540, align = 16))]
        #[opaque(size = 1280, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Initialize with a 256-bit key.
        fn init(key: &[u8; 32]) -> Self::Context;

        /// Encrypt `buffer` and produce the authentication tag.
        fn encrypt(
            ctx: &Self::Context,
            nonce: &[u8; 12],
            aad: &[u8],
            buffer: InOutBuf<'_, '_, u8>,
            tag: &mut [u8; 16],
        ) -> Result<(), Error>;

        /// Verify the authentication tag and decrypt `buffer`.
        ///
        /// The tag is verified in constant time; on mismatch this returns
        /// [`Error::InvalidSignature`] and the buffer contents are unspecified.
        fn decrypt(
            ctx: &Self::Context,
            nonce: &[u8; 12],
            aad: &[u8],
            buffer: InOutBuf<'_, '_, u8>,
            tag: &[u8; 16],
        ) -> Result<(), Error>;
    }

    /// The global [`Aes256Gcm`] implementation.
    pub(crate) struct Aes256GcmImpl;

    /// Register the global [`Aes256Gcm`] implementation.
    macro aes256_gcm_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// AES-256 CCM driver.
    ///
    #[symbol_prefix = "_embassy_crypto_aes256ccm"]
    pub trait Aes256Ccm {
        /// Opaque storage for the implementation's key schedule.
        #[cfg_attr(target_pointer_width = "32", opaque(size = 512, align = 16))]
        #[opaque(size = 1024, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Initialize with a 256-bit key.
        fn init(key: &[u8; 32]) -> Self::Context;

        /// Encrypt `buffer` and produce the authentication tag.
        ///
        /// The tag length is the length of the `tag` slice. Nonce and tag
        /// lengths not allowed by the spec return [`Error::InvalidInput`].
        fn encrypt(
            ctx: &Self::Context,
            nonce: &[u8],
            aad: &[u8],
            buffer: InOutBuf<'_, '_, u8>,
            tag: &mut [u8],
        ) -> Result<(), Error>;

        /// Verify the authentication tag and decrypt `buffer`.
        ///
        /// The tag length is the length of the `tag` slice. Nonce and tag
        /// lengths not allowed by the spec return [`Error::InvalidInput`].
        /// The tag is verified in constant time; on mismatch this returns
        /// [`Error::InvalidSignature`] and the buffer contents are unspecified.
        fn decrypt(
            ctx: &Self::Context,
            nonce: &[u8],
            aad: &[u8],
            buffer: InOutBuf<'_, '_, u8>,
            tag: &[u8],
        ) -> Result<(), Error>;
    }

    /// The global [`Aes256Ccm`] implementation.
    pub(crate) struct Aes256CcmImpl;

    /// Register the global [`Aes256Ccm`] implementation.
    macro aes256_ccm_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// AES-256 CMAC driver (NIST SP 800-38B).
    #[symbol_prefix = "_embassy_crypto_aes256cmac"]
    pub trait Aes256Cmac {
        /// Opaque storage for the implementation's CMAC state.
        #[cfg_attr(target_pointer_width = "32", opaque(size = 560, align = 16))]
        #[opaque(size = 1280, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Initialize with a 256-bit key.
        fn init(key: &[u8; 32]) -> Self::Context;

        /// Absorb message data.
        fn update(ctx: &mut Self::Context, data: &[u8]);

        /// Finish the computation, writing the tag to `out`.
        fn finalize(ctx: Self::Context, out: &mut [u8; 16]);

        /// Reset the context to its post-init, pre-message state.
        fn reset(ctx: &mut Self::Context);
    }

    /// The global [`Aes256Cmac`] implementation.
    pub(crate) struct Aes256CmacImpl;

    /// Register the global [`Aes256Cmac`] implementation.
    macro aes256_cmac_impl(path = $crate::driver);
}

// ===========================================================================
// ChaCha and ChaCha-Poly1305
// ===========================================================================

unitrait::unitrait! {
    /// ChaCha8 (8 rounds) stream cipher driver.
    #[symbol_prefix = "_embassy_crypto_chacha8"]
    pub trait ChaCha8 {
        /// Opaque storage for the key, nonce, block counter and partial keystream.
        #[opaque(size = 128, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Initialize with a 256-bit key, a 96-bit nonce and the initial 32-bit block counter.
        fn init(key: &[u8; 32], nonce: &[u8; 12], counter: u32) -> Self::Context;

        /// XOR the keystream into `buf`.
        ///
        /// The counter and any unused keystream are carried in the context, so
        /// `buf` need not be block-aligned.
        fn apply_keystream(ctx: &mut Self::Context, buf: InOutBuf<'_, '_, u8>);
    }

    /// The global [`ChaCha8`] implementation.
    pub(crate) struct ChaCha8Impl;

    /// Register the global [`ChaCha8`] implementation.
    macro chacha8_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// ChaCha12 (12 rounds) stream cipher driver.
    #[symbol_prefix = "_embassy_crypto_chacha12"]
    pub trait ChaCha12 {
        /// Opaque storage for the key, nonce, block counter and partial keystream.
        #[opaque(size = 128, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Initialize with a 256-bit key, a 96-bit nonce and the initial 32-bit block counter.
        fn init(key: &[u8; 32], nonce: &[u8; 12], counter: u32) -> Self::Context;

        /// XOR the keystream into `buf`.
        ///
        /// The counter and any unused keystream are carried in the context, so
        /// `buf` need not be block-aligned.
        fn apply_keystream(ctx: &mut Self::Context, buf: InOutBuf<'_, '_, u8>);
    }

    /// The global [`ChaCha12`] implementation.
    pub(crate) struct ChaCha12Impl;

    /// Register the global [`ChaCha12`] implementation.
    macro chacha12_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// ChaCha20 (20 rounds, RFC 8439) stream cipher driver.
    #[symbol_prefix = "_embassy_crypto_chacha20"]
    pub trait ChaCha20 {
        /// Opaque storage for the key, nonce, block counter and partial keystream.
        #[opaque(size = 128, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Initialize with a 256-bit key, a 96-bit nonce and the initial 32-bit block counter.
        fn init(key: &[u8; 32], nonce: &[u8; 12], counter: u32) -> Self::Context;

        /// XOR the keystream into `buf`.
        ///
        /// The counter and any unused keystream are carried in the context, so
        /// `buf` need not be block-aligned.
        fn apply_keystream(ctx: &mut Self::Context, buf: InOutBuf<'_, '_, u8>);
    }

    /// The global [`ChaCha20`] implementation.
    pub(crate) struct ChaCha20Impl;

    /// Register the global [`ChaCha20`] implementation.
    macro chacha20_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// ChaCha20 (20 rounds, original DJB layout) stream cipher driver.
    ///
    /// Unlike the RFC 8439 variant ([`ChaCha20`]), this uses a 64-bit nonce and
    /// a 64-bit block counter, as in the original ChaCha20 paper.
    #[symbol_prefix = "_embassy_crypto_chacha20_djb"]
    pub trait ChaCha20Djb {
        /// Opaque storage for the key, nonce, block counter and partial keystream.
        #[opaque(size = 128, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Initialize with a 256-bit key, a 64-bit nonce and the initial 64-bit block counter.
        fn init(key: &[u8; 32], nonce: &[u8; 8], counter: u64) -> Self::Context;

        /// XOR the keystream into `buf`.
        ///
        /// The counter and any unused keystream are carried in the context, so
        /// `buf` need not be block-aligned.
        fn apply_keystream(ctx: &mut Self::Context, buf: InOutBuf<'_, '_, u8>);
    }

    /// The global [`ChaCha20Djb`] implementation.
    pub(crate) struct ChaCha20DjbImpl;

    /// Register the global [`ChaCha20Djb`] implementation.
    macro chacha20_djb_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// ChaCha8-Poly1305 (8 rounds) driver.
    #[symbol_prefix = "_embassy_crypto_chacha8poly1305"]
    pub trait ChaCha8Poly1305 {
        /// Opaque storage for the implementation's key.
        #[opaque(size = 64, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Initialize with a 256-bit key.
        fn init(key: &[u8; 32]) -> Self::Context;

        /// Encrypt `buffer` and produce the authentication tag.
        fn encrypt(
            ctx: &Self::Context,
            nonce: &[u8; 12],
            aad: &[u8],
            buffer: InOutBuf<'_, '_, u8>,
            tag: &mut [u8; 16],
        ) -> Result<(), Error>;

        /// Verify the authentication tag and decrypt `buffer`.
        ///
        /// The tag is verified in constant time; on mismatch this returns
        /// [`Error::InvalidSignature`] and the buffer contents are unspecified.
        fn decrypt(
            ctx: &Self::Context,
            nonce: &[u8; 12],
            aad: &[u8],
            buffer: InOutBuf<'_, '_, u8>,
            tag: &[u8; 16],
        ) -> Result<(), Error>;
    }

    /// The global [`ChaCha8Poly1305`] implementation.
    pub(crate) struct ChaCha8Poly1305Impl;

    /// Register the global [`ChaCha8Poly1305`] implementation.
    macro chacha8_poly1305_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// ChaCha12-Poly1305 (12 rounds) driver.
    #[symbol_prefix = "_embassy_crypto_chacha12poly1305"]
    pub trait ChaCha12Poly1305 {
        /// Opaque storage for the implementation's key.
        #[opaque(size = 64, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Initialize with a 256-bit key.
        fn init(key: &[u8; 32]) -> Self::Context;

        /// Encrypt `buffer` and produce the authentication tag.
        fn encrypt(
            ctx: &Self::Context,
            nonce: &[u8; 12],
            aad: &[u8],
            buffer: InOutBuf<'_, '_, u8>,
            tag: &mut [u8; 16],
        ) -> Result<(), Error>;

        /// Verify the authentication tag and decrypt `buffer`.
        ///
        /// The tag is verified in constant time; on mismatch this returns
        /// [`Error::InvalidSignature`] and the buffer contents are unspecified.
        fn decrypt(
            ctx: &Self::Context,
            nonce: &[u8; 12],
            aad: &[u8],
            buffer: InOutBuf<'_, '_, u8>,
            tag: &[u8; 16],
        ) -> Result<(), Error>;
    }

    /// The global [`ChaCha12Poly1305`] implementation.
    pub(crate) struct ChaCha12Poly1305Impl;

    /// Register the global [`ChaCha12Poly1305`] implementation.
    macro chacha12_poly1305_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// ChaCha20-Poly1305 (RFC 8439) driver.
    #[symbol_prefix = "_embassy_crypto_chacha20poly1305"]
    pub trait ChaCha20Poly1305 {
        /// Opaque storage for the implementation's key.
        #[opaque(size = 64, align = 16)]
        pub type Context: Send + Sync + Clone + Drop;

        /// Initialize with a 256-bit key.
        fn init(key: &[u8; 32]) -> Self::Context;

        /// Encrypt `buffer` and produce the authentication tag.
        fn encrypt(
            ctx: &Self::Context,
            nonce: &[u8; 12],
            aad: &[u8],
            buffer: InOutBuf<'_, '_, u8>,
            tag: &mut [u8; 16],
        ) -> Result<(), Error>;

        /// Verify the authentication tag and decrypt `buffer`.
        ///
        /// The tag is verified in constant time; on mismatch this returns
        /// [`Error::InvalidSignature`] and the buffer contents are unspecified.
        fn decrypt(
            ctx: &Self::Context,
            nonce: &[u8; 12],
            aad: &[u8],
            buffer: InOutBuf<'_, '_, u8>,
            tag: &[u8; 16],
        ) -> Result<(), Error>;
    }

    /// The global [`ChaCha20Poly1305`] implementation.
    pub(crate) struct ChaCha20Poly1305Impl;

    /// Register the global [`ChaCha20Poly1305`] implementation.
    macro chacha20_poly1305_impl(path = $crate::driver);
}

// ===========================================================================
// P-256 (secp256r1)
// ===========================================================================

/// P-256 (secp256r1) scalar: an integer modulo the curve order `n`, as `32` big-endian bytes.
///
/// Values crossing the driver boundary are canonical, i.e. in `[0, n)`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct P256Scalar(pub [u8; 32]);

/// P-256 (secp256r1) point in affine coordinates: `x` and `y` as `32` big-endian bytes each.
///
/// Values crossing the driver boundary are valid points on the curve. The
/// point at infinity has no affine encoding and is never represented by this
/// type; conversions that can produce it return `None` instead.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct P256Point {
    /// X coordinate.
    pub x: [u8; 32],
    /// Y coordinate.
    pub y: [u8; 32],
}

/// ECDSA/P-256 (secp256r1) signature: canonical `(r, s)`, each in `[1, n)`.
///
/// Signatures produced by drivers are low-S normalized (`s <= n/2`), as TLS 1.3
/// requires. Verification accepts both low-S and high-S signatures.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct P256Signature {
    /// `r` component.
    pub r: P256Scalar,
    /// `s` component.
    pub s: P256Scalar,
}

unitrait::unitrait! {
    /// P-256 (secp256r1) scalar and point arithmetic driver.
    ///
    /// ## Contract
    ///
    /// - Scalars are canonical, in `[0, n)`; results are canonical too.
    /// - All operations must be constant-time, except those with a `_vartime`
    ///   suffix.
    #[symbol_prefix = "_embassy_crypto_p256_arith"]
    pub trait P256Arith {
        /// Opaque storage for the implementation's point representation.
        ///
        /// Implementations pick whatever their arithmetic works in (projective
        /// or Jacobian coordinates, ...), so a chain of operations pays for the
        /// conversion to affine coordinates once, in `point_to_affine`.
        #[opaque(size = 160, align = 16)]
        pub type Point: Copy + Send + Sync;

        /// `a + b mod n`.
        fn scalar_add(a: &P256Scalar, b: &P256Scalar) -> P256Scalar;

        /// `a - b mod n`.
        fn scalar_sub(a: &P256Scalar, b: &P256Scalar) -> P256Scalar;

        /// `a * b mod n`.
        fn scalar_mul(a: &P256Scalar, b: &P256Scalar) -> P256Scalar;

        /// `a^-1 mod n`. `a` is nonzero.
        fn scalar_invert(a: &P256Scalar) -> P256Scalar;

        /// The identity (the point at infinity).
        fn point_identity() -> Self::Point;

        /// Import an affine point, checking that it is on the curve.
        ///
        /// Returns `None` if `p` is not on the curve.
        fn point_from_affine(p: &P256Point) -> Option<Self::Point>;

        /// Import an affine point without checking that it is on the curve.
        ///
        /// `p` must be a valid point on the curve. Passing an invalid point
        /// may panic, hang, or produce wrong results, including ones that
        /// compromise security.
        fn point_from_affine_unchecked(p: &P256Point) -> Self::Point;

        /// The affine coordinates of `p`, or `None` for the identity.
        fn point_to_affine(p: &Self::Point) -> Option<P256Point>;

        /// The point with X coordinate `x` whose Y coordinate is odd iff
        /// `y_is_odd`, as in a compressed SEC1 encoding.
        ///
        /// `x` is public and untrusted, so this may be variable-time. Returns
        /// `None` if `x` is not less than the field prime, or not the X
        /// coordinate of a point on the curve.
        fn point_decompress(x: &[u8; 32], y_is_odd: bool) -> Option<P256Point>;

        /// Whether `p` is the identity.
        fn point_is_identity(p: &Self::Point) -> bool;

        /// `-p`.
        fn point_neg(p: &Self::Point) -> Self::Point;

        /// `p + q`, for any `p` and `q`: equal, opposite or the identity included.
        fn point_add(p: &Self::Point, q: &Self::Point) -> Self::Point;

        /// `k * p`.
        fn point_mul(k: &P256Scalar, p: &Self::Point) -> Self::Point;

        /// `k * G` for the curve's base point `G`.
        fn point_mul_base(k: &P256Scalar) -> Self::Point;

        /// `a * p + b * q`.
        ///
        /// Scalars may be secret. Implementations may share the doublings
        /// between the terms (Strauss's algorithm) as long as the timing does
        /// not depend on the scalars.
        fn point_lincomb(a: &P256Scalar, p: &Self::Point, b: &P256Scalar, q: &Self::Point) -> Self::Point;

        /// `a * p + b * q` for public values.
        ///
        /// What ECDSA verification needs. Implementations may use variable-time
        /// algorithms (Shamir's trick with a signed-digit recoding, ...).
        fn point_lincomb_vartime(a: &P256Scalar, p: &Self::Point, b: &P256Scalar, q: &Self::Point) -> Self::Point;
    }

    /// The global [`P256Arith`] implementation.
    pub(crate) struct P256ArithImpl;

    /// Register the global [`P256Arith`] implementation.
    macro p256_arith_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// P-256 (secp256r1) ECDH driver.
    ///
    /// ## Contract
    ///
    /// - Private scalars are canonical and nonzero; other values return
    ///   [`Error::InvalidKey`].
    /// - No secret-dependent timing with respect to the private scalar.
    /// - Implementations wipe copies of secrets they materialize in RAM.
    #[symbol_prefix = "_embassy_crypto_p256_ecdh"]
    pub trait P256Ecdh {
        /// The public key `k * G` of the private scalar `k`.
        fn public_key(k: &P256Scalar) -> Result<P256Point, Error>;

        /// The shared secret: X coordinate of `k * peer`.
        ///
        /// `peer` is untrusted: implementations validate that it is a point on
        /// the curve and return [`Error::InvalidKey`] otherwise.
        fn shared_secret(k: &P256Scalar, peer: &P256Point) -> Result<[u8; 32], Error>;
    }

    /// The global [`P256Ecdh`] implementation.
    pub(crate) struct P256EcdhImpl;

    /// Register the global [`P256Ecdh`] implementation.
    macro p256_ecdh_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// ECDSA/P-256 (secp256r1) driver, over pre-hashed messages.
    ///
    /// ## Contract
    ///
    /// - Private scalars are canonical and nonzero; other values return
    ///   [`Error::InvalidKey`].
    /// - No secret-dependent timing with respect to the private scalar and the
    ///   nonce.
    /// - Implementations wipe copies of secrets they materialize in RAM.
    #[symbol_prefix = "_embassy_crypto_p256_ecdsa"]
    pub trait P256Ecdsa {
        /// The public key `k * G` of the private scalar `k`.
        fn public_key(k: &P256Scalar) -> Result<P256Point, Error>;

        /// Sign `digest` with the private scalar `k`.
        ///
        /// The nonce is drawn from [`RngImpl`] by rejection sampling into
        /// `[1, n)`. Hardware that generates the nonce on-chip from its own
        /// entropy source may not use [`RngImpl`], and must document it. The
        /// signature is low-S normalized.
        fn sign(k: &P256Scalar, digest: &[u8; 32]) -> Result<P256Signature, Error>;

        /// Verify the signature of `digest` with the public key `q`.
        ///
        /// Accepts both low-S and high-S signatures. `q` is untrusted:
        /// implementations validate that it is a point on the curve. Failure of
        /// any kind is reported as [`Error::InvalidSignature`], except an
        /// invalid `q`, which is [`Error::InvalidKey`]. Only public data is
        /// handled, so this may be variable-time.
        fn verify(q: &P256Point, digest: &[u8; 32], sig: &P256Signature) -> Result<(), Error>;
    }

    /// The global [`P256Ecdsa`] implementation.
    pub(crate) struct P256EcdsaImpl;

    /// Register the global [`P256Ecdsa`] implementation.
    macro p256_ecdsa_impl(path = $crate::driver);
}

// ===========================================================================
// P-384 (secp384r1)
// ===========================================================================

/// P-384 (secp384r1) scalar: an integer modulo the curve order `n`, as `48` big-endian bytes.
///
/// Values crossing the driver boundary are canonical, i.e. in `[0, n)`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct P384Scalar(pub [u8; 48]);

/// P-384 (secp384r1) point in affine coordinates: `x` and `y` as `48` big-endian bytes each.
///
/// Values crossing the driver boundary are valid points on the curve. The
/// point at infinity has no affine encoding and is never represented by this
/// type; conversions that can produce it return `None` instead.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct P384Point {
    /// X coordinate.
    pub x: [u8; 48],
    /// Y coordinate.
    pub y: [u8; 48],
}

/// ECDSA/P-384 (secp384r1) signature: canonical `(r, s)`, each in `[1, n)`.
///
/// Signatures produced by drivers are low-S normalized (`s <= n/2`), as TLS 1.3
/// requires. Verification accepts both low-S and high-S signatures.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct P384Signature {
    /// `r` component.
    pub r: P384Scalar,
    /// `s` component.
    pub s: P384Scalar,
}

unitrait::unitrait! {
    /// P-384 (secp384r1) scalar and point arithmetic driver.
    ///
    /// ## Contract
    ///
    /// - Scalars are canonical, in `[0, n)`; results are canonical too.
    /// - All operations must be constant-time, except those with a `_vartime`
    ///   suffix.
    #[symbol_prefix = "_embassy_crypto_p384_arith"]
    pub trait P384Arith {
        /// Opaque storage for the implementation's point representation.
        ///
        /// Implementations pick whatever their arithmetic works in (projective
        /// or Jacobian coordinates, ...), so a chain of operations pays for the
        /// conversion to affine coordinates once, in `point_to_affine`.
        #[opaque(size = 224, align = 16)]
        pub type Point: Copy + Send + Sync;

        /// `a + b mod n`.
        fn scalar_add(a: &P384Scalar, b: &P384Scalar) -> P384Scalar;

        /// `a - b mod n`.
        fn scalar_sub(a: &P384Scalar, b: &P384Scalar) -> P384Scalar;

        /// `a * b mod n`.
        fn scalar_mul(a: &P384Scalar, b: &P384Scalar) -> P384Scalar;

        /// `a^-1 mod n`. `a` is nonzero.
        fn scalar_invert(a: &P384Scalar) -> P384Scalar;

        /// The identity (the point at infinity).
        fn point_identity() -> Self::Point;

        /// Import an affine point, checking that it is on the curve.
        ///
        /// Returns `None` if `p` is not on the curve.
        fn point_from_affine(p: &P384Point) -> Option<Self::Point>;

        /// Import an affine point without checking that it is on the curve.
        ///
        /// `p` must be a valid point on the curve. Passing an invalid point
        /// may panic, hang, or produce wrong results, including ones that
        /// compromise security.
        fn point_from_affine_unchecked(p: &P384Point) -> Self::Point;

        /// The affine coordinates of `p`, or `None` for the identity.
        fn point_to_affine(p: &Self::Point) -> Option<P384Point>;

        /// The point with X coordinate `x` whose Y coordinate is odd iff
        /// `y_is_odd`, as in a compressed SEC1 encoding.
        ///
        /// `x` is public and untrusted, so this may be variable-time. Returns
        /// `None` if `x` is not less than the field prime, or not the X
        /// coordinate of a point on the curve.
        fn point_decompress(x: &[u8; 48], y_is_odd: bool) -> Option<P384Point>;

        /// Whether `p` is the identity.
        fn point_is_identity(p: &Self::Point) -> bool;

        /// `-p`.
        fn point_neg(p: &Self::Point) -> Self::Point;

        /// `p + q`, for any `p` and `q`: equal, opposite or the identity included.
        fn point_add(p: &Self::Point, q: &Self::Point) -> Self::Point;

        /// `k * p`.
        fn point_mul(k: &P384Scalar, p: &Self::Point) -> Self::Point;

        /// `k * G` for the curve's base point `G`.
        fn point_mul_base(k: &P384Scalar) -> Self::Point;

        /// `a * p + b * q`.
        ///
        /// Scalars may be secret. Implementations may share the doublings
        /// between the terms (Strauss's algorithm) as long as the timing does
        /// not depend on the scalars.
        fn point_lincomb(a: &P384Scalar, p: &Self::Point, b: &P384Scalar, q: &Self::Point) -> Self::Point;

        /// `a * p + b * q` for public values.
        ///
        /// What ECDSA verification needs. Implementations may use variable-time
        /// algorithms (Shamir's trick with a signed-digit recoding, ...).
        fn point_lincomb_vartime(a: &P384Scalar, p: &Self::Point, b: &P384Scalar, q: &Self::Point) -> Self::Point;
    }

    /// The global [`P384Arith`] implementation.
    pub(crate) struct P384ArithImpl;

    /// Register the global [`P384Arith`] implementation.
    macro p384_arith_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// P-384 (secp384r1) ECDH driver.
    ///
    /// ## Contract
    ///
    /// - Private scalars are canonical and nonzero; other values return
    ///   [`Error::InvalidKey`].
    /// - No secret-dependent timing with respect to the private scalar.
    /// - Implementations wipe copies of secrets they materialize in RAM.
    #[symbol_prefix = "_embassy_crypto_p384_ecdh"]
    pub trait P384Ecdh {
        /// The public key `k * G` of the private scalar `k`.
        fn public_key(k: &P384Scalar) -> Result<P384Point, Error>;

        /// The shared secret: X coordinate of `k * peer`.
        ///
        /// `peer` is untrusted: implementations validate that it is a point on
        /// the curve and return [`Error::InvalidKey`] otherwise.
        fn shared_secret(k: &P384Scalar, peer: &P384Point) -> Result<[u8; 48], Error>;
    }

    /// The global [`P384Ecdh`] implementation.
    pub(crate) struct P384EcdhImpl;

    /// Register the global [`P384Ecdh`] implementation.
    macro p384_ecdh_impl(path = $crate::driver);
}

unitrait::unitrait! {
    /// ECDSA/P-384 (secp384r1) driver, over pre-hashed messages.
    ///
    /// ## Contract
    ///
    /// - Private scalars are canonical and nonzero; other values return
    ///   [`Error::InvalidKey`].
    /// - No secret-dependent timing with respect to the private scalar and the
    ///   nonce.
    /// - Implementations wipe copies of secrets they materialize in RAM.
    #[symbol_prefix = "_embassy_crypto_p384_ecdsa"]
    pub trait P384Ecdsa {
        /// The public key `k * G` of the private scalar `k`.
        fn public_key(k: &P384Scalar) -> Result<P384Point, Error>;

        /// Sign `digest` with the private scalar `k`.
        ///
        /// The nonce is drawn from [`RngImpl`] by rejection sampling into
        /// `[1, n)`. Hardware that generates the nonce on-chip from its own
        /// entropy source may not use [`RngImpl`], and must document it. The
        /// signature is low-S normalized.
        fn sign(k: &P384Scalar, digest: &[u8; 48]) -> Result<P384Signature, Error>;

        /// Verify the signature of `digest` with the public key `q`.
        ///
        /// Accepts both low-S and high-S signatures. `q` is untrusted:
        /// implementations validate that it is a point on the curve. Failure of
        /// any kind is reported as [`Error::InvalidSignature`], except an
        /// invalid `q`, which is [`Error::InvalidKey`]. Only public data is
        /// handled, so this may be variable-time.
        fn verify(q: &P384Point, digest: &[u8; 48], sig: &P384Signature) -> Result<(), Error>;
    }

    /// The global [`P384Ecdsa`] implementation.
    pub(crate) struct P384EcdsaImpl;

    /// Register the global [`P384Ecdsa`] implementation.
    macro p384_ecdsa_impl(path = $crate::driver);
}

// ===========================================================================
// X25519
// ===========================================================================

/// X25519 private key: a 32-byte Curve25519 scalar, little-endian (RFC 7748).
///
/// Stored unclamped; drivers clamp as part of the X25519 function.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct X25519SecretKey(pub [u8; 32]);

/// X25519 public key: a 32-byte Curve25519 u-coordinate, little-endian (RFC 7748).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct X25519PublicKey(pub [u8; 32]);

unitrait::unitrait! {
    /// X25519 (Curve25519 ECDH, RFC 7748) driver.
    ///
    /// ## Contract
    ///
    /// - No secret-dependent timing with respect to the private scalar.
    /// - Implementations wipe copies of secrets they materialize in RAM.
    #[symbol_prefix = "_embassy_crypto_x25519"]
    pub trait X25519 {
        /// The public key `X25519(k, 9)` of the private scalar `k`.
        fn public_key(k: &X25519SecretKey) -> Result<X25519PublicKey, Error>;

        /// The shared secret `X25519(k, peer)`.
        ///
        /// X25519 accepts every 32-byte string as a public key, so no validation
        /// is performed on `peer`. The public API rejects an all-zero shared
        /// secret (a low-order peer point) itself.
        fn shared_secret(k: &X25519SecretKey, peer: &X25519PublicKey) -> Result<[u8; 32], Error>;
    }

    /// The global [`X25519`] implementation.
    pub(crate) struct X25519Impl;

    /// Register the global [`X25519`] implementation.
    macro x25519_impl(path = $crate::driver);
}

// ===========================================================================
// Ed25519
// ===========================================================================

/// Ed25519 private key: the 32-byte seed of RFC 8032 section 5.1.5.
///
/// The scalar and the prefix are derived from it by hashing, so any 32-byte
/// string is a valid key.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Ed25519SecretKey(pub [u8; 32]);

/// Ed25519 public key: a compressed edwards25519 point, 32 bytes little-endian (RFC 8032 section 5.1.2).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Ed25519PublicKey(pub [u8; 32]);

/// Ed25519 signature: `R || S`, a compressed point and a little-endian scalar (RFC 8032 section 5.1.6).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Ed25519Signature(pub [u8; 64]);

unitrait::unitrait! {
    /// Ed25519 (EdDSA over edwards25519, RFC 8032) driver.
    ///
    /// Pure Ed25519: the message is signed directly, not pre-hashed, and there is no context string.
    ///
    /// ## Contract
    ///
    /// - No secret-dependent timing with respect to the private key.
    /// - Implementations wipe copies of secrets they materialize in RAM.
    #[symbol_prefix = "_embassy_crypto_ed25519"]
    pub trait Ed25519 {
        /// The public key `A = s * B` of the seed `k`, as in RFC 8032 section 5.1.5.
        fn public_key(k: &Ed25519SecretKey) -> Result<Ed25519PublicKey, Error>;

        /// Sign `msg` with the seed `k`, as in RFC 8032 section 5.1.6.
        ///
        /// Ed25519 signatures are deterministic: the nonce is derived from the
        /// key and the message, so no random source is used.
        fn sign(k: &Ed25519SecretKey, msg: &[u8]) -> Result<Ed25519Signature, Error>;

        /// Verify the signature of `msg` with the public key `a`, as in RFC 8032 section 5.1.7.
        ///
        /// `a` and `sig` are untrusted. Implementations decode `a` and `R`,
        /// rejecting encodings that are not points on the curve, and reject
        /// `S` outside `[0, L)`, where `L` is the group order, so that signatures
        /// are not malleable (RFC 8032 section 8.4). Failure of any kind is
        /// reported as [`Error::InvalidSignature`], except an undecodable `a`,
        /// which is [`Error::InvalidKey`]. Only public data is handled, so this
        /// may be variable-time.
        fn verify(a: &Ed25519PublicKey, msg: &[u8], sig: &Ed25519Signature) -> Result<(), Error>;
    }

    /// The global [`Ed25519`] implementation.
    pub(crate) struct Ed25519Impl;

    /// Register the global [`Ed25519`] implementation.
    macro ed25519_impl(path = $crate::driver);
}

// ===========================================================================
// ML-KEM-768
// ===========================================================================

/// ML-KEM-768 encapsulation key `ek`: `t ‖ ρ`, `1184` bytes (FIPS 203 Table 2).
///
/// Encapsulation keys are untrusted: [`MlKem768::encapsulate`] runs the check
/// of FIPS 203 section 7.2 and rejects a malformed one with
/// [`Error::InvalidKey`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct MlKem768EncapsulationKey(pub [u8; 1184]);

/// ML-KEM-768 decapsulation key `dk`: `dk_PKE ‖ ek ‖ H(ek) ‖ Z`, `2400` bytes
/// (FIPS 203 `ML-KEM.KeyGen_internal`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct MlKem768DecapsulationKey(pub [u8; 2400]);

/// ML-KEM-768 ciphertext `c`, `1088` bytes (FIPS 203 Table 2).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct MlKem768Ciphertext(pub [u8; 1088]);

unitrait::unitrait! {
    /// ML-KEM-768 (FIPS 203) driver.
    ///
    /// ## Contract
    ///
    /// - Randomness is an explicit input: `d` and `z` of `ML-KEM.KeyGen_internal`
    ///   and `m` of `ML-KEM.Encaps_internal`. The public API draws them from
    ///   [`RngImpl`], which is what makes known-answer tests possible and lets
    ///   a caller supply its own DRBG.
    /// - `encapsulate` rejects an encapsulation key that fails the check of
    ///   FIPS 203 section 7.2 with [`Error::InvalidKey`], and `decapsulate`
    ///   rejects a decapsulation key that fails the checks of FIPS 203
    ///   section 7.3 the same way.
    /// - For keys that pass those checks `decapsulate` is total: a ciphertext
    ///   that does not decrypt returns the implicit rejection shared secret
    ///   FIPS 203 prescribes, not an error.
    /// - No secret-dependent timing with respect to `dk`, `d`, `z` and `m`.
    /// - Implementations wipe copies of secrets they materialize in RAM.
    #[symbol_prefix = "_embassy_crypto_ml_kem_768"]
    pub trait MlKem768 {
        /// `ML-KEM.KeyGen_internal(d, z)`: the decapsulation key of a fresh
        /// key pair.
        ///
        /// The encapsulation key of the pair is `dk[1152..2336]`, as
        /// `ML-KEM.KeyGen_internal` lays `dk` out; the public API recovers it
        /// from there.
        fn keygen(d: &[u8; 32], z: &[u8; 32]) -> Result<MlKem768DecapsulationKey, Error>;

        /// `ML-KEM.Encaps_internal(ek, m)`: the ciphertext and shared secret of
        /// an encapsulation to `ek` with the randomness `m`.
        fn encapsulate(ek: &MlKem768EncapsulationKey, m: &[u8; 32])
            -> Result<(MlKem768Ciphertext, [u8; 32]), Error>;

        /// `ML-KEM.Decaps(dk, ct)`: the shared secret of `ct`.
        fn decapsulate(dk: &MlKem768DecapsulationKey, ct: &MlKem768Ciphertext) -> Result<[u8; 32], Error>;
    }

    /// The global [`MlKem768`] implementation.
    pub(crate) struct MlKem768Impl;

    /// Register the global [`MlKem768`] implementation.
    macro ml_kem_768_impl(path = $crate::driver);
}

// ===========================================================================
// ML-DSA-65
// ===========================================================================

/// ML-DSA-65 signing key, as its seed `ξ`: `32` bytes (FIPS 204
/// `ML-DSA.KeyGen_internal`).
///
/// The seed is the key: drivers expand it to `ρ ‖ K ‖ tr ‖ s1 ‖ s2 ‖ t0` as
/// they need it. Every seed gives a valid key pair, so there is nothing to
/// validate, and the expanded encoding of FIPS 204 `skEncode` never crosses
/// this boundary.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct MlDsa65SigningKey(pub [u8; 32]);

/// ML-DSA-65 verifying key `pk`: `ρ ‖ t1`, `1952` bytes (FIPS 204 Table 2,
/// `pkEncode`). Every byte string of this length decodes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct MlDsa65VerifyingKey(pub [u8; 1952]);

/// ML-DSA-65 signature `σ`: `c̃ ‖ z ‖ h`, `3309` bytes (FIPS 204 Table 2,
/// `sigEncode`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct MlDsa65Signature(pub [u8; 3309]);

unitrait::unitrait! {
    /// ML-DSA-65 (FIPS 204) driver.
    ///
    /// Pure ML-DSA only: `HashML-DSA` (the pre-hash variant) is not offered.
    /// The external-`μ` entry points sign and verify a message representative
    /// `μ` computed by the caller, as FIPS 204 section 6.2 permits.
    ///
    /// ## Contract
    ///
    /// - Signing keys are seeds `ξ` (see [`MlDsa65SigningKey`]): each call
    ///   runs `ML-DSA.KeyGen_internal(ξ)` for the part of the key it needs.
    /// - Signatures are hedged by default: `rnd` of `ML-DSA.Sign_internal` is
    ///   drawn from the registered [`Rng`]. Hardware that generates it
    ///   on-chip from its own entropy source may not use [`Rng`], and must
    ///   document it.
    ///   With `deterministic` set, `rnd` is all zero instead: the
    ///   deterministic variant of FIPS 204, which is what makes known-answer
    ///   tests possible.
    /// - A context string longer than 255 bytes is rejected with
    ///   [`Error::InvalidInput`], by signing and verification alike.
    /// - Verification failure of any kind, malformed signature encodings
    ///   included, is [`Error::InvalidSignature`]. Only public data is
    ///   handled there, so it may be variable-time.
    /// - No secret-dependent timing with respect to `ξ` and `rnd`.
    /// - Implementations wipe copies of secrets they materialize in RAM.
    #[symbol_prefix = "_embassy_crypto_ml_dsa_65"]
    pub trait MlDsa65 {
        /// The verifying key of the pair `ξ` generates: `pk` of
        /// `ML-DSA.KeyGen_internal(ξ)`.
        fn public_key(sk: &MlDsa65SigningKey) -> Result<MlDsa65VerifyingKey, Error>;

        /// `ML-DSA.Sign(sk, M, ctx)`: the signature of `msg` under the
        /// context string `ctx`, hedged unless `deterministic`.
        fn sign(sk: &MlDsa65SigningKey, ctx: &[u8], msg: &[u8], deterministic: bool) -> Result<MlDsa65Signature, Error>;

        /// `ML-DSA.Sign_internal` on the message representative `μ` (64
        /// bytes), hedged unless `deterministic`.
        fn sign_mu(sk: &MlDsa65SigningKey, mu: &[u8; 64], deterministic: bool) -> Result<MlDsa65Signature, Error>;

        /// `ML-DSA.Verify(pk, M, σ, ctx)`.
        fn verify(pk: &MlDsa65VerifyingKey, ctx: &[u8], msg: &[u8], sig: &MlDsa65Signature) -> Result<(), Error>;

        /// `ML-DSA.Verify_internal` on the message representative `μ`.
        fn verify_mu(pk: &MlDsa65VerifyingKey, mu: &[u8; 64], sig: &MlDsa65Signature) -> Result<(), Error>;
    }

    /// The global [`MlDsa65`] implementation.
    pub(crate) struct MlDsa65Impl;

    /// Register the global [`MlDsa65`] implementation.
    macro ml_dsa_65_impl(path = $crate::driver);
}
