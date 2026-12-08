//! Poly1305 one-time authenticator (RFC 8439).
//!
//! Poly1305 authenticates a single message under a single-use 256-bit key and
//! produces a 128-bit tag. Served by the driver registered for it; see
//! [`driver`](crate::driver).
//!
//! # ⚠️ One-time keys
//!
//! **A Poly1305 key must authenticate exactly one message.** Reusing a key for
//! a second message, or reusing a (key, nonce) pair of the keystream the key
//! was derived from, reveals the key and forges tags for arbitrary messages.
//! Unlike an HMAC key, a Poly1305 key is *not* reusable, and this API
//! deliberately offers no way to reset or clone a context: `finalize` consumes
//! it.
//!
//! Deriving a fresh key per message (e.g. from a cipher such as ChaCha20 as in
//! ChaCha20-Poly1305, or from HKDF) is the caller's responsibility.

use crate::driver;

/// Poly1305 one-time authenticator.
///
/// Keys are 256 bits and tags are 128 bits; see the [module
/// documentation](self) for the one-time-key requirements.
///
/// # Example
///
/// ```ignore
/// let tag = Poly1305::mac(&key, b"hello world");
///
/// // Verification, in constant time:
/// let mut mac = Poly1305::new(&key);
/// mac.update(b"hello world");
/// mac.verify(&tag).unwrap();
/// ```
pub struct Poly1305 {
    ctx: driver::Poly1305ImplContext,
}

impl Poly1305 {
    /// Size of the key, in bytes.
    pub const KEY_SIZE: usize = 32;

    /// Size of the tag, in bytes.
    pub const OUTPUT_SIZE: usize = 16;

    /// Start a new MAC computation with the one-time `key`.
    ///
    /// The key must not be used to authenticate any other message; see the
    /// [module documentation](self).
    #[inline]
    pub fn new(key: &[u8; 32]) -> Self {
        Self {
            ctx: driver::Poly1305Impl::init(key),
        }
    }

    /// Absorb `data`.
    ///
    /// Data of any length is accepted, in any number of calls.
    #[inline]
    pub fn update(&mut self, data: &[u8]) {
        driver::Poly1305Impl::update(&mut self.ctx, data);
    }

    /// Finish the computation and return the tag.
    ///
    /// This consumes the context: the one-time key cannot be used again.
    #[inline]
    pub fn finalize(self) -> [u8; 16] {
        let mut out = [0u8; 16];
        driver::Poly1305Impl::finalize(self.ctx, &mut out);
        out
    }

    /// Finish the computation and compare the tag with `tag` in constant time.
    ///
    /// Returns [`Error::InvalidSignature`](crate::Error::InvalidSignature) on
    /// mismatch. The full tag is always compared; unlike HMAC, truncated tags
    /// are not supported.
    #[inline]
    pub fn verify(self, tag: &[u8; 16]) -> Result<(), crate::Error> {
        let out = self.finalize();
        if !crate::ct::eq(&out, tag) {
            return Err(crate::Error::InvalidSignature);
        }
        Ok(())
    }

    /// Compute the tag of `data` under the one-time `key` in one call.
    #[inline]
    pub fn mac(key: &[u8; 32], data: &[u8]) -> [u8; 16] {
        let mut m = Self::new(key);
        m.update(data);
        m.finalize()
    }
}

impl core::fmt::Debug for Poly1305 {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Poly1305").finish_non_exhaustive()
    }
}
