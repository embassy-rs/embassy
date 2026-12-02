macro_rules! poly1305_driver {
    ($feature:literal, $driver:ident, $trait:ident, $register:ident) => {
        #[cfg(feature = $feature)]
        mod $driver {
            struct Driver;

            impl embassy_crypto::driver::$trait for Driver {
                type Context = ();

                fn init(_: &[u8; 32]) -> Self::Context {
                    unreachable!()
                }

                fn update(_: &mut Self::Context, _: &[u8]) {
                    unreachable!()
                }

                fn finalize(_: Self::Context, _: &mut [u8; 16]) {
                    unreachable!()
                }
            }

            embassy_crypto::$register!(Driver);
        }
    };
}

poly1305_driver!("embassy-crypto-poly1305", poly1305_driver, Poly1305, poly1305_impl);
