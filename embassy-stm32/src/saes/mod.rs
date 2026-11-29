//! Secure Advanced Encryption Standard (SAES) hardware accelerator
//!
//! SAES provides the same cipher modes as AES but with enhanced security features
//! for key management and protection. It's particularly useful in secure boot scenarios
//! and applications requiring hardware root of trust.
//!
//! # Key Differences from AES
//!
//! | Feature          | AES           | SAES                               |
//! |------------------|---------------|------------------------------------|
//! | Key Sources      | Software only | Software + Hardware (DHUK, BHK)    |
//! | Key Protection   | Basic         | KEYPROT + isolation                |
//! | Key Sharing      | No            | Yes (with AES, other peripherals)  |
//! | Key Wrapping     | No            | Yes (wrapped/encrypted keys)       |
//! | Security Context | Standard      | Enhanced/Secure                    |
//!
//! # Hardware Key Sources
//!
//! - **DHUK** (Derived Hardware Unique Key): Device-unique key derived from UID
//! - **BHK** (Boot Hardware Key): Key loaded during secure boot
//! - **XOR**: XOR combination of DHUK and BHK
//!
//! These keys are never exposed to software and remain in secure hardware.
//!
//! # Examples
//!
//! ## Using Software Keys (Same as AES)
//!
//! ```no_run
//! use embassy_stm32::saes::{Saes, AesGcm, Direction};
//!
//! let key = [0u8; 16];
//! let iv = [0u8; 12];
//! let cipher = AesGcm::new(&key, &iv);
//!
//! let mut saes = Saes::new_blocking(p.SAES, Irqs);
//! let mut ctx = saes.start(&cipher, Direction::Encrypt);
//! // ... same as AES
//! ```
//!
//! ## Using Hardware-Derived Keys
//!
//! ```no_run
//! use embassy_stm32::saes::{Saes, AesGcm, Direction, HardwareKeySource};
//!
//! let iv = [0u8; 12];
//! let cipher = AesGcm::new(&[], &iv); // No software key needed
//!
//! let mut saes = Saes::new_blocking(p.SAES, Irqs);
//!
//! // Use device-unique hardware key
//! let mut ctx = saes.start_with_hw_key(
//!     HardwareKeySource::DHUK,
//!     &cipher,
//!     Direction::Encrypt
//! );
//!
//! // Hardware key is used automatically - never exposed to software
//! saes.payload_blocking(&mut ctx, &plaintext, &mut ciphertext, true);
//! saes.finish_blocking(ctx);
//! ```
//!
//! ## Key Sharing Between Peripherals
//!
//! ```no_run
//! use embassy_stm32::saes::{Saes, KeyShareTarget};
//!
//! // After unwrapping a key with SAES, share it with AES peripheral
//! saes.share_key_with(KeyShareTarget::AES);
//! // Now AES peripheral can use the unwrapped key
//! ```
//!
//! # Security Features
//!
//! - **Key Protection**: KEYPROT flag prevents key readback
//! - **Hardware Keys**: Never exposed to software, immune to memory dumps
//! - **Key Wrapping**: Import encrypted keys securely
//! - **Peripheral Isolation**: Keys can be shared without software access
//!
//! # Hardware revisions
//!
//! - **`saes_v1a`** (STM32H5, WBA5x/WBA6x, C5): ECB, CBC, CTR, GCM, GMAC and CCM.
//! - **`saes_v1b`** (STM32U3, U5): ECB and CBC only. CTR is accepted by the
//!   hardware but behaves as ECB, and the authenticated modes do not exist, so
//!   [`start`](Saes::start) panics if given anything else.
//! - **`saes_n6`** (STM32N6).
//!
//! # RNG dependency
//!
//! The SAES fetches random numbers from the RNG for its countermeasures every
//! time it is reset or its key size changes, and never leaves its busy state if
//! the RNG is not running: create an [`Rng`](crate::rng::Rng) before the
//! [`Saes`] and keep it alive. On STM32WBA6 and C5 the constructors take it as
//! a parameter.
//!
//! On STM32U5 the SAES also runs off a kernel clock of its own, the SHSI
//! oscillator, which the driver turns on. Stop mode turns it off again, so a
//! `Saes` must not be used across a stop.
//!
//! # `embassy-crypto`
//!
//! With the `embassy-crypto-saes` feature, the SAES serves the
//! `embassy-crypto-aes*` operations instead of the AES peripheral. See
//! [`aes`](crate::aes).
//!
//! # See Also
//!
//! - [`aes`](crate::aes) - Standard AES implementation
//! - [`pka`](crate::pka) - Public Key Accelerator

use core::marker::PhantomData;

use embassy_hal_internal::{Peri, PeripheralType};
use embassy_sync::waitqueue::AtomicWaker;

// The cipher-mode types are shared with `aes` and live in `crate::crypto`.
pub use crate::crypto::{
    AesCbc, AesCcm, AesCtr, AesEcb, AesGcm, AesGmac, Cipher, CipherAuthenticated, CipherSized, Context, Direction,
    Error, IVSized, KeySize,
};
use crate::dma::ChannelAndRequest;
use crate::interrupt::typelevel::Interrupt;
use crate::mode::{Async, Blocking, Mode};
use crate::{interrupt, pac, peripherals, rcc};

static SAES_WAKER: AtomicWaker = AtomicWaker::new();

#[inline]
fn set_chmod(p: pac::saes::Saes, bits: u8) {
    p.cr().modify(|w| {
        #[cfg(not(saes_n6))]
        w.set_chmod(pac::saes::vals::Chmod::from_bits(bits));
        #[cfg(saes_n6)]
        {
            w.set_chmod(bits & 0x3);
            w.set_chmod_1((bits >> 2) & 1 != 0);
        }
    });
}

#[inline]
fn set_mode(p: pac::saes::Saes, mode: u8) {
    p.cr().modify(|w| {
        #[cfg(not(saes_n6))]
        w.set_mode(pac::saes::vals::Mode::from_bits(mode));
        #[cfg(saes_n6)]
        w.set_mode(mode);
    });
}

#[inline]
fn set_datatype(p: pac::saes::Saes, datatype: u8) {
    p.cr().modify(|w| {
        #[cfg(not(saes_n6))]
        w.set_datatype(pac::saes::vals::Datatype::from_bits(datatype));
        #[cfg(saes_n6)]
        w.set_datatype(datatype);
    });
}

#[inline]
fn set_keysize(p: pac::saes::Saes, keysize: KeySize) {
    p.cr().modify(|w| {
        #[cfg(not(saes_n6))]
        {
            let val = match keysize {
                KeySize::Bits128 => pac::saes::vals::Keysize::Bits128,
                KeySize::Bits256 => pac::saes::vals::Keysize::Bits256,
            };
            w.set_keysize(val);
        }
        #[cfg(saes_n6)]
        w.set_keysize(keysize == KeySize::Bits256);
    });
}

#[inline]
fn set_kmod(p: pac::saes::Saes, key_mode: KeyMode) {
    p.cr().modify(|w| {
        #[cfg(not(saes_n6))]
        w.set_kmod(pac::saes::vals::Kmod::from_bits(key_mode as u8));
        #[cfg(saes_n6)]
        w.set_kmod(key_mode as u8);
    });
}

/// Select a GCM/CCM phase. `saes_v1b` has no such phases.
#[cfg(not(saes_v1b))]
#[inline]
fn set_gcmph(p: pac::saes::Saes, phase: u8) {
    p.cr().modify(|w| {
        #[cfg(not(saes_n6))]
        w.set_gcmph(pac::saes::vals::Gcmph::from_bits(phase));
        #[cfg(saes_n6)]
        w.set_gcmph(phase);
    });
}

#[inline]
fn set_keysel(p: pac::saes::Saes, hw_key_src: HardwareKeySource) {
    p.cr().modify(|w| {
        #[cfg(not(saes_n6))]
        w.set_keysel(pac::saes::vals::Keysel::from_bits(hw_key_src as u8));
        #[cfg(saes_n6)]
        w.set_keysel(hw_key_src as u8);
    });
}

#[inline]
fn set_kshareid(p: pac::saes::Saes, target: KeyShareTarget) {
    p.cr().modify(|w| {
        #[cfg(not(saes_n6))]
        w.set_kshareid(pac::saes::vals::Kshareid::from_bits(target as u8));
        #[cfg(saes_n6)]
        w.set_kshareid(target as u8);
    });
}

/// Clear every interrupt flag.
#[inline]
fn clear_flags(p: pac::saes::Saes) {
    p.icr().write(|w| w.0 = 0xFFFF_FFFF);
}

/// Wait for the computation-complete flag, then clear it.
///
/// The flag lives in `ISR`, not `SR` as on the AES. `BUSY` is not a completion
/// signal: it also clears after the random number fetches and key transfers.
#[inline]
fn wait_ccf_blocking(p: pac::saes::Saes) {
    while !p.isr().read().ccf() {}
    clear_flags(p);
}

/// Wait for the random number fetch that follows a reset or a key size change.
///
/// The fetch never completes without the RNG running; see the module docs.
fn wait_ready(p: pac::saes::Saes) {
    // Some parts (seen on STM32U5A5) come out of the peripheral reset with the
    // software reset asserted, and stay busy until it is released.
    if p.cr().read().iprst() {
        p.cr().modify(|w| w.set_iprst(false));
    }
    while p.sr().read().busy() {}
    assert!(!p.isr().read().rngeif(), "SAES: RNG error during initialization");
}

/// Enable the peripheral, with its clocks.
///
/// On STM32U5 the SAES has a kernel clock of its own, the SHSI (secure HSI)
/// oscillator that nothing else uses, and stays busy forever without it.
fn enable_and_reset<T: Instance>() {
    #[cfg(rcc_u5)]
    {
        let rcc = crate::pac::RCC;
        rcc.cr().modify(|w| w.set_shsion(true));
        while !rcc.cr().read().shsirdy() {}
    }
    rcc::enable_and_reset::<T>();
}

/// SAES interrupt handler.
pub struct InterruptHandler<T: Instance> {
    _marker: PhantomData<T>,
}

impl<T: Instance> interrupt::typelevel::Handler<T::Interrupt> for InterruptHandler<T> {
    unsafe fn on_interrupt() {
        // Wake on computation complete flag (CCF) from ISR, not on BUSY clearing.
        // BUSY also clears during init/RNG-fetch/key-transfer which must not wake tasks.
        let isr = T::regs().isr().read();
        if isr.ccf() {
            clear_flags(T::regs());
            SAES_WAKER.wake();
        }

        // Clear error flags
        if isr.rweif() {
            clear_flags(T::regs());
        }
    }
}

/// Hardware key source for SAES
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum HardwareKeySource {
    /// Derived Hardware Unique Key
    DHUK = 1,
    /// Boot Hardware Key
    BHK = 2,
    /// XOR of DHUK and BHK
    XorDhukBhk = 3,
}

/// Key mode for SAES
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum KeyMode {
    /// Normal software key mode
    Normal = 0,
    /// Wrapped key mode (encrypted key)
    WrappedKey = 1,
    /// Shared key mode (key shared between peripherals)
    SharedKey = 2,
}

/// Peripheral to share key with
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum KeyShareTarget {
    /// Share with AES peripheral
    AES = 0,
}

/// SAES driver.
pub struct Saes<'d, T: Instance, M: Mode> {
    _peripheral: Peri<'d, T>,
    _marker: PhantomData<M>,
    #[allow(dead_code)] // Reserved for future async/DMA implementation
    dma_in: M::IfAsync<ChannelAndRequest<'d>>,
    #[allow(dead_code)] // Reserved for future async/DMA implementation
    dma_out: M::IfAsync<ChannelAndRequest<'d>>,
}

impl<'d, T: Instance, M: Mode> Drop for Saes<'d, T, M> {
    fn drop(&mut self) {
        rcc::disable::<T>();
    }
}

impl<'d, T: Instance> Saes<'d, T, Blocking> {
    /// Instantiates, resets, and enables the SAES peripheral.
    pub fn new_blocking<#[cfg(any(rng_wba6, rng_v4))] 'rng, #[cfg(any(rng_wba6, rng_v4))] RM: crate::mode::Mode>(
        peripheral: Peri<'d, T>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
        #[cfg(any(rng_wba6, rng_v4))] _rng: &crate::rng::Rng<'rng, RM>, // On WBA6 and C5, SAES fetches a random seed from the RNG on every reset/enable.
    ) -> Self {
        enable_and_reset::<T>();

        // After reset, SAES sets BUSY while it fetches a random number from the internal RNG.
        // Writing CR before BUSY clears is forbidden (HAL: CRYP_FLAG_BUSY check at init).
        wait_ready(T::regs());

        let instance = Self {
            _peripheral: peripheral,
            _marker: PhantomData,
            dma_in: (),
            dma_out: (),
        };

        T::Interrupt::unpend();
        unsafe { T::Interrupt::enable() };

        instance
    }
}

impl<'d, T: Instance> crate::suspend::SealedSuspendablePeripheral for Saes<'d, T, Blocking> {
    type InternalState = Peri<'d, T>;

    fn resume(state: Self::InternalState) -> Self {
        #[cfg(rcc_u5)]
        {
            let rcc = crate::pac::RCC;
            rcc.cr().modify(|w| w.set_shsion(true));
            while !rcc.cr().read().shsirdy() {}
        }
        // Re-enable the clock without resetting: the driver saves and restores the
        // cipher state itself, so a reset here would only discard it. `enable_with_cs`
        // (unlike the `_no_refcount` variant) also re-acquires the Stop blocker, so
        // the matching `Drop` releases exactly what this acquired.
        critical_section::with(|cs| rcc::enable_with_cs::<T>(cs));
        wait_ready(T::regs());

        Self {
            _peripheral: state,
            _marker: PhantomData,
            dma_in: (),
            dma_out: (),
        }
    }

    fn suspend(self) -> Self::InternalState {
        // `self` is dropped at the end of this function; its `Drop` impl gates the
        // peripheral clock and releases the low-power Stop blocker.
        unsafe { self._peripheral.clone_unchecked() }
    }
}

impl<'d, T: Instance> Saes<'d, T, Async> {
    /// Instantiates, resets, and enables the SAES peripheral with DMA support.
    pub fn new<
        #[cfg(any(rng_wba6, rng_v4))] 'rng,
        D1: DmaIn<T>,
        D2: DmaOut<T>,
        #[cfg(any(rng_wba6, rng_v4))] RM: crate::mode::Mode,
    >(
        peripheral: Peri<'d, T>,
        dma_in: Peri<'d, D1>,
        dma_out: Peri<'d, D2>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>>
        + interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + 'd,
        #[cfg(any(rng_wba6, rng_v4))] _rng: &crate::rng::Rng<'rng, RM>, // On WBA6 and C5, SAES fetches a random seed from the RNG on every reset/enable.
    ) -> Self {
        enable_and_reset::<T>();

        // After reset, SAES sets BUSY while it fetches a random number from the internal RNG.
        // Writing CR before BUSY clears is forbidden (HAL: CRYP_FLAG_BUSY check at init).
        wait_ready(T::regs());

        let instance = Self {
            _peripheral: peripheral,
            _marker: PhantomData,
            dma_in: new_dma_nonopt!(dma_in, _irq),
            dma_out: new_dma_nonopt!(dma_out, _irq),
        };

        T::Interrupt::unpend();
        unsafe { T::Interrupt::enable() };

        instance
    }
}

impl<'d, T: Instance, M: Mode> Saes<'d, T, M> {
    /// Starts a new cipher operation with a software key.
    pub fn start<'c, C>(&mut self, cipher: &'c C, dir: Direction) -> Context<'c, C>
    where
        C: Cipher<'c> + CipherSized + IVSized,
    {
        self.start_with_key_mode(cipher, dir, KeyMode::Normal, None)
    }

    /// Starts a new cipher operation with a hardware-derived key.
    pub fn start_with_hw_key<'c, C>(
        &mut self,
        key_source: HardwareKeySource,
        cipher: &'c C,
        dir: Direction,
    ) -> Context<'c, C>
    where
        C: Cipher<'c> + CipherSized + IVSized,
    {
        self.start_with_key_mode(cipher, dir, KeyMode::Normal, Some(key_source))
    }

    /// Starts a new cipher operation with an explicit SAES key mode.
    ///
    /// This enables wrapped-key/shared-key workflows in addition to normal mode.
    /// When `hw_key` is provided, SAES selects a hardware key source.
    pub fn start_with_mode<'c, C>(
        &mut self,
        key_mode: KeyMode,
        hw_key: Option<HardwareKeySource>,
        cipher: &'c C,
        dir: Direction,
    ) -> Context<'c, C>
    where
        C: Cipher<'c> + CipherSized + IVSized,
    {
        self.start_with_key_mode(cipher, dir, key_mode, hw_key)
    }

    /// Starts a new cipher operation in wrapped-key mode.
    pub fn start_wrapped_key<'c, C>(&mut self, cipher: &'c C, dir: Direction) -> Context<'c, C>
    where
        C: Cipher<'c> + CipherSized + IVSized,
    {
        self.start_with_key_mode(cipher, dir, KeyMode::WrappedKey, None)
    }

    /// Starts a new cipher operation in shared-key mode.
    pub fn start_shared_key<'c, C>(&mut self, cipher: &'c C, dir: Direction) -> Context<'c, C>
    where
        C: Cipher<'c> + CipherSized + IVSized,
    {
        self.start_with_key_mode(cipher, dir, KeyMode::SharedKey, None)
    }

    /// Internal start method with full control over key mode.
    fn start_with_key_mode<'c, C>(
        &mut self,
        cipher: &'c C,
        dir: Direction,
        key_mode: KeyMode,
        hw_key: Option<HardwareKeySource>,
    ) -> Context<'c, C>
    where
        C: Cipher<'c> + CipherSized + IVSized,
    {
        let p = T::regs();

        let is_gcm_ccm = cipher.uses_gcm_phases();
        #[cfg(saes_v1b)]
        assert!(cipher.chmod_bits() < 2, "this SAES only does ECB and CBC");

        // Disable the peripheral, then wait for BUSY to clear before touching CR.
        // The HAL checks BUSY before every CR write (SetConfig, Encrypt, Decrypt).
        p.cr().modify(|w| w.set_en(false));
        while p.sr().read().busy() {}

        // Software reset (IPRST): clears KEYVALID and all internal key state.
        // Without this, KEYVALID from a previous 128-bit operation stays set when
        // switching to 256-bit, causing the KEYVALID wait to exit before all 8 key
        // registers are written (producing silent wrong-key encryption).
        // Mirrors HAL_CRYP_DeInit(): SET_BIT(CR, IPRST) then CLEAR_BIT(CR, IPRST).
        p.cr().modify(|w| w.set_iprst(true));
        p.cr().modify(|w| w.set_iprst(false));

        // Clear all pending flags — in particular KEIF, which if left set will permanently
        // block KEYVALID from being asserted, making the key load silently fail.
        clear_flags(p);

        // Configure data type based on cipher mode (NO_SWAP, BYTE_SWAP, or BIT_SWAP)
        set_datatype(p, cipher.datatype());

        // Configure key size
        let keysize = cipher.key_size();
        set_keysize(p, keysize);
        // Changing KEYSIZE may trigger a new RNG mask fetch (BUSY=1) inside SAES,
        // particularly when switching from 128-bit to 256-bit, which needs a larger mask.
        while p.sr().read().busy() {}

        // Set cipher mode using SAES-compatible method
        set_chmod(p, cipher.chmod_bits());

        // Set direction
        set_mode(p, dir as u8);

        // Set key mode
        set_kmod(p, key_mode);

        // For GCM/CCM (authenticated) modes, set GCMPH=0 (init phase) BEFORE loading the key.
        #[cfg(not(saes_v1b))]
        if is_gcm_ccm {
            set_gcmph(p, 0);
            // Like NPBLB, which the hardware keeps from one operation to the next.
            p.cr().modify(|w| w.set_npblb(0));
        }

        // Configure and load the key (after GCMPH is set).
        if let Some(hw_key_src) = hw_key {
            set_keysel(p, hw_key_src);
            p.cr().modify(|w| w.set_keyprot(true));
            // For hardware keys (non-SW), SAES fetches the key autonomously: wait for KEYVALID.
            while !p.sr().read().keyvalid() {}
        } else {
            // Load software key, then wait for KEYVALID.
            // Unlike plain AES, SAES validates the key register write sequence; KEYVALID must
            // be set before EN can be asserted (RM: "EN cannot be set as long as KEYVALID = 0").
            self.load_key(cipher.key());
            while !p.sr().read().keyvalid() {}
        }

        // For ECB/CBC decryption, perform key derivation (MODE=1) before the actual operation.
        // CTR, GCM, and CCM use the encryption key schedule in both directions - no derivation.
        let needs_key_derivation = dir == Direction::Decrypt && matches!(cipher.chmod_bits(), 0 | 1);
        if needs_key_derivation {
            set_mode(p, 1);
            p.cr().modify(|w| w.set_en(true));
            wait_ccf_blocking(p);
            // Restore decrypt mode for the actual operation
            set_mode(p, dir as u8);
        }

        // Load IV
        self.load_iv(cipher.iv());

        if is_gcm_ccm {
            // Perform init phase for GCM/CCM (hash-key H calculation, phase 0).
            // MODE is already ENCRYPTION here (set above) — correct for H = AES_ENCRYPT(K, 0).
            p.cr().modify(|w| w.set_en(true));
            wait_ccf_blocking(p);
        } else {
            // For non-GCM/CCM modes, just enable the peripheral. BUSY is not waited
            // for here: in CTR mode it stays set while the engine holds a keystream
            // block ready, and the data writes below are what it is waiting for.
            p.cr().modify(|w| w.set_en(true));
        }

        // Create context (peripheral is now enabled)
        Context {
            cipher,
            dir,
            last_block_processed: false,
            is_gcm_ccm,
            header_processed: false,
            header_len: 0,
            payload_len: 0,
            aad_buffer: [0; 16],
            aad_buffer_len: 0,
            cr: p.cr().read().0,
            iv: [p.ivr(0).read(), p.ivr(1).read(), p.ivr(2).read(), p.ivr(3).read()],
            suspr: [0; 8],
        }
    }

    /// Share the current unwrapped key with another peripheral.
    /// This must be called after a decryption operation that unwrapped a key.
    pub fn share_key_with(&mut self, target: KeyShareTarget) {
        set_kshareid(T::regs(), target);
    }

    /// Process authenticated additional data (AAD) for GCM/CCM modes.
    /// Must be called after `start` and before `payload_blocking`.
    /// Set `last` to true for the final AAD block.
    #[cfg(not(saes_v1b))]
    pub fn aad_blocking<'c, C, const TAG_SIZE: usize>(
        &mut self,
        ctx: &mut Context<'c, C>,
        aad: &[u8],
        last: bool,
    ) -> Result<(), Error>
    where
        C: Cipher<'c> + CipherAuthenticated<TAG_SIZE>,
    {
        let p = T::regs();

        if ctx.header_processed && last {
            return Ok(());
        }

        // Set GCM phase to header (phase 1), then re-enable.
        // After the init phase SAES auto-clears EN, so we must set EN=1 here.
        set_gcmph(p, 1);
        p.cr().modify(|w| w.set_en(true));

        // CCM's first header block starts with the encoded associated-data length.
        if ctx.header_len == 0 && ctx.aad_buffer_len == 0 {
            let (header, len) = ctx.cipher.ccm_aad_header();
            ctx.aad_buffer[..len].copy_from_slice(&header[..len]);
            ctx.aad_buffer_len = len;
        }

        let mut aad_remaining = aad.len();
        let mut aad_index = 0;

        // Process buffered AAD first if any
        if ctx.aad_buffer_len > 0 {
            let space_available = 16 - ctx.aad_buffer_len;
            let to_copy = core::cmp::min(space_available, aad_remaining);
            ctx.aad_buffer[ctx.aad_buffer_len..ctx.aad_buffer_len + to_copy].copy_from_slice(&aad[..to_copy]);
            ctx.aad_buffer_len += to_copy;
            aad_index += to_copy;
            aad_remaining -= to_copy;

            if ctx.aad_buffer_len == 16 {
                // No output is read in the header phase.
                self.write_block_blocking(&ctx.aad_buffer)?;
                wait_ccf_blocking(p);
                ctx.header_len += 16;
                ctx.aad_buffer_len = 0;
            }
        }

        // Process complete blocks
        while aad_remaining >= 16 {
            self.write_block_blocking(&aad[aad_index..aad_index + 16])?;
            wait_ccf_blocking(p);
            ctx.header_len += 16;
            aad_index += 16;
            aad_remaining -= 16;
        }

        // Buffer any remaining partial block
        if aad_remaining > 0 {
            ctx.aad_buffer[..aad_remaining].copy_from_slice(&aad[aad_index..aad_index + aad_remaining]);
            ctx.aad_buffer_len = aad_remaining;
        }

        // If this is the last AAD block, pad and process
        if last {
            if ctx.aad_buffer_len > 0 {
                // Pad partial block with zeros (NPBLB is payload-phase-only, not set here)
                for i in ctx.aad_buffer_len..16 {
                    ctx.aad_buffer[i] = 0;
                }
                self.write_block_blocking(&ctx.aad_buffer)?;
                wait_ccf_blocking(p);
                ctx.header_len += ctx.aad_buffer_len as u64;
                ctx.aad_buffer_len = 0;
            }
            ctx.header_processed = true;
        }

        Ok(())
    }

    /// Process payload data in blocking mode.
    ///
    /// Set `last` to true for the final block. Intermediate chunks (`last=false`)
    /// must be block-aligned (16 bytes); only the final chunk can be partial.
    pub fn payload_blocking<'c, C>(
        &mut self,
        ctx: &mut Context<'c, C>,
        input: &[u8],
        output: &mut [u8],
        last: bool,
    ) -> Result<(), Error>
    where
        C: Cipher<'c>,
    {
        let p = T::regs();
        #[cfg(saes_v1b)]
        let _ = p;

        if output.len() < input.len() {
            return Err(Error::ConfigError);
        }

        // For GCM/CCM, switch to payload phase.
        // SAES requires EN=0→1 at every GCMPH transition; without re-enabling here,
        // the GHASH state from the header phase is not properly transferred and the
        // encrypt/decrypt tags diverge (observed on SAES v1a / WBA65RI with AAD).
        #[cfg(not(saes_v1b))]
        if ctx.is_gcm_ccm {
            if !ctx.header_processed {
                ctx.header_processed = true;
            }
            set_gcmph(p, 2);
            p.cr().modify(|w| w.set_npblb(0));
            p.cr().modify(|w| w.set_en(true));
        }

        let block_size = C::BLOCK_SIZE;
        let mut processed = 0;

        // Intermediate chunks must be block-aligned (all modes).
        if !last && input.len() % block_size != 0 {
            return Err(Error::ConfigError);
        }

        let complete_blocks = input.len() / block_size;

        for _ in 0..complete_blocks {
            let block = &input[processed..processed + block_size];
            let out_block = &mut output[processed..processed + block_size];
            self.write_block_blocking(block)?;
            self.read_block_blocking(out_block)?;
            processed += block_size;
            ctx.payload_len += block_size as u64;
        }

        // Handle partial block if last
        if last && processed < input.len() {
            if C::REQUIRES_PADDING {
                return Err(Error::ConfigError);
            }

            let remaining = input.len() - processed;
            let mut partial_block = [0u8; 16];
            partial_block[..remaining].copy_from_slice(&input[processed..]);

            // NPBLB, the number of padding bytes in the last block: GCM sets it
            // for both directions, CCM only for decryption.
            #[cfg(not(saes_v1b))]
            {
                let should_set_npblb = if ctx.cipher.is_ccm_mode() {
                    ctx.dir == Direction::Decrypt
                } else {
                    ctx.is_gcm_ccm
                };
                if should_set_npblb {
                    p.cr().modify(|w| w.set_npblb((16 - remaining) as u8));
                }
            }

            self.write_block_blocking(&partial_block)?;
            self.read_block_blocking(&mut partial_block)?;

            output[processed..processed + remaining].copy_from_slice(&partial_block[..remaining]);
            ctx.payload_len += remaining as u64;
        }

        if last {
            ctx.last_block_processed = true;
        }

        Ok(())
    }

    /// Finishes the cipher operation and returns the authentication tag (for GCM/CCM).
    pub fn finish_blocking<'c, C>(&mut self, ctx: Context<'c, C>) -> Result<Option<[u8; 16]>, Error>
    where
        C: Cipher<'c>,
    {
        let p = T::regs();

        #[cfg(saes_v1b)]
        let _ = &ctx;
        #[cfg(not(saes_v1b))]
        if ctx.is_gcm_ccm {
            // SAES may set BUSY during GCM payload encryption. The PAC document states:
            // "When GCM encryption is selected, the flag must be at zero before selecting
            // the GCM final phase." The HAL (HAL_CRYPEx_AESGCM_GenerateAuthTAG) also
            // checks BUSY before setting the final phase.
            while p.sr().read().busy() {}

            // Set GCM phase to final (phase 3)
            set_gcmph(p, 3);

            if ctx.cipher.is_ccm_mode() {
                // CCM computes the tag from the state it holds: enabling starts it.
                p.cr().modify(|w| w.set_en(true));
            } else {
                // Write lengths (in bits) as final block
                let header_bits = ctx.header_len * 8;
                let payload_bits = ctx.payload_len * 8;

                let mut length_block = [0u8; 16];
                length_block[0..8].copy_from_slice(&header_bits.to_be_bytes());
                length_block[8..16].copy_from_slice(&payload_bits.to_be_bytes());

                self.write_block_blocking(&length_block)?;
            }

            // Read the authentication tag
            let mut tag = [0u8; 16];
            self.read_block_blocking(&mut tag)?;

            // Disable peripheral
            p.cr().modify(|w| w.set_en(false));

            return Ok(Some(tag));
        }

        // For non-authenticated modes, just disable
        p.cr().modify(|w| w.set_en(false));
        Ok(None)
    }

    /// Load key into SAES peripheral.
    fn load_key(&mut self, key: &[u8]) {
        let p = T::regs();

        // Keys are loaded as 32-bit words (big-endian byte order), high register first.
        // KEYR7 = key MSB (key[0..3]), KEYR0 = key LSB (key[28..31]) for 256-bit.
        // This order matches the STM32Cube HAL's CRYP_SetKey() function.
        let key_words = key.len() / 4;
        for i in 0..key_words {
            let word = u32::from_be_bytes([key[i * 4], key[i * 4 + 1], key[i * 4 + 2], key[i * 4 + 3]]);
            p.keyr(key_words - 1 - i).write_value(word); // KEYR(N-1-i): descending from MSB
        }
    }

    /// Load IV into SAES peripheral.
    fn load_iv(&mut self, iv: &[u8]) {
        if iv.is_empty() {
            return;
        }

        let p = T::regs();

        // Like the key, the IV goes in as big-endian words, high register first:
        // IVR3 = iv[0..4], IVR0 = iv[12..16] (HAL CRYP_SetIV).
        let iv_words = core::cmp::min(iv.len(), 16) / 4;
        for i in 0..iv_words {
            let word = u32::from_be_bytes([iv[i * 4], iv[i * 4 + 1], iv[i * 4 + 2], iv[i * 4 + 3]]);
            p.ivr(iv_words - 1 - i).write_value(word);
        }
    }

    /// Write a block to the SAES peripheral (blocking).
    fn write_block_blocking(&mut self, block: &[u8]) -> Result<(), Error> {
        let p = T::regs();

        // Check for write error before starting
        #[cfg(not(saes_n6))]
        if p.sr().read().wrerr() {
            return Err(Error::WriteError);
        }
        #[cfg(saes_n6)]
        if p.sr().read().wrerrf() {
            return Err(Error::WriteError);
        }

        // Write all 4 words of the block (big-endian byte order)
        for i in 0..4 {
            let word = u32::from_be_bytes([block[i * 4], block[i * 4 + 1], block[i * 4 + 2], block[i * 4 + 3]]);
            p.dinr().write_value(word);
        }

        Ok(())
    }

    /// Read a block from the SAES peripheral (blocking).
    fn read_block_blocking(&mut self, block: &mut [u8]) -> Result<(), Error> {
        let p = T::regs();

        // Wait for CCF (Computation Complete Flag) in ISR — BUSY is not a reliable completion
        // signal as it also clears during init/RNG-fetch/key-transfer.
        while !p.isr().read().ccf() {}

        // Check for read/write error flag in ISR before reading output
        if p.isr().read().rweif() {
            clear_flags(p);
            return Err(Error::ReadError);
        }

        // Read as 32-bit words and convert to big-endian byte arrays
        for i in 0..4 {
            let word = p.doutr().read();
            let bytes = word.to_be_bytes();
            block[i * 4..i * 4 + 4].copy_from_slice(&bytes);
        }

        // Clear flags after successful read
        clear_flags(p);

        Ok(())
    }
}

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
impl<'d, 'c, T: Instance, C> crate::crypto::BlockingCipherOps<'c, C> for Saes<'d, T, Blocking>
where
    C: Cipher<'c> + CipherSized + IVSized + 'c,
{
    type Context = Context<'c, C>;

    fn start(&mut self, cipher: &'c C, dir: Direction) -> Result<Self::Context, Error> {
        Ok(self.start(cipher, dir))
    }

    fn aad(&mut self, ctx: &mut Self::Context, aad: &[u8], last: bool) -> Result<(), Error>
    where
        C: CipherAuthenticated<16>,
    {
        // `saes_v1b` has no GCM/CCM phases, so this never runs there.
        #[cfg(not(saes_v1b))]
        {
            self.aad_blocking::<C, 16>(ctx, aad, last)
        }
        #[cfg(saes_v1b)]
        {
            let _ = (ctx, aad, last);
            unreachable!()
        }
    }

    fn payload(&mut self, ctx: &mut Self::Context, input: &[u8], output: &mut [u8], last: bool) -> Result<(), Error> {
        self.payload_blocking(ctx, input, output, last)
    }

    fn finish(&mut self, ctx: Self::Context) -> Result<Option<[u8; 16]>, Error> {
        self.finish_blocking(ctx)
    }
}

impl<'d, T: Instance> Saes<'d, T, Async> {
    /// Process authenticated additional data (AAD) for GCM/CCM modes (async facade).
    #[cfg(not(saes_v1b))]
    pub async fn aad<'c, C, const TAG_SIZE: usize>(
        &mut self,
        ctx: &mut Context<'c, C>,
        aad: &[u8],
        last: bool,
    ) -> Result<(), Error>
    where
        C: Cipher<'c> + CipherAuthenticated<TAG_SIZE>,
    {
        self.aad_blocking(ctx, aad, last)
    }

    /// Process payload data (async facade).
    pub async fn payload<'c, C>(
        &mut self,
        ctx: &mut Context<'c, C>,
        input: &[u8],
        output: &mut [u8],
        last: bool,
    ) -> Result<(), Error>
    where
        C: Cipher<'c>,
    {
        self.payload_blocking(ctx, input, output, last)
    }

    /// Finish cipher operation and return authentication tag for authenticated modes (async facade).
    pub async fn finish<'c, C>(&mut self, ctx: Context<'c, C>) -> Result<Option<[u8; 16]>, Error>
    where
        C: Cipher<'c>,
    {
        self.finish_blocking(ctx)
    }
}

trait SealedInstance {
    fn regs() -> pac::saes::Saes;
}

/// SAES instance trait.
#[allow(private_bounds)]
pub trait Instance: SealedInstance + PeripheralType + crate::rcc::RccPeripheral + 'static + Send {
    /// Interrupt for this SAES instance.
    type Interrupt: interrupt::typelevel::Interrupt;
}

foreach_interrupt!(
    ($inst:ident, saes, SAES, GLOBAL, $irq:ident) => {
        impl Instance for peripherals::$inst {
            type Interrupt = crate::interrupt::typelevel::$irq;
        }

        impl SealedInstance for peripherals::$inst {
            fn regs() -> crate::pac::saes::Saes {
                crate::pac::$inst
            }
        }
    };
);

dma_trait!(DmaIn, Instance);
dma_trait!(DmaOut, Instance);
