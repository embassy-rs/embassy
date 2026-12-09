//! Public Key Accelerator (PKA)
//!
//! This module provides hardware-accelerated public key cryptographic operations using the PKA
//! peripheral. The PKA can accelerate:
//!
//! - **ECDSA**: Signature generation and verification
//! - **ECDH**: Elliptic Curve Diffie-Hellman key agreement (via scalar multiplication)
//! - **RSA**: Encryption, decryption, and signing (via modular exponentiation)
//! - **Arithmetic**: Modular operations, Montgomery multiplication
//!
//! # Supported Operations
//!
//! | Operation | Mode | Description |
//! |-----------|------|-------------|
//! | Modular Exponentiation | 0x00 | RSA encryption/decryption |
//! | Montgomery Parameter | 0x01 | Compute Montgomery parameter for RSA |
//! | RSA CRT Exponentiation | 0x07 | Fast RSA with Chinese Remainder Theorem |
//! | Modular Inversion | 0x08 | Compute modular inverse |
//! | ECC Scalar Multiplication | 0x20 | ECDH key agreement, point multiplication |
//! | ECDSA Sign | 0x24 | Generate ECDSA signatures |
//! | ECDSA Verify | 0x26 | Verify ECDSA signatures |
//! | Point Check | 0x28 | Validate point is on curve |
//!
//! Three hardware revisions are supported: `pka_v1a` (STM32H5, H7RS, WBA),
//! `pka_v1b` (STM32U3, U5) and `pka_v1c` (STM32L4+, L5, WB, WL). The older
//! `pka_v1c` has a different RAM layout, no RAM initialization from the RNG
//! and no operation error flag, and lacks the protected exponentiation, the
//! complete point addition, the double base ladder and the projective to
//! affine conversion, so those methods do not exist there. Its scalar
//! multiplication also does not report the point at infinity.
//!
//! # Example - ECDSA Signature Verification (async)
//!
//! ```no_run
//! use embassy_stm32::pka::{Pka, EcdsaCurveParams, EcdsaPublicKey, EcdsaSignature};
//!
//! let mut pka = Pka::new(p.PKA, Irqs);
//! let params = EcdsaCurveParams::nist_p256();
//!
//! let public_key = EcdsaPublicKey {
//!     x: &pub_key_x,
//!     y: &pub_key_y,
//! };
//!
//! let signature = EcdsaSignature {
//!     r: &sig_r,
//!     s: &sig_s,
//! };
//!
//! let valid = pka.ecdsa_verify(&params, &public_key, &signature, &hash).await?;
//! ```
//!
//! For blocking use, swap `Pka::new` for `Pka::new_blocking` and call
//! `pka.ecdsa_verify_blocking(...)` etc. without `.await`.
//!
//! # RAM scrubbing
//!
//! Operations do **not** clear the RAM between calls. After a sensitive
//! operation (one that touched a private key -- e.g. `ecdsa_sign`, `ecc_mul`
//! with a private scalar, `modular_exp` with a private exponent), the
//! intermediate values remain in PKA RAM until overwritten. To explicitly
//! scrub the RAM between sensitive operations, call [`Pka::scrub`]:
//!
//! ```no_run
//! pka.ecdsa_sign(&curve, &priv_key, &k, &hash, &mut sig_r, &mut sig_s).await?;
//! pka.scrub().await?; // zero the PKA RAM before the next op
//! ```
//!
//! # Security Notes
//!
//! - Sign with [`Pka::ecdsa_sign`], which draws the nonce from the RNG. The
//!   `_with_nonce` forms take it from the caller, for RFC 6979 and known-answer tests only.
//! - Validate all public keys before use (call `point_check`).
//! - Call [`Pka::scrub`] between operations that touch sensitive material.
//! - Clear sensitive data from caller-owned buffers after use.
//!
//! # RNG dependency
//!
//! On `pka_v1a` and `pka_v1b`, the PKA initializes its RAM with random data
//! whenever it is enabled, and the initialization does not complete unless the
//! RNG is running: create an [`Rng`](crate::rng::Rng) before the [`Pka`], and
//! keep it alive for as long as the PKA is in use. On STM32WBA6 the driver
//! enables the RNG itself. `pka_v1c` has no such dependency.
//!
//! # `embassy-crypto`
//!
//! With the `embassy-crypto-p256-arith`, `embassy-crypto-p256-ecdh` and
//! `embassy-crypto-p256-ecdsa` features, and their `p384` counterparts, the PKA
//! serves the curve arithmetic, ECDH and ECDSA of the `embassy-crypto` crate:
//! its `p256` and `p384` modules, and everything built on them. The drivers
//! take the peripheral over, so the `Pka` must not be constructed by the
//! application. They need a running RNG too: with the `embassy-crypto-rng`
//! feature they start it themselves, otherwise keep an
//! [`Rng`](crate::rng::Rng) alive. ECDSA signing draws its nonces from the
//! `embassy-crypto` random number driver, whichever one is registered.

use core::future::poll_fn;
use core::marker::PhantomData;
use core::task::Poll;

use embassy_hal_internal::{Peri, PeripheralType};
use embassy_sync::waitqueue::AtomicWaker;

use crate::interrupt::typelevel::Interrupt;
use crate::mode::{Async, Blocking, Mode};
use crate::rcc::{PowerMode, WakeGuard};
use crate::{interrupt, pac, peripherals, rcc};

#[cfg(any(
    feature = "embassy-crypto-p256-arith",
    feature = "embassy-crypto-p256-ecdh",
    feature = "embassy-crypto-p256-ecdsa",
    feature = "embassy-crypto-p384-arith",
    feature = "embassy-crypto-p384-ecdh",
    feature = "embassy-crypto-p384-ecdsa",
))]
mod driver;

static PKA_WAKER: AtomicWaker = AtomicWaker::new();
const MAX_ECC_BYTES: usize = 80; // 640-bit ECC operand support
const MAX_ECC_WIDE_BYTES: usize = MAX_ECC_BYTES * 2;

// ============================================================================
// PKA Modes
// ============================================================================

/// PKA operation modes
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PkaMode {
    /// Modular exponentiation (RSA)
    ModularExp = 0x00,
    /// Montgomery parameter computation
    MontgomeryParam = 0x01,
    /// Modular exponentiation fast mode
    ModularExpFast = 0x02,
    /// Modular exponentiation with protection
    #[cfg(not(pka_v1c))]
    ModularExpProtect = 0x03,
    /// RSA CRT exponentiation
    RsaCrtExp = 0x07,
    /// Modular inversion
    ModularInv = 0x08,
    /// Arithmetic addition
    ArithmeticAdd = 0x09,
    /// Arithmetic subtraction
    ArithmeticSub = 0x0A,
    /// Arithmetic multiplication
    ArithmeticMul = 0x0B,
    /// Comparison
    Comparison = 0x0C,
    /// Modular reduction
    ModularRed = 0x0D,
    /// Modular addition
    ModularAdd = 0x0E,
    /// Modular subtraction
    ModularSub = 0x0F,
    /// Montgomery multiplication
    MontgomeryMul = 0x10,
    /// ECC scalar multiplication
    EccMul = 0x20,
    /// ECC complete addition
    #[cfg(not(pka_v1c))]
    EccCompleteAdd = 0x23,
    /// ECDSA signature generation
    EcdsaSign = 0x24,
    /// ECDSA signature verification
    EcdsaVerify = 0x26,
    /// Double base ladder
    #[cfg(not(pka_v1c))]
    DoubleBaseLadder = 0x27,
    /// Point check (validate point on curve)
    PointCheck = 0x28,
    /// ECC projective to affine
    #[cfg(not(pka_v1c))]
    EccProjectiveToAffine = 0x2F,
}

// ============================================================================
// RAM Offsets for each operation (byte offsets from PKA RAM base)
// Derived from CMSIS headers: offset = raw_address - 0x0400
// ============================================================================

// The older `pka_v1c` layout (STM32WB55 CMSIS header).
#[cfg(pka_v1c)]
mod offsets {
    // Montgomery parameter computation
    pub mod montgomery_param {
        pub const IN_MOD_NB_BITS: usize = 0x04;
        pub const IN_MODULUS: usize = 0x95C;
        pub const OUT_PARAMETER: usize = 0x194;
    }

    // Modular exponentiation (RSA)
    pub mod modular_exp {
        pub const IN_EXP_NB_BITS: usize = 0x00;
        pub const IN_OP_NB_BITS: usize = 0x04;
        pub const IN_MONTGOMERY_PARAM: usize = 0x194;
        pub const IN_EXPONENT_BASE: usize = 0x644;
        pub const IN_EXPONENT: usize = 0x7D0;
        pub const IN_MODULUS: usize = 0x95C;
        pub const OUT_RESULT: usize = 0x324;
    }

    // RSA CRT exponentiation
    pub mod rsa_crt {
        pub const IN_MOD_NB_BITS: usize = 0x04;
        pub const IN_DP_CRT: usize = 0x25C;
        pub const IN_DQ_CRT: usize = 0x7D0;
        pub const IN_QINV_CRT: usize = 0x3EC;
        pub const IN_PRIME_P: usize = 0x57C;
        pub const IN_PRIME_Q: usize = 0x95C;
        pub const IN_EXPONENT_BASE: usize = 0xAEC;
        pub const OUT_RESULT: usize = 0x324;
    }

    // ECC scalar multiplication: no curve coefficient b, no order, no error word.
    pub mod ecc_mul {
        pub const IN_EXP_NB_BITS: usize = 0x00;
        pub const IN_OP_NB_BITS: usize = 0x04;
        pub const IN_A_COEFF_SIGN: usize = 0x08;
        pub const IN_A_COEFF: usize = 0x0C;
        pub const IN_MOD_GF: usize = 0x60;
        pub const IN_K: usize = 0x108;
        pub const IN_INITIAL_POINT_X: usize = 0x15C;
        pub const IN_INITIAL_POINT_Y: usize = 0x1B0;
        pub const OUT_RESULT_X: usize = 0x15C;
        pub const OUT_RESULT_Y: usize = 0x1B0;
    }

    // ECDSA signature generation: no curve coefficient b.
    pub mod ecdsa_sign {
        pub const IN_ORDER_NB_BITS: usize = 0x00;
        pub const IN_MOD_NB_BITS: usize = 0x04;
        pub const IN_A_COEFF_SIGN: usize = 0x08;
        pub const IN_A_COEFF: usize = 0x0C;
        pub const IN_MOD_GF: usize = 0x60;
        pub const IN_K: usize = 0x108;
        pub const IN_INITIAL_POINT_X: usize = 0x15C;
        pub const IN_INITIAL_POINT_Y: usize = 0x1B0;
        pub const IN_HASH_E: usize = 0x9E8;
        pub const IN_PRIVATE_KEY_D: usize = 0xA3C;
        pub const IN_ORDER_N: usize = 0xA94;
        pub const OUT_ERROR: usize = 0xAE8;
        pub const OUT_SIGNATURE_R: usize = 0x300;
        pub const OUT_SIGNATURE_S: usize = 0x354;
    }

    // ECDSA signature verification
    pub mod ecdsa_verif {
        pub const IN_ORDER_NB_BITS: usize = 0x04;
        pub const IN_MOD_NB_BITS: usize = 0xB4;
        pub const IN_A_COEFF_SIGN: usize = 0x5C;
        pub const IN_A_COEFF: usize = 0x60;
        pub const IN_MOD_GF: usize = 0xB8;
        pub const IN_INITIAL_POINT_X: usize = 0x1E8;
        pub const IN_INITIAL_POINT_Y: usize = 0x23C;
        pub const IN_PUBLIC_KEY_POINT_X: usize = 0xB40;
        pub const IN_PUBLIC_KEY_POINT_Y: usize = 0xB94;
        pub const IN_SIGNATURE_R: usize = 0xC98;
        pub const IN_SIGNATURE_S: usize = 0x644;
        pub const IN_HASH_E: usize = 0xBE8;
        pub const IN_ORDER_N: usize = 0x95C;
        pub const OUT_RESULT: usize = 0x1B0;
    }

    // Point check: no Montgomery parameter.
    pub mod point_check {
        pub const IN_MOD_NB_BITS: usize = 0x04;
        pub const IN_A_COEFF_SIGN: usize = 0x08;
        pub const IN_A_COEFF: usize = 0x0C;
        pub const IN_B_COEFF: usize = 0x3FC;
        pub const IN_MOD_GF: usize = 0x60;
        pub const IN_INITIAL_POINT_X: usize = 0x15C;
        pub const IN_INITIAL_POINT_Y: usize = 0x1B0;
        pub const OUT_ERROR: usize = 0x00;
    }

    // Modular inversion
    pub mod modular_inv {
        pub const IN_NB_BITS: usize = 0x04;
        pub const IN_OP1: usize = 0x4B4;
        pub const IN_OP2_MOD: usize = 0x644;
        pub const OUT_RESULT: usize = 0x7D0;
    }

    // Generic arithmetic operations (add, sub, mul, comparison, modular add/sub, montgomery mul)
    pub mod arithmetic {
        pub const IN_NB_BITS: usize = 0x04;
        pub const IN_OP1: usize = 0x4B4;
        pub const IN_OP2: usize = 0x644;
        pub const IN_OP3_MOD: usize = 0x95C;
        pub const OUT_RESULT: usize = 0x7D0;
    }

    // Modular reduction
    pub mod modular_red {
        pub const IN_OP_LENGTH: usize = 0x00;
        pub const IN_MOD_LENGTH: usize = 0x04;
        pub const IN_OPERAND: usize = 0x4B4;
        pub const IN_MODULUS: usize = 0x644;
        pub const OUT_RESULT: usize = 0x7D0;
    }
}

#[cfg(not(pka_v1c))]
mod offsets {
    // Montgomery parameter computation
    pub mod montgomery_param {
        pub const IN_MOD_NB_BITS: usize = 0x08;
        pub const IN_MODULUS: usize = 0xC88;
        pub const OUT_PARAMETER: usize = 0x220;
    }

    // Modular exponentiation (RSA)
    pub mod modular_exp {
        pub const IN_EXP_NB_BITS: usize = 0x00;
        pub const IN_OP_NB_BITS: usize = 0x08;
        pub const IN_MONTGOMERY_PARAM: usize = 0x220;
        pub const IN_EXPONENT_BASE: usize = 0x868;
        pub const IN_EXPONENT: usize = 0xA78;
        pub const IN_MODULUS: usize = 0xC88;
        pub const OUT_RESULT: usize = 0x438;
        #[allow(dead_code)]
        pub const OUT_ERROR: usize = 0xE98;
    }

    // Modular exponentiation protected mode
    pub mod modular_exp_protect {
        pub const IN_EXP_NB_BITS: usize = 0x00;
        pub const IN_OP_NB_BITS: usize = 0x08;
        pub const IN_EXPONENT_BASE: usize = 0x12C8; // 0x16C8 - 0x0400
        pub const IN_EXPONENT: usize = 0x10B8; // 0x14B8 - 0x0400
        pub const IN_MODULUS: usize = 0x438; // 0x0838 - 0x0400
        pub const IN_PHI: usize = 0x868; // 0x0C68 - 0x0400
        pub const OUT_RESULT: usize = 0x438;
    }

    // RSA CRT exponentiation
    pub mod rsa_crt {
        pub const IN_MOD_NB_BITS: usize = 0x08;
        pub const IN_DP_CRT: usize = 0x330;
        pub const IN_DQ_CRT: usize = 0xA78;
        pub const IN_QINV_CRT: usize = 0x548;
        pub const IN_PRIME_P: usize = 0x760;
        pub const IN_PRIME_Q: usize = 0xC88;
        pub const IN_EXPONENT_BASE: usize = 0xEA0;
        pub const OUT_RESULT: usize = 0x438;
    }

    // ECC scalar multiplication
    pub mod ecc_mul {
        pub const IN_EXP_NB_BITS: usize = 0x00;
        pub const IN_OP_NB_BITS: usize = 0x08;
        pub const IN_A_COEFF_SIGN: usize = 0x10;
        pub const IN_A_COEFF: usize = 0x18;
        pub const IN_B_COEFF: usize = 0x120;
        pub const IN_MOD_GF: usize = 0xC88;
        pub const IN_K: usize = 0xEA0;
        pub const IN_INITIAL_POINT_X: usize = 0x178;
        pub const IN_INITIAL_POINT_Y: usize = 0x70;
        pub const IN_N_PRIME_ORDER: usize = 0xB88;
        pub const OUT_RESULT_X: usize = 0x178;
        pub const OUT_RESULT_Y: usize = 0x1D0;
        pub const OUT_ERROR: usize = 0x280;
    }

    // ECDSA signature generation
    pub mod ecdsa_sign {
        pub const IN_ORDER_NB_BITS: usize = 0x00;
        pub const IN_MOD_NB_BITS: usize = 0x08;
        pub const IN_A_COEFF_SIGN: usize = 0x10;
        pub const IN_A_COEFF: usize = 0x18;
        pub const IN_B_COEFF: usize = 0x120;
        pub const IN_MOD_GF: usize = 0xC88;
        pub const IN_K: usize = 0xEA0;
        pub const IN_INITIAL_POINT_X: usize = 0x178;
        pub const IN_INITIAL_POINT_Y: usize = 0x70;
        pub const IN_HASH_E: usize = 0xBE8;
        pub const IN_PRIVATE_KEY_D: usize = 0xB28;
        pub const IN_ORDER_N: usize = 0xB88;
        pub const OUT_ERROR: usize = 0xBE0;
        pub const OUT_SIGNATURE_R: usize = 0x330;
        pub const OUT_SIGNATURE_S: usize = 0x388;
        #[allow(dead_code)]
        pub const OUT_FINAL_POINT_X: usize = 0x1000;
        #[allow(dead_code)]
        pub const OUT_FINAL_POINT_Y: usize = 0x1058;
    }

    // ECDSA signature verification
    pub mod ecdsa_verif {
        pub const IN_ORDER_NB_BITS: usize = 0x08;
        pub const IN_MOD_NB_BITS: usize = 0xC8;
        pub const IN_A_COEFF_SIGN: usize = 0x68;
        pub const IN_A_COEFF: usize = 0x70;
        pub const IN_MOD_GF: usize = 0xD0;
        pub const IN_INITIAL_POINT_X: usize = 0x278;
        pub const IN_INITIAL_POINT_Y: usize = 0x2D0;
        pub const IN_PUBLIC_KEY_POINT_X: usize = 0xEF8;
        pub const IN_PUBLIC_KEY_POINT_Y: usize = 0xF50;
        pub const IN_SIGNATURE_R: usize = 0xCE0;
        pub const IN_SIGNATURE_S: usize = 0x868;
        pub const IN_HASH_E: usize = 0xFA8;
        pub const IN_ORDER_N: usize = 0xC88;
        pub const OUT_RESULT: usize = 0x1D0;
    }

    // Point check
    pub mod point_check {
        pub const IN_MOD_NB_BITS: usize = 0x08;
        pub const IN_A_COEFF_SIGN: usize = 0x10;
        pub const IN_A_COEFF: usize = 0x18;
        pub const IN_B_COEFF: usize = 0x120;
        pub const IN_MOD_GF: usize = 0x70;
        pub const IN_INITIAL_POINT_X: usize = 0x178;
        pub const IN_INITIAL_POINT_Y: usize = 0x1D0;
        pub const IN_MONTGOMERY_PARAM: usize = 0xC8;
        pub const OUT_ERROR: usize = 0x280;
    }

    // Modular inversion
    pub mod modular_inv {
        pub const IN_NB_BITS: usize = 0x08;
        pub const IN_OP1: usize = 0x650;
        pub const IN_OP2_MOD: usize = 0x868;
        pub const OUT_RESULT: usize = 0xA78;
    }

    // Generic arithmetic operations (add, sub, mul, comparison, modular add/sub, montgomery mul)
    pub mod arithmetic {
        pub const IN_NB_BITS: usize = 0x08;
        pub const IN_OP1: usize = 0x650;
        pub const IN_OP2: usize = 0x868;
        pub const IN_OP3_MOD: usize = 0xC88;
        pub const OUT_RESULT: usize = 0xA78;
    }

    // Modular reduction
    pub mod modular_red {
        pub const IN_OP_LENGTH: usize = 0x00;
        pub const IN_MOD_LENGTH: usize = 0x08;
        pub const IN_OPERAND: usize = 0x650;
        pub const IN_MODULUS: usize = 0x868;
        pub const OUT_RESULT: usize = 0xA78;
    }

    // ECC complete addition (projective coordinates)
    pub mod ecc_complete_add {
        pub const IN_MOD_NB_BITS: usize = 0x08;
        pub const IN_A_COEFF_SIGN: usize = 0x10;
        pub const IN_A_COEFF: usize = 0x18;
        pub const IN_MOD_P: usize = 0x70;
        pub const IN_POINT1_X: usize = 0x228;
        pub const IN_POINT1_Y: usize = 0x280;
        pub const IN_POINT1_Z: usize = 0x2D8;
        pub const IN_POINT2_X: usize = 0x330;
        pub const IN_POINT2_Y: usize = 0x388;
        pub const IN_POINT2_Z: usize = 0x3E0;
        pub const OUT_RESULT_X: usize = 0x960;
        pub const OUT_RESULT_Y: usize = 0x9B8;
        pub const OUT_RESULT_Z: usize = 0xA10;
    }

    // ECC double base ladder (k*P + m*Q)
    pub mod double_base_ladder {
        pub const IN_PRIME_ORDER_NB_BITS: usize = 0x00;
        pub const IN_MOD_NB_BITS: usize = 0x08;
        pub const IN_A_COEFF_SIGN: usize = 0x10;
        pub const IN_A_COEFF: usize = 0x18;
        pub const IN_MOD_P: usize = 0x70;
        pub const IN_K: usize = 0x120;
        pub const IN_M: usize = 0x178;
        pub const IN_POINT1_X: usize = 0x228;
        pub const IN_POINT1_Y: usize = 0x280;
        pub const IN_POINT1_Z: usize = 0x2D8;
        pub const IN_POINT2_X: usize = 0x330;
        pub const IN_POINT2_Y: usize = 0x388;
        pub const IN_POINT2_Z: usize = 0x3E0;
        pub const OUT_RESULT_X: usize = 0x178;
        pub const OUT_RESULT_Y: usize = 0x1D0;
        pub const OUT_ERROR: usize = 0x120;
    }

    // ECC projective to affine conversion
    pub mod projective_to_affine {
        pub const IN_MOD_NB_BITS: usize = 0x08;
        pub const IN_MOD_P: usize = 0x70;
        pub const IN_POINT_X: usize = 0x960;
        pub const IN_POINT_Y: usize = 0x9B8;
        pub const IN_POINT_Z: usize = 0xA10;
        pub const IN_MONTGOMERY_PARAM: usize = 0xC8;
        pub const OUT_RESULT_X: usize = 0x178;
        pub const OUT_RESULT_Y: usize = 0x1D0;
        pub const OUT_ERROR: usize = 0x280;
    }
}

// ============================================================================
// Interrupt Handler
// ============================================================================

/// PKA interrupt handler.
pub struct InterruptHandler<T: Instance> {
    _marker: PhantomData<T>,
}

impl<T: Instance> interrupt::typelevel::Handler<T::Interrupt> for InterruptHandler<T> {
    unsafe fn on_interrupt() {
        let sr = T::regs().sr().read();
        #[cfg(pka_v1c)]
        let operrf = false;
        #[cfg(not(pka_v1c))]
        let operrf = sr.operrf();

        // Disable the IE bits so the IRQ doesn't refire while the future is waking.
        // The poll_fn loop in `start_and_wait_async` reads SR and clears the flags itself.
        if sr.procendf() || sr.ramerrf() || sr.addrerrf() || operrf {
            T::regs().cr().modify(|w| {
                w.set_procendie(false);
                w.set_ramerrie(false);
                w.set_addrerrie(false);
                #[cfg(not(pka_v1c))]
                w.set_operrie(false);
            });
            PKA_WAKER.wake();
        }
    }
}

// ============================================================================
// Error Types
// ============================================================================

/// PKA error
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Error {
    /// PKA RAM access error
    RamError,
    /// Invalid RAM address
    AddressError,
    /// Operation error (invalid inputs or computation failed)
    OperationError,
    /// Invalid parameter size
    InvalidSize,
    /// Initialization timeout
    Timeout,
    /// Point is not on the curve
    PointNotOnCurve,
}

/// Largest curve order the driver signs with, in bytes (P-521).
const MAX_ORDER_SIZE: usize = 66;

/// Nonces tried before signing gives up. Each attempt fails with probability about
/// `2^-order_bits`, so more than one is never expected.
const SIGN_ATTEMPTS: usize = 8;

/// Fills `out` (the size of the order) with a uniformly random scalar in `1..n` from `rng`.
///
/// Rejection sampling: the bits above the order are masked off, so at most half the draws are
/// rejected, and a draw that is zero or not below the order is thrown away.
fn random_nonce<M: Mode>(curve: &EcdsaCurveParams, rng: &mut crate::rng::Rng<'_, M>, out: &mut [u8]) {
    let n = curve.order;
    let unused_bits = n.len() * 8 - opt_bit_size(n.len(), n[0]) as usize;
    loop {
        rng.blocking_fill_bytes(out);
        let full = unused_bits / 8;
        out[..full].fill(0);
        if unused_bits % 8 != 0 {
            out[full] &= 0xff >> (unused_bits % 8);
        }
        if out.iter().any(|&b| b != 0) && &*out < n {
            return;
        }
    }
}

/// Number of significant bits of a big-endian integer of `byte_count` bytes whose first byte is
/// `msb`.
fn opt_bit_size(byte_count: usize, msb: u8) -> u32 {
    let position = if msb == 0 { 0 } else { 8 - msb.leading_zeros() };
    ((byte_count as u32 - 1) * 8) + position
}

fn zeroize(buf: &mut [u8]) {
    for b in buf {
        // Volatile so that the write is not optimized away.
        unsafe { core::ptr::write_volatile(b, 0) };
    }
}

// ============================================================================
// Data Structures
// ============================================================================

/// ECDSA/ECC curve parameters
#[derive(Clone)]
pub struct EcdsaCurveParams {
    /// Prime field modulus p
    pub p_modulus: &'static [u8],
    /// Curve coefficient |a| (absolute value)
    pub a_coefficient: &'static [u8],
    /// Sign of curve coefficient a (0 = positive, 1 = negative)
    pub a_coefficient_sign: u32,
    /// Curve coefficient b
    pub b_coefficient: &'static [u8],
    /// Base point x-coordinate
    pub generator_x: &'static [u8],
    /// Base point y-coordinate
    pub generator_y: &'static [u8],
    /// Curve order n
    pub order: &'static [u8],
}

impl EcdsaCurveParams {
    /// NIST P-256 (secp256r1) curve parameters
    pub const fn nist_p256() -> Self {
        Self {
            p_modulus: &P256_P,
            // For P-256, a = -3 (mod p), so we use |a| = 3 with sign = 1 (negative)
            a_coefficient: &P256_A,
            a_coefficient_sign: 1, // negative
            b_coefficient: &P256_B,
            generator_x: &P256_GX,
            generator_y: &P256_GY,
            order: &P256_N,
        }
    }

    /// NIST P-384 (secp384r1) curve parameters
    pub const fn nist_p384() -> Self {
        Self {
            p_modulus: &P384_P,
            // For P-384, a = -3 (mod p), so we use |a| = 3 with sign = 1 (negative)
            a_coefficient: &P384_A,
            a_coefficient_sign: 1, // negative
            b_coefficient: &P384_B,
            generator_x: &P384_GX,
            generator_y: &P384_GY,
            order: &P384_N,
        }
    }
}

// NIST P-256 curve parameters (big-endian)
const P256_P: [u8; 32] = [
    0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
];
// |a| = 3 (absolute value of -3)
const P256_A: [u8; 32] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03,
];
const P256_B: [u8; 32] = [
    0x5A, 0xC6, 0x35, 0xD8, 0xAA, 0x3A, 0x93, 0xE7, 0xB3, 0xEB, 0xBD, 0x55, 0x76, 0x98, 0x86, 0xBC, 0x65, 0x1D, 0x06,
    0xB0, 0xCC, 0x53, 0xB0, 0xF6, 0x3B, 0xCE, 0x3C, 0x3E, 0x27, 0xD2, 0x60, 0x4B,
];
const P256_GX: [u8; 32] = [
    0x6B, 0x17, 0xD1, 0xF2, 0xE1, 0x2C, 0x42, 0x47, 0xF8, 0xBC, 0xE6, 0xE5, 0x63, 0xA4, 0x40, 0xF2, 0x77, 0x03, 0x7D,
    0x81, 0x2D, 0xEB, 0x33, 0xA0, 0xF4, 0xA1, 0x39, 0x45, 0xD8, 0x98, 0xC2, 0x96,
];
const P256_GY: [u8; 32] = [
    0x4F, 0xE3, 0x42, 0xE2, 0xFE, 0x1A, 0x7F, 0x9B, 0x8E, 0xE7, 0xEB, 0x4A, 0x7C, 0x0F, 0x9E, 0x16, 0x2B, 0xCE, 0x33,
    0x57, 0x6B, 0x31, 0x5E, 0xCE, 0xCB, 0xB6, 0x40, 0x68, 0x37, 0xBF, 0x51, 0xF5,
];
const P256_N: [u8; 32] = [
    0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xBC, 0xE6, 0xFA,
    0xAD, 0xA7, 0x17, 0x9E, 0x84, 0xF3, 0xB9, 0xCA, 0xC2, 0xFC, 0x63, 0x25, 0x51,
];

// NIST P-384 curve parameters (big-endian)
const P384_P: [u8; 48] = [
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF,
];
// |a| = 3 (absolute value of -3)
const P384_A: [u8; 48] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03,
];
const P384_B: [u8; 48] = [
    0xB3, 0x31, 0x2F, 0xA7, 0xE2, 0x3E, 0xE7, 0xE4, 0x98, 0x8E, 0x05, 0x6B, 0xE3, 0xF8, 0x2D, 0x19, 0x18, 0x1D, 0x9C,
    0x6E, 0xFE, 0x81, 0x41, 0x12, 0x03, 0x14, 0x08, 0x8F, 0x50, 0x13, 0x87, 0x5A, 0xC6, 0x56, 0x39, 0x8D, 0x8A, 0x2E,
    0xD1, 0x9D, 0x2A, 0x85, 0xC8, 0xED, 0xD3, 0xEC, 0x2A, 0xEF,
];
const P384_GX: [u8; 48] = [
    0xAA, 0x87, 0xCA, 0x22, 0xBE, 0x8B, 0x05, 0x37, 0x8E, 0xB1, 0xC7, 0x1E, 0xF3, 0x20, 0xAD, 0x74, 0x6E, 0x1D, 0x3B,
    0x62, 0x8B, 0xA7, 0x9B, 0x98, 0x59, 0xF7, 0x41, 0xE0, 0x82, 0x54, 0x2A, 0x38, 0x55, 0x02, 0xF2, 0x5D, 0xBF, 0x55,
    0x29, 0x6C, 0x3A, 0x54, 0x5E, 0x38, 0x72, 0x76, 0x0A, 0xB7,
];
const P384_GY: [u8; 48] = [
    0x36, 0x17, 0xDE, 0x4A, 0x96, 0x26, 0x2C, 0x6F, 0x5D, 0x9E, 0x98, 0xBF, 0x92, 0x92, 0xDC, 0x29, 0xF8, 0xF4, 0x1D,
    0xBD, 0x28, 0x9A, 0x14, 0x7C, 0xE9, 0xDA, 0x31, 0x13, 0xB5, 0xF0, 0xB8, 0xC0, 0x0A, 0x60, 0xB1, 0xCE, 0x1D, 0x7E,
    0x81, 0x9D, 0x7A, 0x43, 0x1D, 0x7C, 0x90, 0xEA, 0x0E, 0x5F,
];
const P384_N: [u8; 48] = [
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xC7, 0x63, 0x4D, 0x81, 0xF4, 0x37, 0x2D, 0xDF, 0x58, 0x1A, 0x0D, 0xB2, 0x48, 0xB0,
    0xA7, 0x7A, 0xEC, 0xEC, 0x19, 0x6A, 0xCC, 0xC5, 0x29, 0x73,
];

/// ECDSA public key
pub struct EcdsaPublicKey<'a> {
    /// Public key x-coordinate
    pub x: &'a [u8],
    /// Public key y-coordinate
    pub y: &'a [u8],
}

/// ECDSA signature
pub struct EcdsaSignature<'a> {
    /// Signature r component
    pub r: &'a [u8],
    /// Signature s component
    pub s: &'a [u8],
}

/// ECC point (for scalar multiplication results)
pub struct EccPoint {
    /// X coordinate
    pub x: [u8; MAX_ECC_BYTES],
    /// Y coordinate
    pub y: [u8; MAX_ECC_BYTES],
    /// Actual size of coordinates in bytes
    pub size: usize,
}

impl EccPoint {
    /// Create a new point with given size
    pub fn new(size: usize) -> Self {
        assert!(size <= MAX_ECC_BYTES, "ECC size exceeds 640-bit hardware limit");
        Self {
            x: [0u8; MAX_ECC_BYTES],
            y: [0u8; MAX_ECC_BYTES],
            size,
        }
    }
}

/// RSA operation parameters
pub struct RsaParams<'a> {
    /// Modulus n
    pub modulus: &'a [u8],
    /// Exponent (public or private)
    pub exponent: &'a [u8],
}

/// RSA CRT parameters for fast decryption
pub struct RsaCrtParams<'a> {
    /// Prime p
    pub prime_p: &'a [u8],
    /// Prime q
    pub prime_q: &'a [u8],
    /// d mod (p-1)
    pub dp: &'a [u8],
    /// d mod (q-1)
    pub dq: &'a [u8],
    /// q^(-1) mod p
    pub qinv: &'a [u8],
}

/// ECC point in projective coordinates (X, Y, Z)
///
/// In projective coordinates, the affine point (x, y) is represented as (X, Y, Z)
/// where x = X/Z and y = Y/Z (for standard projective) or x = X/Z^2 and y = Y/Z^3
/// (for Jacobian projective).
pub struct EccProjectivePoint {
    /// X coordinate
    pub x: [u8; MAX_ECC_BYTES],
    /// Y coordinate
    pub y: [u8; MAX_ECC_BYTES],
    /// Z coordinate
    pub z: [u8; MAX_ECC_BYTES],
    /// Actual size of coordinates in bytes
    pub size: usize,
}

impl EccProjectivePoint {
    /// Create a new projective point with given size
    pub fn new(size: usize) -> Self {
        assert!(size <= MAX_ECC_BYTES, "ECC size exceeds 640-bit hardware limit");
        Self {
            x: [0u8; MAX_ECC_BYTES],
            y: [0u8; MAX_ECC_BYTES],
            z: [0u8; MAX_ECC_BYTES],
            size,
        }
    }

    /// Create from affine point (Z = 1)
    pub fn from_affine(x: &[u8], y: &[u8]) -> Self {
        assert!(x.len() == y.len(), "Affine point coordinates must have equal lengths");
        let size = x.len();
        assert!(size <= MAX_ECC_BYTES, "ECC size exceeds 640-bit hardware limit");
        let mut point = Self::new(size);
        point.x[..size].copy_from_slice(x);
        point.y[..size].copy_from_slice(y);
        // Z = 1 in big-endian
        point.z[size - 1] = 1;
        point
    }
}

/// Result of a comparison operation
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ComparisonResult {
    /// A < B
    Less,
    /// A == B
    Equal,
    /// A > B
    Greater,
}

/// Parameters for modular exponentiation with protection (side-channel resistant)
pub struct ModExpProtectParams<'a> {
    /// Base value
    pub base: &'a [u8],
    /// Exponent
    pub exponent: &'a [u8],
    /// Modulus n
    pub modulus: &'a [u8],
    /// Phi(n) = (p-1)(q-1) for RSA
    pub phi: &'a [u8],
}

// ============================================================================
// PKA Driver
// ============================================================================

/// PKA driver
pub struct Pka<'d, T: Instance, M: Mode> {
    _peripheral: Peri<'d, T>,
    _marker: PhantomData<M>,
}

impl<'d, T: Instance> Pka<'d, T, Blocking> {
    /// Create a new PKA driver in blocking mode.
    pub fn new_blocking(
        peripheral: Peri<'d, T>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
    ) -> Self {
        Self::new_inner(peripheral)
    }
}

impl<'d, T: Instance> Pka<'d, T, Async> {
    /// Create a new PKA driver in async mode.
    pub fn new(
        peripheral: Peri<'d, T>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
    ) -> Self {
        Self::new_inner(peripheral)
    }
}

impl<'d, T: Instance, M: Mode> Pka<'d, T, M> {
    #[cfg(not(pka_v1c))]
    const RAM_ERASE_TIMEOUT: u32 = 100_000;

    /// The value the engine leaves in a result or error word to report success.
    #[cfg(not(pka_v1c))]
    const SUCCESS: u32 = 0xD60D;
    #[cfg(pka_v1c)]
    const SUCCESS: u32 = 0;

    fn new_inner(peripheral: Peri<'d, T>) -> Self {
        // The engine is only enabled during operations, so an idle driver
        // doesn't keep the chip out of Stop.
        critical_section::with(|cs| rcc::enable_and_reset_with_cs_no_refcount::<T>(cs));

        T::Interrupt::unpend();
        unsafe { T::Interrupt::enable() };

        Self {
            _peripheral: peripheral,
            _marker: PhantomData,
        }
    }

    /// Enable and initialize the engine for one operation. Dropping the guard
    /// disables it again, which holds it in reset and aborts an operation
    /// still running: the reference manual requires peripherals that don't
    /// work in Stop 2 to be disabled there. The guard also keeps the chip out
    /// of Stop until then. Operations made of others call their `_inner`
    /// versions, which run inside the operation already started.
    fn operation(&mut self) -> Result<Operation<T>, Error> {
        let op = Operation {
            _wake_guard: WakeGuard::new(PowerMode::Sleep),
            _marker: PhantomData,
        };
        self.ensure_init_blocking()?;
        Ok(op)
    }

    // ========================================================================
    // ECDSA Operations
    // ========================================================================

    fn prepare_ecdsa_verify(
        &mut self,
        curve: &EcdsaCurveParams,
        public_key: &EcdsaPublicKey,
        signature: &EcdsaSignature,
        message_hash: &[u8],
    ) -> Result<(), Error> {
        let modulus_size = curve.p_modulus.len();
        let order_size = curve.order.len();

        // Validate sizes
        if curve.a_coefficient.len() != modulus_size
            || curve.generator_x.len() != modulus_size
            || curve.generator_y.len() != modulus_size
            || public_key.x.len() != modulus_size
            || public_key.y.len() != modulus_size
            || signature.r.len() != order_size
            || signature.s.len() != order_size
            || message_hash.len() > order_size
        {
            return Err(Error::InvalidSize);
        }

        // Write bit counts
        let order_nb_bits = Self::get_opt_bit_size(order_size, curve.order[0]);
        let mod_nb_bits = Self::get_opt_bit_size(modulus_size, curve.p_modulus[0]);

        self.write_ram_word(offsets::ecdsa_verif::IN_ORDER_NB_BITS, order_nb_bits);
        self.write_ram_word(offsets::ecdsa_verif::IN_MOD_NB_BITS, mod_nb_bits);
        self.write_ram_word(offsets::ecdsa_verif::IN_A_COEFF_SIGN, curve.a_coefficient_sign);

        // Write curve parameters (matching ST-HAL order)
        self.write_operand(offsets::ecdsa_verif::IN_A_COEFF, curve.a_coefficient);
        self.write_operand(offsets::ecdsa_verif::IN_MOD_GF, curve.p_modulus);
        self.write_operand(offsets::ecdsa_verif::IN_INITIAL_POINT_X, curve.generator_x);
        self.write_operand(offsets::ecdsa_verif::IN_INITIAL_POINT_Y, curve.generator_y);

        // Write public key
        self.write_operand(offsets::ecdsa_verif::IN_PUBLIC_KEY_POINT_X, public_key.x);
        self.write_operand(offsets::ecdsa_verif::IN_PUBLIC_KEY_POINT_Y, public_key.y);

        // Write signature
        self.write_operand(offsets::ecdsa_verif::IN_SIGNATURE_R, signature.r);
        self.write_operand(offsets::ecdsa_verif::IN_SIGNATURE_S, signature.s);

        // Write hash and order (ST-HAL writes these last)
        self.write_operand(offsets::ecdsa_verif::IN_HASH_E, message_hash);
        self.write_operand(offsets::ecdsa_verif::IN_ORDER_N, curve.order);

        // Set mode (matching ST-HAL: mode is set AFTER writing parameters)
        self.set_mode(PkaMode::EcdsaVerify);
        Ok(())
    }

    fn read_ecdsa_verify(&mut self) -> Result<bool, Error> {
        let result = self.read_ram_word(offsets::ecdsa_verif::OUT_RESULT);
        Ok(result == Self::SUCCESS)
    }

    fn prepare_ecdsa_sign(
        &mut self,
        curve: &EcdsaCurveParams,
        private_key: &[u8],
        k: &[u8],
        message_hash: &[u8],
        signature_r: &[u8],
        signature_s: &[u8],
    ) -> Result<(), Error> {
        let modulus_size = curve.p_modulus.len();
        let order_size = curve.order.len();

        // Validate sizes
        if private_key.len() != order_size
            || k.len() != order_size
            || message_hash.len() > order_size
            || signature_r.len() < order_size
            || signature_s.len() < order_size
        {
            return Err(Error::InvalidSize);
        }

        self.set_mode(PkaMode::EcdsaSign);

        // Write bit counts
        let order_nb_bits = Self::get_opt_bit_size(order_size, curve.order[0]);
        let mod_nb_bits = Self::get_opt_bit_size(modulus_size, curve.p_modulus[0]);

        self.write_ram_word(offsets::ecdsa_sign::IN_ORDER_NB_BITS, order_nb_bits);
        self.write_ram_word(offsets::ecdsa_sign::IN_MOD_NB_BITS, mod_nb_bits);
        self.write_ram_word(offsets::ecdsa_sign::IN_A_COEFF_SIGN, curve.a_coefficient_sign);

        // Write curve parameters
        self.write_operand(offsets::ecdsa_sign::IN_A_COEFF, curve.a_coefficient);
        #[cfg(not(pka_v1c))]
        self.write_operand(offsets::ecdsa_sign::IN_B_COEFF, curve.b_coefficient);
        self.write_operand(offsets::ecdsa_sign::IN_MOD_GF, curve.p_modulus);
        self.write_operand(offsets::ecdsa_sign::IN_INITIAL_POINT_X, curve.generator_x);
        self.write_operand(offsets::ecdsa_sign::IN_INITIAL_POINT_Y, curve.generator_y);
        self.write_operand(offsets::ecdsa_sign::IN_ORDER_N, curve.order);

        // Write private key and random k
        self.write_operand(offsets::ecdsa_sign::IN_PRIVATE_KEY_D, private_key);
        self.write_operand(offsets::ecdsa_sign::IN_K, k);
        self.write_operand(offsets::ecdsa_sign::IN_HASH_E, message_hash);

        Ok(())
    }

    fn read_ecdsa_sign(
        &mut self,
        order_size: usize,
        signature_r: &mut [u8],
        signature_s: &mut [u8],
    ) -> Result<(), Error> {
        let result = self.read_ram_word(offsets::ecdsa_sign::OUT_ERROR);
        if result != Self::SUCCESS {
            return Err(Error::OperationError);
        }

        // Read signature
        self.read_operand(offsets::ecdsa_sign::OUT_SIGNATURE_R, &mut signature_r[..order_size]);
        self.read_operand(offsets::ecdsa_sign::OUT_SIGNATURE_S, &mut signature_s[..order_size]);

        Ok(())
    }

    // ========================================================================
    // ECC Scalar Multiplication (for ECDH)
    // ========================================================================

    fn prepare_ecc_mul(
        &mut self,
        curve: &EcdsaCurveParams,
        k: &[u8],
        point_x: &[u8],
        point_y: &[u8],
        result_size: usize,
    ) -> Result<(), Error> {
        let modulus_size = curve.p_modulus.len();
        let order_size = curve.order.len();

        if k.len() != order_size
            || point_x.len() != modulus_size
            || point_y.len() != modulus_size
            || result_size != modulus_size
        {
            return Err(Error::InvalidSize);
        }

        // Write bit counts
        // ST HAL uses scalar size with MSB of prime order (not scalar MSB)
        let exp_nb_bits = Self::get_opt_bit_size(k.len(), curve.order[0]);
        let mod_nb_bits = Self::get_opt_bit_size(modulus_size, curve.p_modulus[0]);

        self.write_ram_word(offsets::ecc_mul::IN_EXP_NB_BITS, exp_nb_bits);
        self.write_ram_word(offsets::ecc_mul::IN_OP_NB_BITS, mod_nb_bits);
        self.write_ram_word(offsets::ecc_mul::IN_A_COEFF_SIGN, curve.a_coefficient_sign);

        // Write curve parameters
        self.write_operand(offsets::ecc_mul::IN_A_COEFF, curve.a_coefficient);
        #[cfg(not(pka_v1c))]
        self.write_operand(offsets::ecc_mul::IN_B_COEFF, curve.b_coefficient);
        self.write_operand(offsets::ecc_mul::IN_MOD_GF, curve.p_modulus);
        #[cfg(not(pka_v1c))]
        self.write_operand(offsets::ecc_mul::IN_N_PRIME_ORDER, curve.order);

        // Write scalar and point
        self.write_operand(offsets::ecc_mul::IN_K, k);
        self.write_operand(offsets::ecc_mul::IN_INITIAL_POINT_X, point_x);
        self.write_operand(offsets::ecc_mul::IN_INITIAL_POINT_Y, point_y);

        // Set mode right before start (matching ST HAL order)
        self.set_mode(PkaMode::EccMul);
        Ok(())
    }

    fn read_ecc_mul(&mut self, modulus_size: usize, result: &mut EccPoint) -> Result<(), Error> {
        // pka_v1c reports nothing: the point at infinity comes out as garbage.
        #[cfg(not(pka_v1c))]
        {
            let status = self.read_ram_word(offsets::ecc_mul::OUT_ERROR);
            if status != Self::SUCCESS {
                return Err(Error::OperationError);
            }
        }

        // Read result
        self.read_operand(offsets::ecc_mul::OUT_RESULT_X, &mut result.x[..modulus_size]);
        self.read_operand(offsets::ecc_mul::OUT_RESULT_Y, &mut result.y[..modulus_size]);

        Ok(())
    }

    fn prepare_point_check(
        &mut self,
        curve: &EcdsaCurveParams,
        point_x: &[u8],
        point_y: &[u8],
        montgomery_param: &[u32],
    ) -> Result<(), Error> {
        let modulus_size = curve.p_modulus.len();

        if point_x.len() != modulus_size || point_y.len() != modulus_size {
            return Err(Error::InvalidSize);
        }
        #[cfg(not(pka_v1c))]
        if montgomery_param.len() < modulus_size.div_ceil(4) {
            return Err(Error::InvalidSize);
        }

        let mod_nb_bits = Self::get_opt_bit_size(modulus_size, curve.p_modulus[0]);

        self.write_ram_word(offsets::point_check::IN_MOD_NB_BITS, mod_nb_bits);
        self.write_ram_word(offsets::point_check::IN_A_COEFF_SIGN, curve.a_coefficient_sign);

        self.write_operand(offsets::point_check::IN_A_COEFF, curve.a_coefficient);
        self.write_operand(offsets::point_check::IN_B_COEFF, curve.b_coefficient);
        self.write_operand(offsets::point_check::IN_MOD_GF, curve.p_modulus);
        self.write_operand(offsets::point_check::IN_INITIAL_POINT_X, point_x);
        self.write_operand(offsets::point_check::IN_INITIAL_POINT_Y, point_y);

        // The check works in Montgomery form and needs R^2 mod p, which this
        // operation does not compute itself, except on pka_v1c.
        #[cfg(not(pka_v1c))]
        self.write_montgomery_param(offsets::point_check::IN_MONTGOMERY_PARAM, montgomery_param);
        #[cfg(pka_v1c)]
        let _ = montgomery_param;

        // Set mode right before start (matching ST HAL order)
        self.set_mode(PkaMode::PointCheck);
        Ok(())
    }

    fn read_point_check(&mut self) -> Result<bool, Error> {
        let result = self.read_ram_word(offsets::point_check::OUT_ERROR);
        Ok(result == Self::SUCCESS)
    }

    // ========================================================================
    // RSA Operations
    // ========================================================================

    fn prepare_modular_exp(
        &mut self,
        base: &[u8],
        exponent: &[u8],
        modulus: &[u8],
        result_len: usize,
    ) -> Result<(), Error> {
        let mod_size = modulus.len();
        let exp_size = exponent.len();

        if base.len() > mod_size || result_len < mod_size {
            return Err(Error::InvalidSize);
        }

        self.set_mode(PkaMode::ModularExp);

        // HAL uses byte-aligned bit sizes for modular exponentiation
        let exp_nb_bits = (exp_size * 8) as u32;
        let mod_nb_bits = (mod_size * 8) as u32;

        self.write_ram_word(offsets::modular_exp::IN_EXP_NB_BITS, exp_nb_bits);
        self.write_ram_word(offsets::modular_exp::IN_OP_NB_BITS, mod_nb_bits);

        self.write_operand(offsets::modular_exp::IN_EXPONENT_BASE, base);
        self.write_operand(offsets::modular_exp::IN_EXPONENT, exponent);
        self.write_operand(offsets::modular_exp::IN_MODULUS, modulus);

        Ok(())
    }

    fn read_modular_exp(&mut self, mod_size: usize, result: &mut [u8]) -> Result<(), Error> {
        self.read_operand(offsets::modular_exp::OUT_RESULT, &mut result[..mod_size]);
        Ok(())
    }

    fn prepare_rsa_crt_exp(
        &mut self,
        ciphertext: &[u8],
        params: &RsaCrtParams,
        result_len: usize,
    ) -> Result<(), Error> {
        let p_size = params.prime_p.len();
        let q_size = params.prime_q.len();
        let mod_size = p_size + q_size; // n = p * q

        if ciphertext.len() > mod_size
            || params.dp.len() != p_size
            || params.dq.len() != q_size
            || params.qinv.len() != p_size
            || result_len < mod_size
        {
            return Err(Error::InvalidSize);
        }

        self.set_mode(PkaMode::RsaCrtExp);

        // HAL uses byte-aligned bit sizes for RSA CRT
        let mod_nb_bits = (mod_size * 8) as u32;

        self.write_ram_word(offsets::rsa_crt::IN_MOD_NB_BITS, mod_nb_bits);

        self.write_operand(offsets::rsa_crt::IN_PRIME_P, params.prime_p);
        self.write_operand(offsets::rsa_crt::IN_PRIME_Q, params.prime_q);
        self.write_operand(offsets::rsa_crt::IN_DP_CRT, params.dp);
        self.write_operand(offsets::rsa_crt::IN_DQ_CRT, params.dq);
        self.write_operand(offsets::rsa_crt::IN_QINV_CRT, params.qinv);
        self.write_operand(offsets::rsa_crt::IN_EXPONENT_BASE, ciphertext);

        Ok(())
    }

    fn read_rsa_crt_exp(&mut self, mod_size: usize, result: &mut [u8]) -> Result<(), Error> {
        self.read_operand(offsets::rsa_crt::OUT_RESULT, &mut result[..mod_size]);
        Ok(())
    }

    // ========================================================================
    // Modular Arithmetic Operations
    // ========================================================================

    fn prepare_modular_inv(&mut self, a: &[u8], modulus: &[u8], result_len: usize) -> Result<(), Error> {
        let size = modulus.len();

        if a.len() != size || result_len < size {
            return Err(Error::InvalidSize);
        }

        self.set_mode(PkaMode::ModularInv);

        let nb_bits = Self::get_opt_bit_size(size, modulus[0]);
        self.write_ram_word(offsets::modular_inv::IN_NB_BITS, nb_bits);

        self.write_operand(offsets::modular_inv::IN_OP1, a);
        self.write_operand(offsets::modular_inv::IN_OP2_MOD, modulus);

        Ok(())
    }

    fn read_modular_inv(&mut self, size: usize, result: &mut [u8]) -> Result<(), Error> {
        self.read_operand(offsets::modular_inv::OUT_RESULT, &mut result[..size]);
        Ok(())
    }

    // Generic arithmetic operation helpers, used by modular_add, modular_sub,
    // arithmetic_mul, and montgomery_mul.
    fn prepare_arithmetic_op(
        &mut self,
        mode: PkaMode,
        a: &[u8],
        b: &[u8],
        modulus: Option<&[u8]>,
    ) -> Result<(), Error> {
        let size = a.len();

        if b.len() != size {
            return Err(Error::InvalidSize);
        }

        self.set_mode(mode);

        // HAL uses byte-aligned bit sizes for arithmetic operations
        let nb_bits = (size * 8) as u32;
        self.write_ram_word(offsets::arithmetic::IN_NB_BITS, nb_bits);

        self.write_operand(offsets::arithmetic::IN_OP1, a);
        self.write_operand(offsets::arithmetic::IN_OP2, b);

        if let Some(m) = modulus {
            self.write_operand(offsets::arithmetic::IN_OP3_MOD, m);
        }

        Ok(())
    }

    fn read_arithmetic_op(&mut self, mode: PkaMode, size: usize, result: &mut [u8]) -> Result<(), Error> {
        let result_size = if mode == PkaMode::ArithmeticMul { size * 2 } else { size };
        self.read_operand(offsets::arithmetic::OUT_RESULT, &mut result[..result_size]);
        Ok(())
    }

    // ========================================================================
    // Montgomery Operations
    // ========================================================================

    fn prepare_montgomery_param(&mut self, modulus: &[u8], result_len: usize) -> Result<(), Error> {
        let size = modulus.len();
        let word_count = size.div_ceil(4);

        if result_len < word_count {
            return Err(Error::InvalidSize);
        }

        self.set_mode(PkaMode::MontgomeryParam);

        // Skip leading zero bytes to find the actual MSB (matching HAL behavior)
        let mut bytes_to_skip = 0;
        while bytes_to_skip < size && modulus[bytes_to_skip] == 0 {
            bytes_to_skip += 1;
        }
        let new_size = size - bytes_to_skip;
        let first_nonzero = if bytes_to_skip < size {
            modulus[bytes_to_skip]
        } else {
            0
        };

        let nb_bits = Self::get_opt_bit_size(new_size, first_nonzero);
        self.write_ram_word(offsets::montgomery_param::IN_MOD_NB_BITS, nb_bits);
        self.write_operand(offsets::montgomery_param::IN_MODULUS, modulus);

        Ok(())
    }

    fn read_montgomery_param(&mut self, word_count: usize, result: &mut [u32]) -> Result<(), Error> {
        // Read result as u32 words (native PKA format)
        for i in 0..word_count {
            result[i] = self.read_ram_word(offsets::montgomery_param::OUT_PARAMETER + i * 4);
        }
        Ok(())
    }

    fn prepare_modular_exp_fast(
        &mut self,
        base: &[u8],
        exponent: &[u8],
        modulus: &[u8],
        montgomery_param: &[u32],
        result_len: usize,
    ) -> Result<(), Error> {
        let mod_size = modulus.len();
        let exp_size = exponent.len();

        if base.len() > mod_size || result_len < mod_size {
            return Err(Error::InvalidSize);
        }

        self.set_mode(PkaMode::ModularExpFast);

        let exp_nb_bits = (exp_size * 8) as u32;
        let mod_nb_bits = (mod_size * 8) as u32;

        self.write_ram_word(offsets::modular_exp::IN_EXP_NB_BITS, exp_nb_bits);
        self.write_ram_word(offsets::modular_exp::IN_OP_NB_BITS, mod_nb_bits);

        self.write_montgomery_param(offsets::modular_exp::IN_MONTGOMERY_PARAM, montgomery_param);

        self.write_operand(offsets::modular_exp::IN_EXPONENT_BASE, base);
        self.write_operand(offsets::modular_exp::IN_EXPONENT, exponent);
        self.write_operand(offsets::modular_exp::IN_MODULUS, modulus);

        Ok(())
    }

    fn read_modular_exp_fast(&mut self, mod_size: usize, result: &mut [u8]) -> Result<(), Error> {
        // Modular exponentiation (fast mode) doesn't write to OUT_ERROR
        // Errors are indicated by SR flags which are checked in the wait helper
        self.read_operand(offsets::modular_exp::OUT_RESULT, &mut result[..mod_size]);
        Ok(())
    }

    #[cfg(not(pka_v1c))]
    fn prepare_modular_exp_protect(&mut self, params: &ModExpProtectParams, result_len: usize) -> Result<(), Error> {
        let mod_size = params.modulus.len();
        let exp_size = params.exponent.len();

        if params.base.len() > mod_size || params.phi.len() != mod_size || result_len < mod_size {
            return Err(Error::InvalidSize);
        }

        self.set_mode(PkaMode::ModularExpProtect);

        // HAL uses byte-aligned bit sizes for modular exponentiation
        let exp_nb_bits = (exp_size * 8) as u32;
        let mod_nb_bits = (mod_size * 8) as u32;

        self.write_ram_word(offsets::modular_exp_protect::IN_EXP_NB_BITS, exp_nb_bits);
        self.write_ram_word(offsets::modular_exp_protect::IN_OP_NB_BITS, mod_nb_bits);

        self.write_operand(offsets::modular_exp_protect::IN_EXPONENT_BASE, params.base);
        self.write_operand(offsets::modular_exp_protect::IN_EXPONENT, params.exponent);
        self.write_operand(offsets::modular_exp_protect::IN_MODULUS, params.modulus);
        self.write_operand(offsets::modular_exp_protect::IN_PHI, params.phi);

        Ok(())
    }

    #[cfg(not(pka_v1c))]
    fn read_modular_exp_protect(&mut self, mod_size: usize, result: &mut [u8]) -> Result<(), Error> {
        // Modular exponentiation (protected mode) doesn't write to OUT_ERROR
        // Errors are indicated by SR flags which are checked in the wait helper
        self.read_operand(offsets::modular_exp_protect::OUT_RESULT, &mut result[..mod_size]);
        Ok(())
    }

    // ========================================================================
    // Additional Arithmetic Operations
    // ========================================================================

    fn prepare_arithmetic_add(&mut self, a: &[u8], b: &[u8], result_len: usize) -> Result<(), Error> {
        let size = a.len();

        if b.len() != size || result_len < size {
            return Err(Error::InvalidSize);
        }

        self.set_mode(PkaMode::ArithmeticAdd);

        let nb_bits = Self::get_opt_bit_size(size, a[0].max(b[0]));
        self.write_ram_word(offsets::arithmetic::IN_NB_BITS, nb_bits);

        self.write_operand(offsets::arithmetic::IN_OP1, a);
        self.write_operand(offsets::arithmetic::IN_OP2, b);

        Ok(())
    }

    fn read_arithmetic_add(&mut self, size: usize, result: &mut [u8]) -> Result<(), Error> {
        self.read_operand(offsets::arithmetic::OUT_RESULT, &mut result[..size]);
        Ok(())
    }

    fn prepare_arithmetic_sub(&mut self, a: &[u8], b: &[u8], result_len: usize) -> Result<(), Error> {
        let size = a.len();

        if b.len() != size || result_len < size {
            return Err(Error::InvalidSize);
        }

        self.set_mode(PkaMode::ArithmeticSub);

        let nb_bits = Self::get_opt_bit_size(size, a[0].max(b[0]));
        self.write_ram_word(offsets::arithmetic::IN_NB_BITS, nb_bits);

        self.write_operand(offsets::arithmetic::IN_OP1, a);
        self.write_operand(offsets::arithmetic::IN_OP2, b);

        Ok(())
    }

    fn read_arithmetic_sub(&mut self, size: usize, result: &mut [u8]) -> Result<(), Error> {
        self.read_operand(offsets::arithmetic::OUT_RESULT, &mut result[..size]);
        Ok(())
    }

    fn prepare_comparison(&mut self, a: &[u8], b: &[u8]) -> Result<(), Error> {
        let size = a.len();

        if b.len() != size {
            return Err(Error::InvalidSize);
        }

        self.set_mode(PkaMode::Comparison);

        // HAL uses byte-aligned bit sizes for comparison
        let nb_bits = (size * 8) as u32;
        self.write_ram_word(offsets::arithmetic::IN_NB_BITS, nb_bits);

        self.write_operand(offsets::arithmetic::IN_OP1, a);
        self.write_operand(offsets::arithmetic::IN_OP2, b);

        Ok(())
    }

    fn read_comparison(&mut self) -> Result<ComparisonResult, Error> {
        let result = self.read_ram_word(offsets::arithmetic::OUT_RESULT);

        // PKA comparison result encoding (from STM32WBA reference manual)
        match result {
            0xED2C => Ok(ComparisonResult::Equal),   // A == B
            0x7AF8 => Ok(ComparisonResult::Greater), // A > B
            0x916A => Ok(ComparisonResult::Less),    // A < B
            _ => Err(Error::OperationError),
        }
    }

    fn prepare_modular_red(&mut self, a: &[u8], modulus: &[u8], result_len: usize) -> Result<(), Error> {
        let op_size = a.len();
        let mod_size = modulus.len();

        if result_len < mod_size {
            return Err(Error::InvalidSize);
        }

        self.set_mode(PkaMode::ModularRed);

        let op_nb_bits = (op_size * 8) as u32;
        let mod_nb_bits = (mod_size * 8) as u32;

        self.write_ram_word(offsets::modular_red::IN_OP_LENGTH, op_nb_bits);
        self.write_ram_word(offsets::modular_red::IN_MOD_LENGTH, mod_nb_bits);

        self.write_operand(offsets::modular_red::IN_OPERAND, a);
        self.write_operand(offsets::modular_red::IN_MODULUS, modulus);

        Ok(())
    }

    fn read_modular_red(&mut self, mod_size: usize, result: &mut [u8]) -> Result<(), Error> {
        self.read_operand(offsets::modular_red::OUT_RESULT, &mut result[..mod_size]);
        Ok(())
    }

    // ========================================================================
    // Advanced ECC Operations
    // ========================================================================

    #[cfg(not(pka_v1c))]
    fn prepare_ecc_complete_add(
        &mut self,
        curve: &EcdsaCurveParams,
        p: &EccProjectivePoint,
        q: &EccProjectivePoint,
        result_size: usize,
    ) -> Result<(), Error> {
        let modulus_size = curve.p_modulus.len();

        if p.size != modulus_size || q.size != modulus_size || result_size != modulus_size {
            return Err(Error::InvalidSize);
        }

        let mod_nb_bits = Self::get_opt_bit_size(modulus_size, curve.p_modulus[0]);

        self.write_ram_word(offsets::ecc_complete_add::IN_MOD_NB_BITS, mod_nb_bits);
        self.write_ram_word(offsets::ecc_complete_add::IN_A_COEFF_SIGN, curve.a_coefficient_sign);

        self.write_operand(offsets::ecc_complete_add::IN_A_COEFF, curve.a_coefficient);
        self.write_operand(offsets::ecc_complete_add::IN_MOD_P, curve.p_modulus);

        // Write point P
        self.write_operand(offsets::ecc_complete_add::IN_POINT1_X, &p.x[..modulus_size]);
        self.write_operand(offsets::ecc_complete_add::IN_POINT1_Y, &p.y[..modulus_size]);
        self.write_operand(offsets::ecc_complete_add::IN_POINT1_Z, &p.z[..modulus_size]);

        // Write point Q
        self.write_operand(offsets::ecc_complete_add::IN_POINT2_X, &q.x[..modulus_size]);
        self.write_operand(offsets::ecc_complete_add::IN_POINT2_Y, &q.y[..modulus_size]);
        self.write_operand(offsets::ecc_complete_add::IN_POINT2_Z, &q.z[..modulus_size]);

        self.set_mode(PkaMode::EccCompleteAdd);
        Ok(())
    }

    #[cfg(not(pka_v1c))]
    fn read_ecc_complete_add(&mut self, modulus_size: usize, result: &mut EccProjectivePoint) -> Result<(), Error> {
        // Read result
        self.read_operand(offsets::ecc_complete_add::OUT_RESULT_X, &mut result.x[..modulus_size]);
        self.read_operand(offsets::ecc_complete_add::OUT_RESULT_Y, &mut result.y[..modulus_size]);
        self.read_operand(offsets::ecc_complete_add::OUT_RESULT_Z, &mut result.z[..modulus_size]);

        Ok(())
    }

    #[cfg(not(pka_v1c))]
    fn prepare_double_base_ladder(
        &mut self,
        curve: &EcdsaCurveParams,
        k: &[u8],
        p: &EccProjectivePoint,
        m: &[u8],
        q: &EccProjectivePoint,
        result_size: usize,
    ) -> Result<(), Error> {
        let modulus_size = curve.p_modulus.len();
        let order_size = curve.order.len();

        if k.len() != order_size
            || m.len() != order_size
            || p.size != modulus_size
            || q.size != modulus_size
            || result_size != modulus_size
        {
            return Err(Error::InvalidSize);
        }

        let order_nb_bits = Self::get_opt_bit_size(order_size, curve.order[0]);
        let mod_nb_bits = Self::get_opt_bit_size(modulus_size, curve.p_modulus[0]);

        self.write_ram_word(offsets::double_base_ladder::IN_PRIME_ORDER_NB_BITS, order_nb_bits);
        self.write_ram_word(offsets::double_base_ladder::IN_MOD_NB_BITS, mod_nb_bits);
        self.write_ram_word(offsets::double_base_ladder::IN_A_COEFF_SIGN, curve.a_coefficient_sign);

        self.write_operand(offsets::double_base_ladder::IN_A_COEFF, curve.a_coefficient);
        self.write_operand(offsets::double_base_ladder::IN_MOD_P, curve.p_modulus);

        // Write scalars
        self.write_operand(offsets::double_base_ladder::IN_K, k);
        self.write_operand(offsets::double_base_ladder::IN_M, m);

        // Write point P
        self.write_operand(offsets::double_base_ladder::IN_POINT1_X, &p.x[..modulus_size]);
        self.write_operand(offsets::double_base_ladder::IN_POINT1_Y, &p.y[..modulus_size]);
        self.write_operand(offsets::double_base_ladder::IN_POINT1_Z, &p.z[..modulus_size]);

        // Write point Q
        self.write_operand(offsets::double_base_ladder::IN_POINT2_X, &q.x[..modulus_size]);
        self.write_operand(offsets::double_base_ladder::IN_POINT2_Y, &q.y[..modulus_size]);
        self.write_operand(offsets::double_base_ladder::IN_POINT2_Z, &q.z[..modulus_size]);

        self.set_mode(PkaMode::DoubleBaseLadder);
        Ok(())
    }

    #[cfg(not(pka_v1c))]
    fn read_double_base_ladder(&mut self, modulus_size: usize, result: &mut EccPoint) -> Result<(), Error> {
        // Check for errors
        let status = self.read_ram_word(offsets::double_base_ladder::OUT_ERROR);
        if status != Self::SUCCESS {
            return Err(Error::OperationError);
        }

        // Read result (affine coordinates)
        self.read_operand(offsets::double_base_ladder::OUT_RESULT_X, &mut result.x[..modulus_size]);
        self.read_operand(offsets::double_base_ladder::OUT_RESULT_Y, &mut result.y[..modulus_size]);

        Ok(())
    }

    #[cfg(not(pka_v1c))]
    fn prepare_projective_to_affine(
        &mut self,
        modulus: &[u8],
        montgomery_param: &[u32],
        point: &EccProjectivePoint,
        result_size: usize,
    ) -> Result<(), Error> {
        let modulus_size = modulus.len();

        if point.size != modulus_size || result_size != modulus_size {
            return Err(Error::InvalidSize);
        }

        let mod_nb_bits = Self::get_opt_bit_size(modulus_size, modulus[0]);

        self.write_ram_word(offsets::projective_to_affine::IN_MOD_NB_BITS, mod_nb_bits);
        self.write_operand(offsets::projective_to_affine::IN_MOD_P, modulus);

        self.write_montgomery_param(offsets::projective_to_affine::IN_MONTGOMERY_PARAM, montgomery_param);

        // Write projective point
        self.write_operand(offsets::projective_to_affine::IN_POINT_X, &point.x[..modulus_size]);
        self.write_operand(offsets::projective_to_affine::IN_POINT_Y, &point.y[..modulus_size]);
        self.write_operand(offsets::projective_to_affine::IN_POINT_Z, &point.z[..modulus_size]);

        self.set_mode(PkaMode::EccProjectiveToAffine);
        Ok(())
    }

    #[cfg(not(pka_v1c))]
    fn read_projective_to_affine(&mut self, modulus_size: usize, result: &mut EccPoint) -> Result<(), Error> {
        // Check for errors
        let status = self.read_ram_word(offsets::projective_to_affine::OUT_ERROR);
        if status != Self::SUCCESS {
            return Err(Error::OperationError);
        }

        // Read affine result
        self.read_operand(
            offsets::projective_to_affine::OUT_RESULT_X,
            &mut result.x[..modulus_size],
        );
        self.read_operand(
            offsets::projective_to_affine::OUT_RESULT_Y,
            &mut result.y[..modulus_size],
        );

        Ok(())
    }

    // ========================================================================
    // Internal Helper Functions
    // ========================================================================

    #[cfg(not(pka_v1c))]
    fn begin_init(&mut self) -> Result<bool, Error> {
        let p = T::regs();
        let sr_ptr = p.sr().as_ptr() as *const u32;

        // Check if PKA is already enabled and initialized
        let sr_raw = unsafe { sr_ptr.read_volatile() };
        let cr_raw = p.cr().read().0;

        // If already enabled and INITOK is set, skip re-initialization
        if (cr_raw & 0x01) != 0 && (sr_raw & 0x01) != 0 {
            return Ok(false);
        }

        // If not enabled, enable it
        if (cr_raw & 0x01) == 0 {
            #[cfg(rng_wba6)]
            {
                // On STM32WBA6, PKA requires RNG to be running for RAM initialization
                use crate::pac::rcc::vals::Rngsel;

                let rcc = crate::pac::RCC;
                let was_rng_enabled = rcc.ahb2enr().read().rngen();

                if !was_rng_enabled {
                    // Configure RNG clock source to HSI (required for PKA)
                    rcc.ccipr2().modify(|w| w.set_rngsel(Rngsel::Hsi));

                    // Enable RNG clock
                    rcc.ahb2enr().modify(|w| w.set_rngen(true));

                    // Enable RNG peripheral itself
                    let rng = crate::pac::RNG;
                    rng.cr().modify(|w| w.set_rngen(true));

                    // Small delay for RNG to start
                    cortex_m::asm::delay(10000); // ~100us at 96MHz
                }
            }

            // Enable PKA and wait for RAM erase to complete
            let mut timeout: u32 = 0;
            loop {
                p.cr().write(|w| w.set_en(true));

                // Check if EN bit is set
                if p.cr().read().en() {
                    break;
                }

                timeout += 1;
                if timeout > Self::RAM_ERASE_TIMEOUT {
                    return Err(Error::Timeout);
                }
            }
        }

        Ok(true)
    }

    // Clears all SR error/done flags. Called after INITOK asserts.
    fn finish_init(&mut self) {
        T::regs().clrfr().write(|w| {
            w.set_procendfc(true);
            w.set_ramerrfc(true);
            w.set_addrerrfc(true);
            #[cfg(not(pka_v1c))]
            w.set_operrfc(true);
        });
    }

    // Wait for INITOK (bit 0 of SR) - indicated RAM initialization complete
    #[cfg(not(pka_v1c))]
    fn wait_initok_blocking(&mut self) -> Result<(), Error> {
        let p = T::regs();
        let sr_ptr = p.sr().as_ptr() as *const u32;
        let mut timeout: u32 = 0;
        loop {
            let sr_raw = unsafe { sr_ptr.read_volatile() };
            if sr_raw & 0x01 != 0 {
                return Ok(());
            }
            timeout += 1;
            if timeout > 1_000_000 {
                return Err(Error::Timeout);
            }
        }
    }

    #[cfg(not(pka_v1c))]
    fn ensure_init_blocking(&mut self) -> Result<(), Error> {
        if self.begin_init()? {
            self.wait_initok_blocking()?;
        }
        self.finish_init();
        Ok(())
    }

    // pka_v1c has no RAM initialization to wait for: enabling is all there is to it.
    #[cfg(pka_v1c)]
    fn ensure_init_blocking(&mut self) -> Result<(), Error> {
        let p = T::regs();
        if !p.cr().read().en() {
            p.cr().write(|w| w.set_en(true));
        }
        self.finish_init();
        Ok(())
    }

    /// Whether the PKA runs in limited mode, in which only ECDSA signature
    /// verification is available and every other operation fails with
    /// [`Error::OperationError`].
    ///
    /// Some parts have such a PKA, meant for secure boot: the STM32H56x, as
    /// opposed to the STM32H57x.
    ///
    /// The flag is only valid with the engine enabled, which takes the RNG.
    #[cfg(any(pka_v1a, pka_c5))]
    pub fn is_limited(&mut self) -> Result<bool, Error> {
        let _op = self.operation()?;
        Ok(T::regs().sr().read().lmf())
    }

    /// Zero out the PKA RAM (basic hygiene scrub).
    ///
    /// Writes 0 to every word of the PKA internal RAM. Call this between
    /// operations that touch sensitive material (e.g. private keys) to avoid
    /// leaking intermediates from prior ops through PKA RAM.
    pub fn scrub(&mut self) {
        #[cfg(any(pka_v1a, pka_v1b, pka_c5))]
        const PKA_RAM_WORDS: usize = 1334;
        #[cfg(pka_v1c)]
        const PKA_RAM_WORDS: usize = 894;

        let p = T::regs();
        for i in 0..PKA_RAM_WORDS {
            unsafe {
                let ptr = p.ram(i).as_ptr() as *mut u32;
                ptr.write_volatile(0);
            }
        }
    }

    fn set_mode(&mut self, mode: PkaMode) {
        let p = T::regs();
        p.cr().modify(|w| {
            w.set_mode(pac::pka::vals::Mode::from_bits(mode as u8));
            w.set_procendie(false);
            w.set_ramerrie(false);
            w.set_addrerrie(false);
            #[cfg(not(pka_v1c))]
            w.set_operrie(false);
        });
    }

    fn start_and_wait_blocking(&mut self) -> Result<(), Error> {
        let p = T::regs();

        p.cr().modify(|w| w.set_start(true));

        let mut timeout: u32 = 0;
        loop {
            let sr = p.sr().read();

            if sr.ramerrf() {
                p.clrfr().write(|w| w.set_ramerrfc(true));
                return Err(Error::RamError);
            }
            if sr.addrerrf() {
                p.clrfr().write(|w| w.set_addrerrfc(true));
                return Err(Error::AddressError);
            }
            #[cfg(not(pka_v1c))]
            if sr.operrf() {
                p.clrfr().write(|w| w.set_operrfc(true));
                return Err(Error::OperationError);
            }
            if sr.procendf() {
                p.clrfr().write(|w| w.set_procendfc(true));
                break;
            }

            timeout += 1;
            if timeout > 10_000_000 {
                return Err(Error::Timeout);
            }
        }

        Ok(())
    }

    async fn start_and_wait_async(&mut self) -> Result<(), Error> {
        let p = T::regs();

        // Arm the interrupts and trigger the operation. The ISR clears the IE bits
        // on completion (so the IRQ doesn't refire); poll_fn below reads SR and
        // clears the flags itself.
        p.cr().modify(|w| {
            w.set_procendie(true);
            w.set_ramerrie(true);
            w.set_addrerrie(true);
            #[cfg(not(pka_v1c))]
            w.set_operrie(true);
            w.set_start(true);
        });

        let res = poll_fn(|cx| {
            if let Some(result) = Self::check_sr() {
                return Poll::Ready(result);
            }
            PKA_WAKER.register(cx.waker());
            // Re-check after registering to close the race window where the IRQ
            // fires between the first SR read and waker registration.
            if let Some(result) = Self::check_sr() {
                return Poll::Ready(result);
            }
            Poll::Pending
        })
        .await;

        // Ensure IE bits are off (the ISR usually clears them, but if poll_fn
        // returned Ready on its first pass the ISR may not have run).
        p.cr().modify(|w| {
            w.set_procendie(false);
            w.set_ramerrie(false);
            w.set_addrerrie(false);
            #[cfg(not(pka_v1c))]
            w.set_operrie(false);
        });

        res
    }

    fn check_sr() -> Option<Result<(), Error>> {
        let p = T::regs();
        let sr = p.sr().read();

        if sr.ramerrf() {
            p.clrfr().write(|w| w.set_ramerrfc(true));
            return Some(Err(Error::RamError));
        }
        if sr.addrerrf() {
            p.clrfr().write(|w| w.set_addrerrfc(true));
            return Some(Err(Error::AddressError));
        }
        #[cfg(not(pka_v1c))]
        if sr.operrf() {
            p.clrfr().write(|w| w.set_operrfc(true));
            return Some(Err(Error::OperationError));
        }
        if sr.procendf() {
            p.clrfr().write(|w| w.set_procendfc(true));
            return Some(Ok(()));
        }
        None
    }

    fn get_opt_bit_size(byte_count: usize, msb: u8) -> u32 {
        opt_bit_size(byte_count, msb)
    }

    fn write_operand(&mut self, offset: usize, data: &[u8]) {
        let n = data.len();
        let word_count = n.div_ceil(4);

        for index in 0..(n / 4) {
            let i = n - (index * 4);
            let word = (data[i - 1] as u32)
                | ((data[i - 2] as u32) << 8)
                | ((data[i - 3] as u32) << 16)
                | ((data[i - 4] as u32) << 24);
            self.write_ram_word(offset + index * 4, word);
        }

        let remainder = n % 4;
        if remainder > 0 {
            let index = n / 4;
            let word = match remainder {
                1 => data[0] as u32,
                2 => (data[1] as u32) | ((data[0] as u32) << 8),
                3 => (data[2] as u32) | ((data[1] as u32) << 8) | ((data[0] as u32) << 16),
                _ => 0,
            };
            self.write_ram_word(offset + index * 4, word);
        }

        // Terminate with two zero words (matches ST-HAL __PKA_RAM_PARAM_END macro)
        self.write_ram_word(offset + word_count * 4, 0);
        self.write_ram_word(offset + (word_count + 1) * 4, 0);
    }

    fn read_operand(&self, offset: usize, data: &mut [u8]) {
        let n = data.len();

        for index in 0..(n / 4) {
            let word = self.read_ram_word(offset + index * 4);
            let i = n - (index * 4);
            data[i - 1] = (word & 0xFF) as u8;
            data[i - 2] = ((word >> 8) & 0xFF) as u8;
            data[i - 3] = ((word >> 16) & 0xFF) as u8;
            data[i - 4] = ((word >> 24) & 0xFF) as u8;
        }

        let remainder = n % 4;
        if remainder > 0 {
            let index = n / 4;
            let word = self.read_ram_word(offset + index * 4);
            match remainder {
                1 => data[0] = (word & 0xFF) as u8,
                2 => {
                    data[1] = (word & 0xFF) as u8;
                    data[0] = ((word >> 8) & 0xFF) as u8;
                }
                3 => {
                    data[2] = (word & 0xFF) as u8;
                    data[1] = ((word >> 8) & 0xFF) as u8;
                    data[0] = ((word >> 16) & 0xFF) as u8;
                }
                _ => {}
            }
        }
    }

    /// Writes a Montgomery parameter as the little-endian words the hardware
    /// produced it in, terminated like any other operand.
    fn write_montgomery_param(&mut self, offset: usize, words: &[u32]) {
        for (i, &word) in words.iter().enumerate() {
            self.write_ram_word(offset + i * 4, word);
        }
        self.write_ram_word(offset + words.len() * 4, 0);
        self.write_ram_word(offset + (words.len() + 1) * 4, 0);
    }

    fn write_ram_word(&mut self, offset: usize, value: u32) {
        let p = T::regs();
        let word_index = offset / 4;
        unsafe {
            let ram_ptr = p.ram(word_index).as_ptr() as *mut u32;
            ram_ptr.write_volatile(value);
        }
    }

    fn read_ram_word(&self, offset: usize) -> u32 {
        let p = T::regs();
        let word_index = offset / 4;
        unsafe {
            let ram_ptr = p.ram(word_index).as_ptr() as *const u32;
            ram_ptr.read_volatile()
        }
    }
}

// ============================================================================
// Public Blocking API
// ============================================================================

impl<'d, T: Instance> Pka<'d, T, Blocking> {
    /// Verify an ECDSA signature.
    ///
    /// # Arguments
    /// * `curve` -- Curve parameters.
    /// * `public_key` -- Public key `(Qx, Qy)`.
    /// * `signature` -- Signature `(r, s)`.
    /// * `message_hash` -- Hash of the message being verified.
    ///
    /// # Returns
    /// `Ok(true)` if the signature is valid, `Ok(false)` if invalid.
    pub fn ecdsa_verify_blocking(
        &mut self,
        curve: &EcdsaCurveParams,
        public_key: &EcdsaPublicKey,
        signature: &EcdsaSignature,
        message_hash: &[u8],
    ) -> Result<bool, Error> {
        let _op = self.operation()?;
        self.prepare_ecdsa_verify(curve, public_key, signature, message_hash)?;
        self.start_and_wait_blocking()?;
        self.read_ecdsa_verify()
    }

    /// Generate an ECDSA signature.
    ///
    /// The nonce is drawn from `rng`, uniformly in `1..n` by rejection sampling, and
    /// never leaves the driver.
    ///
    /// # Arguments
    /// * `curve` -- Curve parameters.
    /// * `private_key` -- Private key `d`.
    /// * `message_hash` -- Hash of the message to sign.
    /// * `rng` -- The random number generator the nonce comes from.
    /// * `signature_r`, `signature_s` -- Output buffers for the `(r, s)` signature.
    pub fn ecdsa_sign_blocking<RM: Mode>(
        &mut self,
        curve: &EcdsaCurveParams,
        private_key: &[u8],
        message_hash: &[u8],
        rng: &mut crate::rng::Rng<'_, RM>,
        signature_r: &mut [u8],
        signature_s: &mut [u8],
    ) -> Result<(), Error> {
        let mut k = [0u8; MAX_ORDER_SIZE];
        let k = &mut k[..curve.order.len()];
        let result = (|| {
            for _ in 0..SIGN_ATTEMPTS {
                random_nonce(curve, rng, k);
                match self.ecdsa_sign_with_nonce_blocking(curve, private_key, k, message_hash, signature_r, signature_s)
                {
                    // A zero signature component, which another nonce fixes.
                    Err(Error::OperationError) => continue,
                    result => return result,
                }
            }
            Err(Error::OperationError)
        })();
        zeroize(k);
        result
    }

    /// Generate an ECDSA signature with a caller-supplied nonce.
    ///
    /// Prefer [`Self::ecdsa_sign_blocking`], which draws the nonce itself. This is for
    /// deterministic signatures (RFC 6979) and known-answer tests.
    ///
    /// # Arguments
    /// * `curve` -- Curve parameters.
    /// * `private_key` -- Private key `d`.
    /// * `k` -- Ephemeral key.
    /// * `message_hash` -- Hash of the message to sign.
    /// * `signature_r`, `signature_s` -- Output buffers for the `(r, s)` signature.
    ///
    /// # Security Warning
    /// The `k` value MUST be:
    /// - Uniformly random in `1..n`, or derived as RFC 6979 prescribes
    /// - Unique for every signature
    /// - Never reused, predictable or biased
    ///
    /// Failure to ensure this will compromise the private key.
    pub fn ecdsa_sign_with_nonce_blocking(
        &mut self,
        curve: &EcdsaCurveParams,
        private_key: &[u8],
        k: &[u8],
        message_hash: &[u8],
        signature_r: &mut [u8],
        signature_s: &mut [u8],
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let order_size = curve.order.len();
        self.prepare_ecdsa_sign(curve, private_key, k, message_hash, signature_r, signature_s)?;
        self.start_and_wait_blocking()?;
        self.read_ecdsa_sign(order_size, signature_r, signature_s)
    }

    /// Perform ECC scalar multiplication: `result = k * P`.
    ///
    /// This is the core operation for ECDH key agreement:
    /// - To generate a public key: `public = private_key * G` (generator point).
    /// - To compute a shared secret: `shared = my_private * peer_public`.
    ///
    /// # Arguments
    /// * `curve` -- Curve parameters.
    /// * `k` -- Scalar multiplier.
    /// * `point_x`, `point_y` -- Input point coordinates.
    /// * `result` -- Output point (must be initialized with the correct size).
    pub fn ecc_mul_blocking(
        &mut self,
        curve: &EcdsaCurveParams,
        k: &[u8],
        point_x: &[u8],
        point_y: &[u8],
        result: &mut EccPoint,
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let modulus_size = curve.p_modulus.len();
        self.prepare_ecc_mul(curve, k, point_x, point_y, result.size)?;
        self.start_and_wait_blocking()?;
        self.read_ecc_mul(modulus_size, result)
    }

    /// Check if a point is on the curve.
    ///
    /// Call this to validate any externally-provided public key before using
    /// it in cryptographic operations.
    pub fn point_check_blocking(
        &mut self,
        curve: &EcdsaCurveParams,
        point_x: &[u8],
        point_y: &[u8],
    ) -> Result<bool, Error> {
        let _op = self.operation()?;
        #[cfg_attr(pka_v1c, allow(unused_mut))]
        let mut r2 = [0u32; MAX_ECC_BYTES / 4];
        let words = curve.p_modulus.len().div_ceil(4);
        #[cfg(not(pka_v1c))]
        self.montgomery_param_blocking_inner(curve.p_modulus, &mut r2[..words])?;
        self.prepare_point_check(curve, point_x, point_y, &r2[..words])?;
        self.start_and_wait_blocking()?;
        self.read_point_check()
    }

    /// Perform modular exponentiation: `result = base^exp mod n`.
    ///
    /// This is the core RSA operation:
    /// - Encryption: `ciphertext = plaintext^e mod n`
    /// - Decryption: `plaintext = ciphertext^d mod n`
    /// - Signing: `signature = hash^d mod n`
    /// - Verification: `hash = signature^e mod n`
    ///
    /// # Arguments
    /// * `base` -- Base value (plaintext/ciphertext).
    /// * `exponent` -- Exponent (`e` for encrypt/verify, `d` for decrypt/sign).
    /// * `modulus` -- RSA modulus `n`.
    /// * `result` -- Output buffer (must be at least the size of `modulus`).
    pub fn modular_exp_blocking(
        &mut self,
        base: &[u8],
        exponent: &[u8],
        modulus: &[u8],
        result: &mut [u8],
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let mod_size = modulus.len();
        self.prepare_modular_exp(base, exponent, modulus, result.len())?;
        self.start_and_wait_blocking()?;
        self.read_modular_exp(mod_size, result)
    }

    /// Perform RSA CRT exponentiation for fast decryption.
    ///
    /// Uses the Chinese Remainder Theorem for ~4x faster RSA private-key
    /// operations than [`modular_exp_blocking`](Self::modular_exp_blocking).
    ///
    /// # Arguments
    /// * `ciphertext` -- Encrypted data.
    /// * `params` -- CRT parameters (`p`, `q`, `dp`, `dq`, `qinv`).
    /// * `result` -- Output buffer.
    pub fn rsa_crt_exp_blocking(
        &mut self,
        ciphertext: &[u8],
        params: &RsaCrtParams,
        result: &mut [u8],
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let mod_size = params.prime_p.len() + params.prime_q.len();
        self.prepare_rsa_crt_exp(ciphertext, params, result.len())?;
        self.start_and_wait_blocking()?;
        self.read_rsa_crt_exp(mod_size, result)
    }

    /// Compute modular inverse: result = a^(-1) mod n.
    pub fn modular_inv_blocking(&mut self, a: &[u8], modulus: &[u8], result: &mut [u8]) -> Result<(), Error> {
        let _op = self.operation()?;
        self.modular_inv_blocking_inner(a, modulus, result)
    }

    /// [`Self::modular_inv_blocking`], inside an operation already started.
    fn modular_inv_blocking_inner(&mut self, a: &[u8], modulus: &[u8], result: &mut [u8]) -> Result<(), Error> {
        let size = modulus.len();
        self.prepare_modular_inv(a, modulus, result.len())?;
        self.start_and_wait_blocking()?;
        self.read_modular_inv(size, result)
    }

    /// Compute modular addition: result = (a + b) mod n.
    pub fn modular_add_blocking(&mut self, a: &[u8], b: &[u8], modulus: &[u8], result: &mut [u8]) -> Result<(), Error> {
        let _op = self.operation()?;
        self.prepare_arithmetic_op(PkaMode::ModularAdd, a, b, Some(modulus))?;
        self.start_and_wait_blocking()?;
        self.read_arithmetic_op(PkaMode::ModularAdd, a.len(), result)
    }

    /// Compute modular subtraction: result = (a - b) mod n.
    pub fn modular_sub_blocking(&mut self, a: &[u8], b: &[u8], modulus: &[u8], result: &mut [u8]) -> Result<(), Error> {
        let _op = self.operation()?;
        self.prepare_arithmetic_op(PkaMode::ModularSub, a, b, Some(modulus))?;
        self.start_and_wait_blocking()?;
        self.read_arithmetic_op(PkaMode::ModularSub, a.len(), result)
    }

    /// Compute arithmetic multiplication: result = a * b.
    pub fn arithmetic_mul_blocking(&mut self, a: &[u8], b: &[u8], result: &mut [u8]) -> Result<(), Error> {
        let _op = self.operation()?;
        self.arithmetic_mul_blocking_inner(a, b, result)
    }

    /// [`Self::arithmetic_mul_blocking`], inside an operation already started.
    fn arithmetic_mul_blocking_inner(&mut self, a: &[u8], b: &[u8], result: &mut [u8]) -> Result<(), Error> {
        self.prepare_arithmetic_op(PkaMode::ArithmeticMul, a, b, None)?;
        self.start_and_wait_blocking()?;
        self.read_arithmetic_op(PkaMode::ArithmeticMul, a.len(), result)
    }

    /// Compute the Montgomery parameter `R^2 mod n`.
    ///
    /// Required for fast modular exponentiation and other Montgomery-form
    /// operations. The result should be stored and reused for multiple
    /// operations against the same modulus.
    ///
    /// # Arguments
    /// * `modulus` -- The modulus `n`.
    /// * `result` -- Output buffer for `R^2 mod n` (must be at least
    ///   `ceil(modulus.len() / 4)` `u32` words).
    pub fn montgomery_param_blocking(&mut self, modulus: &[u8], result: &mut [u32]) -> Result<(), Error> {
        let _op = self.operation()?;
        self.montgomery_param_blocking_inner(modulus, result)
    }

    /// [`Self::montgomery_param_blocking`], inside an operation already started.
    fn montgomery_param_blocking_inner(&mut self, modulus: &[u8], result: &mut [u32]) -> Result<(), Error> {
        let word_count = modulus.len().div_ceil(4);
        self.prepare_montgomery_param(modulus, result.len())?;
        self.start_and_wait_blocking()?;
        self.read_montgomery_param(word_count, result)
    }

    /// Perform modular exponentiation with pre-computed Montgomery parameter
    /// (fast mode).
    ///
    /// Faster than [`modular_exp_blocking`](Self::modular_exp_blocking) when
    /// the Montgomery parameter has already been computed (via
    /// [`montgomery_param_blocking`](Self::montgomery_param_blocking)).
    ///
    /// # Arguments
    /// * `base` -- Base value.
    /// * `exponent` -- Exponent.
    /// * `modulus` -- Modulus `n`.
    /// * `montgomery_param` -- Pre-computed Montgomery parameter `R^2 mod n`.
    /// * `result` -- Output buffer (must be at least the size of `modulus`).
    pub fn modular_exp_fast_blocking(
        &mut self,
        base: &[u8],
        exponent: &[u8],
        modulus: &[u8],
        montgomery_param: &[u32],
        result: &mut [u8],
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let mod_size = modulus.len();
        self.prepare_modular_exp_fast(base, exponent, modulus, montgomery_param, result.len())?;
        self.start_and_wait_blocking()?;
        self.read_modular_exp_fast(mod_size, result)
    }

    /// Perform modular exponentiation with side-channel protection.
    ///
    /// Provides constant-time execution to protect against timing and power
    /// analysis attacks. Requires `phi(n)` as input.
    ///
    /// # Arguments
    /// * `params` -- Protected-mode parameters including `phi(n)`.
    /// * `result` -- Output buffer (must be at least the size of `params.modulus`).
    #[cfg(not(pka_v1c))]
    pub fn modular_exp_protect_blocking(
        &mut self,
        params: &ModExpProtectParams,
        result: &mut [u8],
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let mod_size = params.modulus.len();
        self.prepare_modular_exp_protect(params, result.len())?;
        self.start_and_wait_blocking()?;
        self.read_modular_exp_protect(mod_size, result)
    }

    /// Perform Montgomery multiplication: `result = (a * b * R^-1) mod n`.
    ///
    /// Useful for chaining operations in Montgomery form.
    pub fn montgomery_mul_blocking(
        &mut self,
        a: &[u8],
        b: &[u8],
        modulus: &[u8],
        result: &mut [u8],
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        self.prepare_arithmetic_op(PkaMode::MontgomeryMul, a, b, Some(modulus))?;
        self.start_and_wait_blocking()?;
        self.read_arithmetic_op(PkaMode::MontgomeryMul, a.len(), result)
    }

    /// Compute arithmetic addition: `result = a + b`.
    ///
    /// Note: the result may be one word larger than the inputs if there is overflow.
    pub fn arithmetic_add_blocking(&mut self, a: &[u8], b: &[u8], result: &mut [u8]) -> Result<(), Error> {
        let _op = self.operation()?;
        let size = a.len();
        self.prepare_arithmetic_add(a, b, result.len())?;
        self.start_and_wait_blocking()?;
        self.read_arithmetic_add(size, result)
    }

    /// Compute arithmetic subtraction: `result = a - b`.
    ///
    /// Note: if `a < b`, the result is the two's complement.
    pub fn arithmetic_sub_blocking(&mut self, a: &[u8], b: &[u8], result: &mut [u8]) -> Result<(), Error> {
        let _op = self.operation()?;
        let size = a.len();
        self.prepare_arithmetic_sub(a, b, result.len())?;
        self.start_and_wait_blocking()?;
        self.read_arithmetic_sub(size, result)
    }

    /// Compare two big integers.
    ///
    /// Returns whether `a < b`, `a == b`, or `a > b`.
    pub fn comparison_blocking(&mut self, a: &[u8], b: &[u8]) -> Result<ComparisonResult, Error> {
        let _op = self.operation()?;
        self.prepare_comparison(a, b)?;
        self.start_and_wait_blocking()?;
        self.read_comparison()
    }

    /// Compute modular reduction: result = a mod n.
    pub fn modular_red_blocking(&mut self, a: &[u8], modulus: &[u8], result: &mut [u8]) -> Result<(), Error> {
        let _op = self.operation()?;
        self.modular_red_blocking_inner(a, modulus, result)
    }

    /// [`Self::modular_red_blocking`], inside an operation already started.
    fn modular_red_blocking_inner(&mut self, a: &[u8], modulus: &[u8], result: &mut [u8]) -> Result<(), Error> {
        let mod_size = modulus.len();
        self.prepare_modular_red(a, modulus, result.len())?;
        self.start_and_wait_blocking()?;
        self.read_modular_red(mod_size, result)
    }

    /// ECC complete point addition in projective coordinates: `R = P + Q`.
    ///
    /// Handles all edge cases (point at infinity, point doubling, etc.).
    ///
    /// # Output representation
    /// The result is in **Jacobian** projective coordinates, where the affine
    /// point is recovered as `x = X / Z^2 mod p`, `y = Y / Z^3 mod p`. To convert
    /// the result to affine, call
    /// [`jacobian_to_affine_blocking`](Self::jacobian_to_affine_blocking) --
    /// **not** [`projective_to_affine_blocking`](Self::projective_to_affine_blocking),
    /// which uses the standard-projective formula and will return wrong values.
    ///
    /// # Arguments
    /// * `curve` -- Curve parameters.
    /// * `p` -- First point in projective coordinates.
    /// * `q` -- Second point in projective coordinates.
    /// * `result` -- Output point in Jacobian projective coordinates.
    #[cfg(not(pka_v1c))]
    pub fn ecc_complete_add_blocking(
        &mut self,
        curve: &EcdsaCurveParams,
        p: &EccProjectivePoint,
        q: &EccProjectivePoint,
        result: &mut EccProjectivePoint,
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let modulus_size = curve.p_modulus.len();
        self.prepare_ecc_complete_add(curve, p, q, result.size)?;
        self.start_and_wait_blocking()?;
        self.read_ecc_complete_add(modulus_size, result)
    }

    /// ECC double base ladder: `result = k*P + m*Q` (side-channel resistant).
    ///
    /// Computes the linear combination of two points using the double base
    /// ladder algorithm, which provides side-channel resistance.
    ///
    /// # Arguments
    /// * `curve` -- Curve parameters.
    /// * `k` -- Scalar for point `P`.
    /// * `p` -- First point in projective coordinates.
    /// * `m` -- Scalar for point `Q`.
    /// * `q` -- Second point in projective coordinates.
    /// * `result` -- Output point in affine coordinates.
    #[cfg(not(pka_v1c))]
    pub fn double_base_ladder_blocking(
        &mut self,
        curve: &EcdsaCurveParams,
        k: &[u8],
        p: &EccProjectivePoint,
        m: &[u8],
        q: &EccProjectivePoint,
        result: &mut EccPoint,
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let modulus_size = curve.p_modulus.len();
        self.prepare_double_base_ladder(curve, k, p, m, q, result.size)?;
        self.start_and_wait_blocking()?;
        self.read_double_base_ladder(modulus_size, result)
    }

    /// Convert a point from projective to affine coordinates.
    ///
    /// # Arguments
    /// * `modulus` -- The curve modulus `p`.
    /// * `montgomery_param` -- Pre-computed Montgomery parameter `R^2 mod p`.
    /// * `point` -- Point in projective coordinates.
    /// * `result` -- Output point in affine coordinates.
    #[cfg(not(pka_v1c))]
    pub fn projective_to_affine_blocking(
        &mut self,
        modulus: &[u8],
        montgomery_param: &[u32],
        point: &EccProjectivePoint,
        result: &mut EccPoint,
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let modulus_size = modulus.len();
        self.prepare_projective_to_affine(modulus, montgomery_param, point, result.size)?;
        self.start_and_wait_blocking()?;
        self.read_projective_to_affine(modulus_size, result)
    }

    /// Convert a Jacobian projective point `(X, Y, Z)` to affine `(x, y)`,
    /// computing `x = X * Z^-2 mod p` and `y = Y * Z^-3 mod p`.
    ///
    /// This is the correct normalization for the output of
    /// [`ecc_complete_add_blocking`](Self::ecc_complete_add_blocking), which
    /// produces points in **Jacobian** projective form. Do not use
    /// [`projective_to_affine_blocking`](Self::projective_to_affine_blocking)
    /// for that purpose -- it implements the **standard** projective formula
    /// `x = X/Z, y = Y/Z`, which gives incorrect results for Jacobian input.
    ///
    /// Implemented as a chain of 9 PKA ops: 1 `modular_inv`, 4 `arithmetic_mul`,
    /// 4 `modular_red`.
    pub fn jacobian_to_affine_blocking(
        &mut self,
        modulus: &[u8],
        point: &EccProjectivePoint,
        result: &mut EccPoint,
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let modulus_size = modulus.len();
        if point.size != modulus_size || result.size != modulus_size {
            return Err(Error::InvalidSize);
        }

        // Scratch buffers sized for the largest supported curve (640-bit = 80 bytes;
        // arithmetic_mul produces 2* output, hence 160).
        let mut z_inv = [0u8; MAX_ECC_BYTES];
        let mut z_inv_sq = [0u8; MAX_ECC_BYTES];
        let mut z_inv_cube = [0u8; MAX_ECC_BYTES];
        let mut wide = [0u8; MAX_ECC_WIDE_BYTES];

        let m = modulus_size;
        let w = 2 * m;

        // Z^-1 mod p
        self.modular_inv_blocking_inner(&point.z[..m], modulus, &mut z_inv[..m])?;

        // Z^-2 = Z^-1 * Z^-1 mod p
        self.arithmetic_mul_blocking_inner(&z_inv[..m], &z_inv[..m], &mut wide[..w])?;
        self.modular_red_blocking_inner(&wide[..w], modulus, &mut z_inv_sq[..m])?;

        // x_affine = X * Z^-2 mod p
        self.arithmetic_mul_blocking_inner(&point.x[..m], &z_inv_sq[..m], &mut wide[..w])?;
        self.modular_red_blocking_inner(&wide[..w], modulus, &mut result.x[..m])?;

        // Z^-3 = Z^-2 * Z^-1 mod p
        self.arithmetic_mul_blocking_inner(&z_inv_sq[..m], &z_inv[..m], &mut wide[..w])?;
        self.modular_red_blocking_inner(&wide[..w], modulus, &mut z_inv_cube[..m])?;

        // y_affine = Y * Z^-3 mod p
        self.arithmetic_mul_blocking_inner(&point.y[..m], &z_inv_cube[..m], &mut wide[..w])?;
        self.modular_red_blocking_inner(&wide[..w], modulus, &mut result.y[..m])?;

        Ok(())
    }
}

// ============================================================================
// Public Async API
// ============================================================================

impl<'d, T: Instance> Pka<'d, T, Async> {
    /// Verify an ECDSA signature.
    ///
    /// # Arguments
    /// * `curve` -- Curve parameters.
    /// * `public_key` -- Public key `(Qx, Qy)`.
    /// * `signature` -- Signature `(r, s)`.
    /// * `message_hash` -- Hash of the message being verified.
    ///
    /// # Returns
    /// `Ok(true)` if the signature is valid, `Ok(false)` if invalid.
    pub async fn ecdsa_verify(
        &mut self,
        curve: &EcdsaCurveParams,
        public_key: &EcdsaPublicKey<'_>,
        signature: &EcdsaSignature<'_>,
        message_hash: &[u8],
    ) -> Result<bool, Error> {
        let _op = self.operation()?;
        self.prepare_ecdsa_verify(curve, public_key, signature, message_hash)?;
        self.start_and_wait_async().await?;
        self.read_ecdsa_verify()
    }

    /// Generate an ECDSA signature.
    ///
    /// The nonce is drawn from `rng`, uniformly in `1..n` by rejection sampling, and
    /// never leaves the driver. See [`Pka::ecdsa_sign_blocking`].
    pub async fn ecdsa_sign<RM: Mode>(
        &mut self,
        curve: &EcdsaCurveParams,
        private_key: &[u8],
        message_hash: &[u8],
        rng: &mut crate::rng::Rng<'_, RM>,
        signature_r: &mut [u8],
        signature_s: &mut [u8],
    ) -> Result<(), Error> {
        let mut k = [0u8; MAX_ORDER_SIZE];
        let k = &mut k[..curve.order.len()];
        let mut result = Err(Error::OperationError);
        for _ in 0..SIGN_ATTEMPTS {
            random_nonce(curve, rng, k);
            result = self
                .ecdsa_sign_with_nonce(curve, private_key, k, message_hash, signature_r, signature_s)
                .await;
            // A zero signature component, which another nonce fixes.
            if !matches!(result, Err(Error::OperationError)) {
                break;
            }
        }
        zeroize(k);
        result
    }

    /// Generate an ECDSA signature with a caller-supplied nonce.
    ///
    /// Prefer [`Self::ecdsa_sign`], which draws the nonce itself. See
    /// [`Pka::ecdsa_sign_with_nonce_blocking`] for the requirements on `k`.
    pub async fn ecdsa_sign_with_nonce(
        &mut self,
        curve: &EcdsaCurveParams,
        private_key: &[u8],
        k: &[u8],
        message_hash: &[u8],
        signature_r: &mut [u8],
        signature_s: &mut [u8],
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let order_size = curve.order.len();
        self.prepare_ecdsa_sign(curve, private_key, k, message_hash, signature_r, signature_s)?;
        self.start_and_wait_async().await?;
        self.read_ecdsa_sign(order_size, signature_r, signature_s)
    }

    /// Perform ECC scalar multiplication: `result = k * P`.
    ///
    /// This is the core operation for ECDH key agreement:
    /// - To generate a public key: `public = private_key * G` (generator point).
    /// - To compute a shared secret: `shared = my_private * peer_public`.
    ///
    /// # Arguments
    /// * `curve` -- Curve parameters.
    /// * `k` -- Scalar multiplier.
    /// * `point_x`, `point_y` -- Input point coordinates.
    /// * `result` -- Output point (must be initialized with the correct size).
    pub async fn ecc_mul(
        &mut self,
        curve: &EcdsaCurveParams,
        k: &[u8],
        point_x: &[u8],
        point_y: &[u8],
        result: &mut EccPoint,
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let modulus_size = curve.p_modulus.len();
        self.prepare_ecc_mul(curve, k, point_x, point_y, result.size)?;
        self.start_and_wait_async().await?;
        self.read_ecc_mul(modulus_size, result)
    }

    /// Check if a point is on the curve.
    ///
    /// Call this to validate any externally-provided public key before using
    /// it in cryptographic operations.
    pub async fn point_check(
        &mut self,
        curve: &EcdsaCurveParams,
        point_x: &[u8],
        point_y: &[u8],
    ) -> Result<bool, Error> {
        let _op = self.operation()?;
        #[cfg_attr(pka_v1c, allow(unused_mut))]
        let mut r2 = [0u32; MAX_ECC_BYTES / 4];
        let words = curve.p_modulus.len().div_ceil(4);
        #[cfg(not(pka_v1c))]
        self.montgomery_param_inner(curve.p_modulus, &mut r2[..words]).await?;
        self.prepare_point_check(curve, point_x, point_y, &r2[..words])?;
        self.start_and_wait_async().await?;
        self.read_point_check()
    }

    /// Perform modular exponentiation: `result = base^exp mod n`.
    ///
    /// This is the core RSA operation:
    /// - Encryption: `ciphertext = plaintext^e mod n`
    /// - Decryption: `plaintext = ciphertext^d mod n`
    /// - Signing: `signature = hash^d mod n`
    /// - Verification: `hash = signature^e mod n`
    ///
    /// # Arguments
    /// * `base` -- Base value (plaintext/ciphertext).
    /// * `exponent` -- Exponent (`e` for encrypt/verify, `d` for decrypt/sign).
    /// * `modulus` -- RSA modulus `n`.
    /// * `result` -- Output buffer (must be at least the size of `modulus`).
    pub async fn modular_exp(
        &mut self,
        base: &[u8],
        exponent: &[u8],
        modulus: &[u8],
        result: &mut [u8],
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let mod_size = modulus.len();
        self.prepare_modular_exp(base, exponent, modulus, result.len())?;
        self.start_and_wait_async().await?;
        self.read_modular_exp(mod_size, result)
    }

    /// Perform RSA CRT exponentiation for fast decryption.
    ///
    /// Uses the Chinese Remainder Theorem for ~4x faster RSA private-key
    /// operations than [`modular_exp`](Self::modular_exp).
    ///
    /// # Arguments
    /// * `ciphertext` -- Encrypted data.
    /// * `params` -- CRT parameters (`p`, `q`, `dp`, `dq`, `qinv`).
    /// * `result` -- Output buffer.
    pub async fn rsa_crt_exp(
        &mut self,
        ciphertext: &[u8],
        params: &RsaCrtParams<'_>,
        result: &mut [u8],
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let mod_size = params.prime_p.len() + params.prime_q.len();
        self.prepare_rsa_crt_exp(ciphertext, params, result.len())?;
        self.start_and_wait_async().await?;
        self.read_rsa_crt_exp(mod_size, result)
    }

    /// Compute modular inverse: result = a^(-1) mod n.
    pub async fn modular_inv(&mut self, a: &[u8], modulus: &[u8], result: &mut [u8]) -> Result<(), Error> {
        let _op = self.operation()?;
        self.modular_inv_inner(a, modulus, result).await
    }

    /// [`Self::modular_inv`], inside an operation already started.
    async fn modular_inv_inner(&mut self, a: &[u8], modulus: &[u8], result: &mut [u8]) -> Result<(), Error> {
        let size = modulus.len();
        self.prepare_modular_inv(a, modulus, result.len())?;
        self.start_and_wait_async().await?;
        self.read_modular_inv(size, result)
    }

    /// Compute modular addition: result = (a + b) mod n.
    pub async fn modular_add(&mut self, a: &[u8], b: &[u8], modulus: &[u8], result: &mut [u8]) -> Result<(), Error> {
        let _op = self.operation()?;
        self.prepare_arithmetic_op(PkaMode::ModularAdd, a, b, Some(modulus))?;
        self.start_and_wait_async().await?;
        self.read_arithmetic_op(PkaMode::ModularAdd, a.len(), result)
    }

    /// Compute modular subtraction: result = (a - b) mod n.
    pub async fn modular_sub(&mut self, a: &[u8], b: &[u8], modulus: &[u8], result: &mut [u8]) -> Result<(), Error> {
        let _op = self.operation()?;
        self.prepare_arithmetic_op(PkaMode::ModularSub, a, b, Some(modulus))?;
        self.start_and_wait_async().await?;
        self.read_arithmetic_op(PkaMode::ModularSub, a.len(), result)
    }

    /// Compute arithmetic multiplication: result = a * b.
    pub async fn arithmetic_mul(&mut self, a: &[u8], b: &[u8], result: &mut [u8]) -> Result<(), Error> {
        let _op = self.operation()?;
        self.arithmetic_mul_inner(a, b, result).await
    }

    /// [`Self::arithmetic_mul`], inside an operation already started.
    async fn arithmetic_mul_inner(&mut self, a: &[u8], b: &[u8], result: &mut [u8]) -> Result<(), Error> {
        self.prepare_arithmetic_op(PkaMode::ArithmeticMul, a, b, None)?;
        self.start_and_wait_async().await?;
        self.read_arithmetic_op(PkaMode::ArithmeticMul, a.len(), result)
    }

    /// Compute the Montgomery parameter `R^2 mod n`.
    ///
    /// Required for fast modular exponentiation and other Montgomery-form
    /// operations. The result should be stored and reused for multiple
    /// operations against the same modulus.
    ///
    /// # Arguments
    /// * `modulus` -- The modulus `n`.
    /// * `result` -- Output buffer for `R^2 mod n` (must be at least
    ///   `ceil(modulus.len() / 4)` `u32` words).
    pub async fn montgomery_param(&mut self, modulus: &[u8], result: &mut [u32]) -> Result<(), Error> {
        let _op = self.operation()?;
        self.montgomery_param_inner(modulus, result).await
    }

    /// [`Self::montgomery_param`], inside an operation already started.
    async fn montgomery_param_inner(&mut self, modulus: &[u8], result: &mut [u32]) -> Result<(), Error> {
        let word_count = modulus.len().div_ceil(4);
        self.prepare_montgomery_param(modulus, result.len())?;
        self.start_and_wait_async().await?;
        self.read_montgomery_param(word_count, result)
    }

    /// Perform modular exponentiation with pre-computed Montgomery parameter
    /// (fast mode).
    ///
    /// Faster than [`modular_exp`](Self::modular_exp) when the Montgomery
    /// parameter has already been computed (via
    /// [`montgomery_param`](Self::montgomery_param)).
    ///
    /// # Arguments
    /// * `base` -- Base value.
    /// * `exponent` -- Exponent.
    /// * `modulus` -- Modulus `n`.
    /// * `montgomery_param` -- Pre-computed Montgomery parameter `R^2 mod n`.
    /// * `result` -- Output buffer (must be at least the size of `modulus`).
    pub async fn modular_exp_fast(
        &mut self,
        base: &[u8],
        exponent: &[u8],
        modulus: &[u8],
        montgomery_param: &[u32],
        result: &mut [u8],
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let mod_size = modulus.len();
        self.prepare_modular_exp_fast(base, exponent, modulus, montgomery_param, result.len())?;
        self.start_and_wait_async().await?;
        self.read_modular_exp_fast(mod_size, result)
    }

    /// Perform modular exponentiation with side-channel protection.
    ///
    /// Provides constant-time execution to protect against timing and power
    /// analysis attacks. Requires `phi(n)` as input.
    ///
    /// # Arguments
    /// * `params` -- Protected-mode parameters including `phi(n)`.
    /// * `result` -- Output buffer (must be at least the size of `params.modulus`).
    #[cfg(not(pka_v1c))]
    pub async fn modular_exp_protect(
        &mut self,
        params: &ModExpProtectParams<'_>,
        result: &mut [u8],
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let mod_size = params.modulus.len();
        self.prepare_modular_exp_protect(params, result.len())?;
        self.start_and_wait_async().await?;
        self.read_modular_exp_protect(mod_size, result)
    }

    /// Perform Montgomery multiplication: `result = (a * b * R^-1) mod n`.
    ///
    /// Useful for chaining operations in Montgomery form.
    pub async fn montgomery_mul(&mut self, a: &[u8], b: &[u8], modulus: &[u8], result: &mut [u8]) -> Result<(), Error> {
        let _op = self.operation()?;
        self.prepare_arithmetic_op(PkaMode::MontgomeryMul, a, b, Some(modulus))?;
        self.start_and_wait_async().await?;
        self.read_arithmetic_op(PkaMode::MontgomeryMul, a.len(), result)
    }

    /// Compute arithmetic addition: `result = a + b`.
    ///
    /// Note: the result may be one word larger than the inputs if there is overflow.
    pub async fn arithmetic_add(&mut self, a: &[u8], b: &[u8], result: &mut [u8]) -> Result<(), Error> {
        let _op = self.operation()?;
        let size = a.len();
        self.prepare_arithmetic_add(a, b, result.len())?;
        self.start_and_wait_async().await?;
        self.read_arithmetic_add(size, result)
    }

    /// Compute arithmetic subtraction: `result = a - b`.
    ///
    /// Note: if `a < b`, the result is the two's complement.
    pub async fn arithmetic_sub(&mut self, a: &[u8], b: &[u8], result: &mut [u8]) -> Result<(), Error> {
        let _op = self.operation()?;
        let size = a.len();
        self.prepare_arithmetic_sub(a, b, result.len())?;
        self.start_and_wait_async().await?;
        self.read_arithmetic_sub(size, result)
    }

    /// Compare two big integers.
    ///
    /// Returns whether `a < b`, `a == b`, or `a > b`.
    pub async fn comparison(&mut self, a: &[u8], b: &[u8]) -> Result<ComparisonResult, Error> {
        let _op = self.operation()?;
        self.prepare_comparison(a, b)?;
        self.start_and_wait_async().await?;
        self.read_comparison()
    }

    /// Compute modular reduction: result = a mod n.
    pub async fn modular_red(&mut self, a: &[u8], modulus: &[u8], result: &mut [u8]) -> Result<(), Error> {
        let _op = self.operation()?;
        self.modular_red_inner(a, modulus, result).await
    }

    /// [`Self::modular_red`], inside an operation already started.
    async fn modular_red_inner(&mut self, a: &[u8], modulus: &[u8], result: &mut [u8]) -> Result<(), Error> {
        let mod_size = modulus.len();
        self.prepare_modular_red(a, modulus, result.len())?;
        self.start_and_wait_async().await?;
        self.read_modular_red(mod_size, result)
    }

    /// ECC complete point addition in projective coordinates: `R = P + Q`.
    ///
    /// Handles all edge cases (point at infinity, point doubling, etc.).
    ///
    /// # Output representation
    /// The result is in **Jacobian** projective coordinates, where the affine
    /// point is recovered as `x = X / Z^2 mod p`, `y = Y / Z^3 mod p`. To convert
    /// the result to affine, call [`jacobian_to_affine`](Self::jacobian_to_affine) --
    /// **not** [`projective_to_affine`](Self::projective_to_affine), which uses
    /// the standard-projective formula and will return wrong values.
    ///
    /// # Arguments
    /// * `curve` -- Curve parameters.
    /// * `p` -- First point in projective coordinates.
    /// * `q` -- Second point in projective coordinates.
    /// * `result` -- Output point in Jacobian projective coordinates.
    #[cfg(not(pka_v1c))]
    pub async fn ecc_complete_add(
        &mut self,
        curve: &EcdsaCurveParams,
        p: &EccProjectivePoint,
        q: &EccProjectivePoint,
        result: &mut EccProjectivePoint,
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let modulus_size = curve.p_modulus.len();
        self.prepare_ecc_complete_add(curve, p, q, result.size)?;
        self.start_and_wait_async().await?;
        self.read_ecc_complete_add(modulus_size, result)
    }

    /// ECC double base ladder: `result = k*P + m*Q` (side-channel resistant).
    ///
    /// Computes the linear combination of two points using the double base
    /// ladder algorithm, which provides side-channel resistance.
    ///
    /// # Arguments
    /// * `curve` -- Curve parameters.
    /// * `k` -- Scalar for point `P`.
    /// * `p` -- First point in projective coordinates.
    /// * `m` -- Scalar for point `Q`.
    /// * `q` -- Second point in projective coordinates.
    /// * `result` -- Output point in affine coordinates.
    #[cfg(not(pka_v1c))]
    pub async fn double_base_ladder(
        &mut self,
        curve: &EcdsaCurveParams,
        k: &[u8],
        p: &EccProjectivePoint,
        m: &[u8],
        q: &EccProjectivePoint,
        result: &mut EccPoint,
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let modulus_size = curve.p_modulus.len();
        self.prepare_double_base_ladder(curve, k, p, m, q, result.size)?;
        self.start_and_wait_async().await?;
        self.read_double_base_ladder(modulus_size, result)
    }

    /// Convert a point from projective to affine coordinates.
    ///
    /// # Arguments
    /// * `modulus` -- The curve modulus `p`.
    /// * `montgomery_param` -- Pre-computed Montgomery parameter `R^2 mod p`.
    /// * `point` -- Point in projective coordinates.
    /// * `result` -- Output point in affine coordinates.
    #[cfg(not(pka_v1c))]
    pub async fn projective_to_affine(
        &mut self,
        modulus: &[u8],
        montgomery_param: &[u32],
        point: &EccProjectivePoint,
        result: &mut EccPoint,
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let modulus_size = modulus.len();
        self.prepare_projective_to_affine(modulus, montgomery_param, point, result.size)?;
        self.start_and_wait_async().await?;
        self.read_projective_to_affine(modulus_size, result)
    }

    /// Convert a Jacobian projective point `(X, Y, Z)` to affine `(x, y)`,
    /// computing `x = X * Z^-2 mod p` and `y = Y * Z^-3 mod p`.
    ///
    /// This is the correct normalization for the output of
    /// [`ecc_complete_add`](Self::ecc_complete_add), which produces points in
    /// **Jacobian** projective form. Do not use
    /// [`projective_to_affine`](Self::projective_to_affine) for that purpose --
    /// it implements the **standard** projective formula `x = X/Z, y = Y/Z`,
    /// which gives incorrect results for Jacobian input.
    ///
    /// Implemented as a chain of 9 PKA ops: 1 `modular_inv`, 4 `arithmetic_mul`,
    /// 4 `modular_red`.
    pub async fn jacobian_to_affine(
        &mut self,
        modulus: &[u8],
        point: &EccProjectivePoint,
        result: &mut EccPoint,
    ) -> Result<(), Error> {
        let _op = self.operation()?;
        let modulus_size = modulus.len();
        if point.size != modulus_size || result.size != modulus_size {
            return Err(Error::InvalidSize);
        }

        // Scratch buffers sized for the largest supported curve (640-bit = 80 bytes;
        // arithmetic_mul produces 2* output, hence 160).
        let mut z_inv = [0u8; MAX_ECC_BYTES];
        let mut z_inv_sq = [0u8; MAX_ECC_BYTES];
        let mut z_inv_cube = [0u8; MAX_ECC_BYTES];
        let mut wide = [0u8; MAX_ECC_WIDE_BYTES];

        let m = modulus_size;
        let w = 2 * m;

        // Z^-1 mod p
        self.modular_inv_inner(&point.z[..m], modulus, &mut z_inv[..m]).await?;

        // Z^-2 = Z^-1 * Z^-1 mod p
        self.arithmetic_mul_inner(&z_inv[..m], &z_inv[..m], &mut wide[..w])
            .await?;
        self.modular_red_inner(&wide[..w], modulus, &mut z_inv_sq[..m]).await?;

        // x_affine = X * Z^-2 mod p
        self.arithmetic_mul_inner(&point.x[..m], &z_inv_sq[..m], &mut wide[..w])
            .await?;
        self.modular_red_inner(&wide[..w], modulus, &mut result.x[..m]).await?;

        // Z^-3 = Z^-2 * Z^-1 mod p
        self.arithmetic_mul_inner(&z_inv_sq[..m], &z_inv[..m], &mut wide[..w])
            .await?;
        self.modular_red_inner(&wide[..w], modulus, &mut z_inv_cube[..m])
            .await?;

        // y_affine = Y * Z^-3 mod p
        self.arithmetic_mul_inner(&point.y[..m], &z_inv_cube[..m], &mut wide[..w])
            .await?;
        self.modular_red_inner(&wide[..w], modulus, &mut result.y[..m]).await?;

        Ok(())
    }
}

impl<'d, T: Instance, M: Mode> crate::suspend::SealedSuspendablePeripheral for Pka<'d, T, M> {
    type InternalState = Peri<'d, T>;

    fn suspend(self) -> Self::InternalState {
        unsafe { self._peripheral.clone_unchecked() }
    }

    fn resume(state: Self::InternalState) -> Self {
        Self::new_inner(state)
    }
}

impl<'d, T: Instance, M: Mode> Drop for Pka<'d, T, M> {
    fn drop(&mut self) {
        rcc::disable_no_refcount::<T>();
    }
}

/// An operation in progress: see [`Pka::operation`].
struct Operation<T: Instance> {
    _wake_guard: WakeGuard,
    _marker: PhantomData<T>,
}

impl<T: Instance> Drop for Operation<T> {
    fn drop(&mut self) {
        T::regs().cr().modify(|w| w.set_en(false));
    }
}

// ============================================================================
// Instance Traits
// ============================================================================

trait SealedInstance {
    fn regs() -> pac::pka::Pka;
}

/// PKA instance trait.
#[allow(private_bounds)]
pub trait Instance: SealedInstance + PeripheralType + crate::rcc::RccPeripheral + 'static + Send {
    /// Interrupt for this PKA instance.
    type Interrupt: interrupt::typelevel::Interrupt;
}

foreach_interrupt!(
    ($inst:ident, pka, PKA, GLOBAL, $irq:ident) => {
        impl Instance for peripherals::$inst {
            type Interrupt = crate::interrupt::typelevel::$irq;
        }

        impl SealedInstance for peripherals::$inst {
            fn regs() -> crate::pac::pka::Pka {
                crate::pac::$inst
            }
        }
    };
);
