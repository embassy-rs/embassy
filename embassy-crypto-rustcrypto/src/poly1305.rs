macro_rules! poly1305_driver {
    ($feature:literal, $driver:ident, $trait:ident, $register:ident) => {
        #[cfg(feature = $feature)]
        mod $driver {
            use poly1305::universal_hash::{Block, KeyInit, UniversalHash};
            use poly1305::{Key, Poly1305};

            type Blk = Block<Poly1305>;

            /// State plus a buffer for a trailing partial block: whole blocks go
            /// through `UniversalHash::update`, and the buffered tail is finished
            /// with `compute_unpadded`, whose suppressed-high-bit final block
            /// is exactly the mandatory 1 bit of RFC 8439 section 2.5.1. On
            /// x86-64 the crate picks its AVX2 backend at runtime.
            pub struct Context {
                poly: Poly1305,
                buf: [u8; 16],
                buflen: usize,
            }

            struct Driver;

            impl embassy_crypto::driver::$trait for Driver {
                type Context = Context;

                fn init(key: &[u8; 32]) -> Self::Context {
                    Context {
                        poly: Poly1305::new(&Key::try_from(&key[..]).unwrap()),
                        buf: [0; 16],
                        buflen: 0,
                    }
                }

                fn update(ctx: &mut Self::Context, mut data: &[u8]) {
                    // Complete the leftover partial block, if any.
                    if ctx.buflen != 0 {
                        let take = (16 - ctx.buflen).min(data.len());
                        ctx.buf[ctx.buflen..ctx.buflen + take].copy_from_slice(&data[..take]);
                        ctx.buflen += take;
                        data = &data[take..];
                        if ctx.buflen == 16 {
                            let block = Blk::try_from(&ctx.buf[..]).unwrap();
                            ctx.poly.update(core::slice::from_ref(&block));
                            ctx.buflen = 0;
                        }
                    }
                    if data.is_empty() {
                        // The partial buffer still holds `buflen` bytes; keep it.
                        return;
                    }

                    let mut chunks = data.chunks_exact(16);
                    for chunk in &mut chunks {
                        let block = Blk::try_from(chunk).unwrap();
                        ctx.poly.update(core::slice::from_ref(&block));
                    }
                    let rem = chunks.remainder();
                    ctx.buf[..rem.len()].copy_from_slice(rem);
                    ctx.buflen = rem.len();
                }

                fn finalize(ctx: Self::Context, out: &mut [u8; 16]) {
                    let ctx = ctx;
                    if ctx.buflen != 0 {
                        out.copy_from_slice(&ctx.poly.compute_unpadded(&ctx.buf[..ctx.buflen]));
                    } else {
                        out.copy_from_slice(&ctx.poly.finalize());
                    }
                }
            }

            embassy_crypto::$register!(Driver);
        }
    };
}

poly1305_driver!("embassy-crypto-poly1305", poly1305_driver, Poly1305, poly1305_impl);
