//! ChaCha stream ciphers and ChaCha-Poly1305 authenticated encryption.
//!
//! ChaCha20 and ChaCha20-Poly1305 are the RFC 8439 algorithms. ChaCha8 and
//! ChaCha12 are the reduced-round variants from the original ChaCha paper, with
//! the same key, nonce and counter layout; they are faster but have a smaller
//! security margin. Each is served by the driver registered for it; see [`driver`].

use crate::Error;
use crate::driver::{self, InOutBuf};

#[inline]
fn inout<'i, 'o>(input: &'i [u8], output: &'o mut [u8]) -> Result<InOutBuf<'i, 'o, u8>, Error> {
    InOutBuf::new(input, output).map_err(|_| Error::InvalidInput)
}

macro_rules! impl_stream {
    ($(#[$meta:meta])* $name:ident, $drv:ident, $ctx:ident) => {
        $(#[$meta])*
        ///
        /// Stream cipher with a 256-bit key, a 96-bit nonce and a 32-bit block
        /// counter. Encryption and decryption are the same operation. Data of any
        /// length is accepted, in any number of calls: the keystream position is
        /// kept across calls. The (key, nonce) pair must never be reused.
        #[derive(Clone)]
        pub struct $name {
            ctx: driver::$ctx,
        }

        impl $name {
            /// Size of the key, in bytes.
            pub const KEY_SIZE: usize = 32;

            /// Size of the nonce, in bytes.
            pub const NONCE_SIZE: usize = 12;

            /// Initialize with `key` and `nonce`, starting at block counter 0.
            #[inline]
            pub fn new(key: &[u8; 32], nonce: &[u8; 12]) -> Self {
                Self::with_counter(key, nonce, 0)
            }

            /// Initialize with `key` and `nonce`, starting at block `counter`.
            #[inline]
            pub fn with_counter(key: &[u8; 32], nonce: &[u8; 12], counter: u32) -> Self {
                Self {
                    ctx: driver::$drv::init(key, nonce, counter),
                }
            }

            /// XOR the keystream into `buf`.
            #[inline]
            pub fn apply_keystream(&mut self, buf: &mut [u8]) {
                driver::$drv::apply_keystream(&mut self.ctx, buf.into());
            }

            /// XOR the keystream with `input`, writing the result to `output`.
            #[inline]
            pub fn apply_keystream_to(&mut self, input: &[u8], output: &mut [u8]) -> Result<(), Error> {
                driver::$drv::apply_keystream(&mut self.ctx, inout(input, output)?);
                Ok(())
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

macro_rules! impl_aead {
    ($(#[$meta:meta])* $name:ident, $drv:ident, $ctx:ident) => {
        $(#[$meta])*
        ///
        /// Authenticated encryption with a 256-bit key, a 96-bit nonce and a 128-bit
        /// tag. The nonce must never repeat for a given key.
        #[derive(Clone)]
        pub struct $name {
            ctx: driver::$ctx,
        }

        impl $name {
            /// Size of the key, in bytes.
            pub const KEY_SIZE: usize = 32;

            /// Size of the nonce, in bytes.
            pub const NONCE_SIZE: usize = 12;

            /// Size of the tag, in bytes.
            pub const TAG_SIZE: usize = 16;

            /// Initialize with `key`.
            #[inline]
            pub fn new(key: &[u8; 32]) -> Self {
                Self {
                    ctx: driver::$drv::init(key),
                }
            }

            /// Encrypt `buf` in place, authenticating it and `aad`, and return the tag.
            #[inline]
            pub fn encrypt(&self, nonce: &[u8; 12], aad: &[u8], buf: &mut [u8]) -> Result<[u8; 16], Error> {
                let mut tag = [0u8; 16];
                driver::$drv::encrypt(&self.ctx, nonce, aad, buf.into(), &mut tag)?;
                Ok(tag)
            }

            /// Encrypt `input` to `output`, authenticating it and `aad`, and return the tag.
            #[inline]
            pub fn encrypt_to(
                &self,
                nonce: &[u8; 12],
                aad: &[u8],
                input: &[u8],
                output: &mut [u8],
            ) -> Result<[u8; 16], Error> {
                let mut tag = [0u8; 16];
                driver::$drv::encrypt(&self.ctx, nonce, aad, inout(input, output)?, &mut tag)?;
                Ok(tag)
            }

            /// Verify `tag` over `buf` and `aad`, then decrypt `buf` in place.
            ///
            /// On [`Error::InvalidSignature`] the contents of `buf` are unspecified.
            #[inline]
            pub fn decrypt(&self, nonce: &[u8; 12], aad: &[u8], buf: &mut [u8], tag: &[u8; 16]) -> Result<(), Error> {
                driver::$drv::decrypt(&self.ctx, nonce, aad, buf.into(), tag)
            }

            /// Verify `tag` over `input` and `aad`, then decrypt `input` to `output`.
            ///
            /// On [`Error::InvalidSignature`] the contents of `output` are unspecified.
            #[inline]
            pub fn decrypt_to(
                &self,
                nonce: &[u8; 12],
                aad: &[u8],
                input: &[u8],
                output: &mut [u8],
                tag: &[u8; 16],
            ) -> Result<(), Error> {
                driver::$drv::decrypt(&self.ctx, nonce, aad, inout(input, output)?, tag)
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

impl_stream!(
    /// ChaCha8: ChaCha with 8 rounds.
    ChaCha8,
    ChaCha8Impl,
    ChaCha8ImplContext
);
impl_stream!(
    /// ChaCha12: ChaCha with 12 rounds.
    ChaCha12,
    ChaCha12Impl,
    ChaCha12ImplContext
);
impl_stream!(
    /// ChaCha20 (RFC 8439).
    ChaCha20,
    ChaCha20Impl,
    ChaCha20ImplContext
);

impl_aead!(
    /// ChaCha8-Poly1305: ChaCha20-Poly1305 with the 8-round ChaCha8 in place of ChaCha20.
    ChaCha8Poly1305,
    ChaCha8Poly1305Impl,
    ChaCha8Poly1305ImplContext
);
impl_aead!(
    /// ChaCha12-Poly1305: ChaCha20-Poly1305 with the 12-round ChaCha12 in place of ChaCha20.
    ChaCha12Poly1305,
    ChaCha12Poly1305Impl,
    ChaCha12Poly1305ImplContext
);
impl_aead!(
    /// ChaCha20-Poly1305 (RFC 8439).
    ChaCha20Poly1305,
    ChaCha20Poly1305Impl,
    ChaCha20Poly1305ImplContext
);

/// Original ("DJB") ChaCha20 layout: a64-bit block counter in state words
/// 12–13 and a64-bit nonce in words14–15, as defined by Bernstein before
/// RFC8439 reorganized them into a32-bit counter and a96-bit nonce (see
/// [`ChaCha20`]).
///
/// Stream cipher with a256-bit key. Encryption and decryption are the same
/// operation. Data of any length is accepted, in any number of calls: the
/// keystream position is kept across calls. The (key, nonce) pair must never
/// be reused.
///
/// This is the layout OpenSSH's `chacha20-poly1305@openssh.com` operates in:
/// the nonce is the packet sequence number in **big-endian** byte order, and
/// the block counter restarts at0 for every packet — block0 yields the
/// Poly1305 key, block1 onwards encrypts the payload. The endianness is not
/// a detail: little-endian sequence numbers produce a different keystream
/// from sequence number1 onward, while sequence number0 is identical under
/// both encodings, which hides the mistake during the first packet of a
/// handshake.
///
/// For counters below2^32 both layouts produce identical state when
/// [`ChaCha20`]'s nonce is four zero bytes followed by the same8-byte nonce;
/// that equivalence is a useful cross-check between the two types, but code
/// that depends on it is relying on an undocumented padding convention —
/// this type exists so callers do not have to.
#[derive(Clone)]
pub struct ChaCha20Djb {
    ctx: driver::ChaCha20DjbImplContext,
}

impl ChaCha20Djb {
    /// Size of the key, in bytes.
    pub const KEY_SIZE: usize = 32;

    /// Size of the nonce, in bytes.
    pub const NONCE_SIZE: usize = 8;

    /// Initialize with `key` and `nonce`, starting at block counter 0.
    #[inline]
    pub fn new(key: &[u8; 32], nonce: &[u8; 8]) -> Self {
        Self::with_counter(key, nonce, 0)
    }

    /// Initialize with `key` and `nonce`, starting at block `counter`.
    #[inline]
    pub fn with_counter(key: &[u8; 32], nonce: &[u8; 8], counter: u64) -> Self {
        Self {
            ctx: driver::ChaCha20DjbImpl::init(key, nonce, counter),
        }
    }

    /// XOR the keystream into `buf`.
    #[inline]
    pub fn apply_keystream(&mut self, buf: &mut [u8]) {
        driver::ChaCha20DjbImpl::apply_keystream(&mut self.ctx, buf.into());
    }

    /// XOR the keystream with `input`, writing the result to `output`.
    #[inline]
    pub fn apply_keystream_to(&mut self, input: &[u8], output: &mut [u8]) -> Result<(), Error> {
        driver::ChaCha20DjbImpl::apply_keystream(&mut self.ctx, inout(input, output)?);
        Ok(())
    }
}

impl core::fmt::Debug for ChaCha20Djb {
    #[inline]
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ChaCha20Djb").finish_non_exhaustive()
    }
}
