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
//! use embassy_stm32::saes::{Saes, AesCbc, Direction};
//!
//! let key = [0u8; 16];
//! let iv = [0u8; 16];
//! let cipher = AesCbc::new(&key, &iv);
//!
//! let mut saes = Saes::new_blocking(p.SAES, Irqs);
//! let mut ctx = saes.start(&cipher, Direction::Encrypt);
//! // ... same as AES
//! ```
//!
//! The SAES cannot save the state of GCM and GMAC operations, nor of
//! operations on a hardware key, so those run in one call:
//!
//! ```no_run
//! use embassy_stm32::saes::{Saes, AesGcm, Direction};
//!
//! let cipher = AesGcm::new(&key, &iv);
//! let tag = saes.run_blocking(&cipher, Direction::Encrypt, aad, &plaintext, &mut ciphertext)?;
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
//! // Use device-unique hardware key, never exposed to software
//! let tag = saes.run_with_hw_key_blocking(
//!     HardwareKeySource::DHUK,
//!     &cipher,
//!     Direction::Encrypt,
//!     &[],
//!     &plaintext,
//!     &mut ciphertext,
//! )?;
//! ```
//!
//! # Security Features
//!
//! - **Key Protection**: KEYPROT flag prevents key readback
//! - **Hardware Keys**: Never exposed to software, immune to memory dumps
//!
//! # Hardware revisions
//!
//! - **`saes_v1a`** (STM32H5, WBA5x/WBA6x, C5, G5, U3): ECB, CBC, CTR, GCM, GMAC and CCM.
//! - **`saes_v1b`** (STM32U5): ECB and CBC only. CTR is accepted by the
//!   hardware but behaves as ECB, and the authenticated modes do not exist, so
//!   [`run_blocking`](Saes::run_blocking) panics if given anything else.
//! - **`saes_n6`** (STM32N6, H7R/S).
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
//! oscillator, which the driver turns on, again after each Stop.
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
        w.set_chmod(pac::saes::vals::Chmod::from_bits(bits));
    });
}

#[inline]
fn set_mode(p: pac::saes::Saes, mode: u8) {
    p.cr().modify(|w| {
        w.set_mode(pac::saes::vals::Mode::from_bits(mode));
    });
}

#[inline]
fn set_datatype(p: pac::saes::Saes, datatype: u8) {
    p.cr().modify(|w| {
        w.set_datatype(pac::saes::vals::Datatype::from_bits(datatype));
    });
}

#[inline]
fn set_keysize(p: pac::saes::Saes, keysize: KeySize) {
    p.cr().modify(|w| {
        let val = match keysize {
            KeySize::Bits128 => pac::saes::vals::Keysize::Bits128,
            KeySize::Bits256 => pac::saes::vals::Keysize::Bits256,
        };
        w.set_keysize(val);
    });
}

/// Select a GCM/CCM phase. `saes_v1b` has no such phases.
#[cfg(not(saes_v1b))]
#[inline]
fn set_gcmph(p: pac::saes::Saes, phase: u8) {
    p.cr().modify(|w| {
        w.set_gcmph(pac::saes::vals::Gcmph::from_bits(phase));
    });
}

#[inline]
fn set_keysel(p: pac::saes::Saes, hw_key_src: HardwareKeySource) {
    p.cr().modify(|w| {
        w.set_keysel(pac::saes::vals::Keysel::from_bits(hw_key_src as u8));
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
    critical_section::with(|cs| rcc::enable_and_reset_with_cs_no_refcount::<T>(cs));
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
        rcc::disable_no_refcount::<T>();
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
        // Re-enable the clock without resetting and without taking a Stop blocker:
        // the operation context holds its own guard while work is in flight.
        critical_section::with(|cs| rcc::enable_with_cs_no_refcount::<T>(cs));
        wait_ready(T::regs());

        Self {
            _peripheral: state,
            _marker: PhantomData,
            dma_in: (),
            dma_out: (),
        }
    }

    fn suspend(self) -> Self::InternalState {
        // `self` is dropped at the end of this function; its `Drop` impl gates the clock.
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
    /// Starts a new cipher operation with a software key, and returns its context.
    ///
    /// Only for the modes whose state the SAES can save between calls (see
    /// [`Resumable`]); run the others with [`run_blocking`](Self::run_blocking).
    /// The peripheral is only set up by the first call that has data for it.
    pub fn start<'c, C>(&mut self, cipher: &'c C, dir: Direction) -> Context<'c, C>
    where
        C: Cipher<'c> + CipherSized + IVSized + Resumable,
    {
        Context::new(cipher, dir)
    }

    /// Process authenticated additional data (AAD) for CCM.
    /// Must be called after `start` and before `payload_blocking`.
    /// Set `last` to true for the final AAD block.
    #[cfg(not(saes_v1b))]
    pub fn aad_blocking<'c, C, const TAG_SIZE: usize>(
        &mut self,
        ctx: &mut Context<'c, C>,
        mut aad: &[u8],
        last: bool,
    ) -> Result<(), Error>
    where
        C: Cipher<'c> + CipherAuthenticated<TAG_SIZE>,
    {
        let p = T::regs();
        ctx.check_aad(aad)?;
        if ctx.header_processed {
            return Ok(());
        }
        if ctx.queue_aad(aad, last) {
            resume(p, ctx);
            let res = aad_blocks(p, ctx, &mut aad, last);
            suspend(p, ctx);
            res?;
        } else {
            while ctx.next_aad_block(&mut aad, last).is_some() {}
        }
        if last {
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
        let data = crate::crypto::copy_input(input, output)?;
        ctx.check_payload(data.len(), last)?;
        ctx.header_processed = true;
        if data.is_empty() {
            return Ok(());
        }
        resume(p, ctx);
        let res = payload_blocks(p, ctx, data);
        suspend(p, ctx);
        res
    }

    /// Finishes the cipher operation and returns the authentication tag (for CCM).
    pub fn finish_blocking<'c, C>(&mut self, mut ctx: Context<'c, C>) -> Result<Option<[u8; 16]>, Error>
    where
        C: Cipher<'c>,
    {
        // The other modes are done with the last payload block.
        if !ctx.cipher.uses_gcm_phases() {
            return Ok(None);
        }
        let p = T::regs();
        ctx.check_payload(0, true)?;
        resume(p, &mut ctx);
        let res = final_tag(p, &ctx);
        p.cr().modify(|w| w.set_en(false));
        res.map(Some)
    }

    /// Runs a whole operation in one call with a software key: authenticates
    /// `aad`, encrypts or decrypts `input` into `output`, and returns the tag
    /// block of the authenticated modes.
    ///
    /// Takes every mode, including GCM and GMAC, whose state the SAES cannot
    /// save between calls.
    pub fn run_blocking<'c, C>(
        &mut self,
        cipher: &'c C,
        dir: Direction,
        aad: &[u8],
        input: &[u8],
        output: &mut [u8],
    ) -> Result<Option<[u8; 16]>, Error>
    where
        C: Cipher<'c> + CipherSized + IVSized,
    {
        let data = crate::crypto::copy_input(input, output)?;
        run::<T, C>(cipher, dir, None, aad, data)
    }

    /// Runs a whole operation in one call, like [`run_blocking`](Self::run_blocking),
    /// with a hardware key instead of the cipher's. The key never reaches software.
    pub fn run_with_hw_key_blocking<'c, C>(
        &mut self,
        key: HardwareKeySource,
        cipher: &'c C,
        dir: Direction,
        aad: &[u8],
        input: &[u8],
        output: &mut [u8],
    ) -> Result<Option<[u8; 16]>, Error>
    where
        C: Cipher<'c> + CipherSized + IVSized,
    {
        let data = crate::crypto::copy_input(input, output)?;
        run::<T, C>(cipher, dir, Some(key), aad, data)
    }
}

/// Turn the SHSI back on: Stop turns it off, and the SAES of the STM32U5 runs on it.
fn enable_shsi() {
    #[cfg(rcc_u5)]
    {
        let rcc = crate::pac::RCC;
        if !rcc.cr().read().shsirdy() {
            rcc.cr().modify(|w| w.set_shsion(true));
            while !rcc.cr().read().shsirdy() {}
        }
    }
}

/// Reset the peripheral, ahead of setting it up for an operation.
fn reset(p: pac::saes::Saes) {
    enable_shsi();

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
}

/// Run the ECB/CBC decryption-key derivation (MODE = 1), then select `dir` again.
fn derive_key(p: pac::saes::Saes, dir: Direction) {
    set_mode(p, 1);
    p.cr().modify(|w| w.set_en(true));
    wait_ccf_blocking(p);
    set_mode(p, dir as u8);
}

/// Whether ECB/CBC decryption, which runs on the derived decryption key. CTR,
/// GCM, and CCM use the encryption key schedule in both directions.
fn needs_key_derivation<'c, C: Cipher<'c>>(cipher: &C, dir: Direction) -> bool {
    dir == Direction::Decrypt && matches!(cipher.chmod_bits(), 0 | 1)
}

/// Set the peripheral up for an operation from scratch, and enable it (after
/// the GCM/CCM init phase, which leaves it disabled).
fn setup<'c, C: Cipher<'c>>(p: pac::saes::Saes, cipher: &C, dir: Direction, hw_key: Option<HardwareKeySource>) {
    let is_gcm_ccm = cipher.uses_gcm_phases();
    #[cfg(saes_v1b)]
    assert!(cipher.chmod_bits() < 2, "this SAES only does ECB and CBC");

    reset(p);

    // Configure data type based on cipher mode (NO_SWAP, BYTE_SWAP, or BIT_SWAP)
    set_datatype(p, cipher.datatype());

    // Configure key size
    set_keysize(p, cipher.key_size());
    // Changing KEYSIZE may trigger a new RNG mask fetch (BUSY=1) inside SAES,
    // particularly when switching from 128-bit to 256-bit, which needs a larger mask.
    while p.sr().read().busy() {}

    set_chmod(p, cipher.chmod_bits());
    set_mode(p, dir as u8);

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
        // Unlike plain AES, SAES validates the key register write sequence; KEYVALID must
        // be set before EN can be asserted (RM: "EN cannot be set as long as KEYVALID = 0").
        load_key(p, cipher.key());
        while !p.sr().read().keyvalid() {}
    }

    if needs_key_derivation(cipher, dir) {
        derive_key(p, dir);
    }

    load_iv(p, cipher.iv());

    // GCM/CCM: the init phase (hash-key H calculation, phase 0), after which
    // the hardware clears EN. MODE is already ENCRYPTION here (set above) —
    // correct for H = AES_ENCRYPT(K, 0). Other modes: BUSY is not waited for
    // here: in CTR mode it stays set while the engine holds a keystream block
    // ready, and the data writes are what it is waiting for.
    p.cr().modify(|w| w.set_en(true));
    if is_gcm_ccm {
        wait_ccf_blocking(p);
    }
}

/// Load an operation into the peripheral and enable it: the whole setup on its
/// first call, the state `suspend` saved after, following the RM resume
/// sequences (normal key mode).
fn resume<'c, C: Cipher<'c>>(p: pac::saes::Saes, ctx: &mut Context<'c, C>) {
    if !ctx.started {
        setup(p, ctx.cipher, ctx.dir, None);
        ctx.started = true;
        return;
    }

    reset(p);
    while p.sr().read().busy() {}

    // CCM: suspend registers and IV before CR and key.
    #[cfg(not(saes_v1b))]
    if ctx.cipher.uses_gcm_phases() {
        for i in 0..8 {
            p.suspr(i).write_value(ctx.suspr[i]);
        }
        write_iv(p, &ctx.iv);
    }

    p.cr().write(|w| w.0 = ctx.cr);
    // A key size different from the one at reset fetches a new RNG mask.
    while p.sr().read().busy() {}
    load_key(p, ctx.cipher.key());
    while !p.sr().read().keyvalid() {}

    // ECB/CBC/CTR: the decryption key, then IV.
    if !ctx.cipher.uses_gcm_phases() {
        if needs_key_derivation(ctx.cipher, ctx.dir) {
            derive_key(p, ctx.dir);
        }
        write_iv(p, &ctx.iv);
    }

    p.cr().modify(|w| w.set_en(true));
}

/// Save the operation's state into the context and disable the peripheral.
/// Every block written must have completed.
fn suspend<'c, C: Cipher<'c>>(p: pac::saes::Saes, ctx: &mut Context<'c, C>) {
    #[cfg(not(saes_v1b))]
    if ctx.cipher.uses_gcm_phases() {
        for i in 0..8 {
            ctx.suspr[i] = p.suspr(i).read();
        }
    }
    for i in 0..4 {
        ctx.iv[i] = p.ivr(i).read();
    }
    p.cr().modify(|w| w.set_en(false));
    ctx.cr = p.cr().read().0;
}

/// Run a whole operation in place, without saving the state in between.
fn run<'c, T: Instance, C: Cipher<'c>>(
    cipher: &'c C,
    dir: Direction,
    hw_key: Option<HardwareKeySource>,
    mut aad: &[u8],
    data: &mut [u8],
) -> Result<Option<[u8; 16]>, Error> {
    let p = T::regs();
    let mut ctx = Context::new(cipher, dir);
    if !aad.is_empty() && !cipher.uses_gcm_phases() {
        return Err(Error::ConfigError);
    }
    ctx.check_payload(data.len(), true)?;
    setup(p, cipher, dir, hw_key);
    let res = (|| {
        #[cfg(not(saes_v1b))]
        if ctx.queue_aad(aad, true) {
            aad_blocks(p, &mut ctx, &mut aad, true)?;
        }
        #[cfg(saes_v1b)]
        let _ = &mut aad;
        if !data.is_empty() {
            payload_blocks(p, &mut ctx, data)?;
        }
        if cipher.uses_gcm_phases() {
            return final_tag(p, &ctx).map(Some);
        }
        Ok(None)
    })();
    p.cr().modify(|w| w.set_en(false));
    res
}

/// Feed the queued header blocks to the resumed peripheral.
#[cfg(not(saes_v1b))]
fn aad_blocks<'c, C: Cipher<'c>>(
    p: pac::saes::Saes,
    ctx: &mut Context<'c, C>,
    aad: &mut &[u8],
    last: bool,
) -> Result<(), Error> {
    // Set GCM phase to header (phase 1), then re-enable.
    // After the init phase SAES auto-clears EN, so we must set EN=1 here.
    set_gcmph(p, 1);
    p.cr().modify(|w| w.set_en(true));
    while let Some(block) = ctx.next_aad_block(aad, last) {
        // No output is read in the header phase.
        write_block(p, &block)?;
        wait_ccf_blocking(p);
    }
    Ok(())
}

/// Encrypt or decrypt `data` in place on the resumed peripheral.
fn payload_blocks<'c, C: Cipher<'c>>(
    p: pac::saes::Saes,
    ctx: &mut Context<'c, C>,
    data: &mut [u8],
) -> Result<(), Error> {
    // For GCM/CCM, switch to payload phase. Enabling matters when the header
    // phase was skipped: the init phase leaves the peripheral disabled.
    #[cfg(not(saes_v1b))]
    if ctx.cipher.uses_gcm_phases() {
        set_gcmph(p, 2);
        p.cr().modify(|w| w.set_npblb(0));
        p.cr().modify(|w| w.set_en(true));
    }

    for chunk in data.chunks_mut(16) {
        let mut block = [0u8; 16];
        block[..chunk.len()].copy_from_slice(chunk);

        // NPBLB, the number of padding bytes in the last block: GCM sets it
        // for both directions, CCM only for decryption.
        #[cfg(not(saes_v1b))]
        if chunk.len() < 16
            && ctx.cipher.uses_gcm_phases()
            && (!ctx.cipher.is_ccm_mode() || ctx.dir == Direction::Decrypt)
        {
            p.cr().modify(|w| w.set_npblb((16 - chunk.len()) as u8));
        }

        write_block(p, &block)?;
        read_block(p, &mut block)?;
        chunk.copy_from_slice(&block[..chunk.len()]);
        ctx.payload_len += chunk.len() as u64;
    }
    Ok(())
}

/// Run the GCM/CCM final phase on the resumed peripheral and read the tag.
fn final_tag<'c, C: Cipher<'c>>(p: pac::saes::Saes, ctx: &Context<'c, C>) -> Result<[u8; 16], Error> {
    #[cfg(saes_v1b)]
    {
        let _ = (p, ctx);
        unreachable!()
    }
    #[cfg(not(saes_v1b))]
    {
        // Without payload, go through an empty payload phase: from the init
        // phase this enables the peripheral.
        if p.cr().read().gcmph().to_bits() != 2 {
            set_gcmph(p, 2);
            p.cr().modify(|w| w.set_npblb(0));
            p.cr().modify(|w| w.set_en(true));
        }

        // SAES may set BUSY during GCM payload encryption. The PAC document states:
        // "When GCM encryption is selected, the flag must be at zero before selecting
        // the GCM final phase." The HAL (HAL_CRYPEx_AESGCM_GenerateAuthTAG) also
        // checks BUSY before setting the final phase.
        while p.sr().read().busy() {}

        set_gcmph(p, 3);

        if ctx.cipher.is_ccm_mode() {
            // CCM computes the tag from the state it holds: enabling starts it.
            p.cr().modify(|w| w.set_en(true));
        } else {
            // Write lengths (in bits) as final block
            let mut length_block = [0u8; 16];
            length_block[0..8].copy_from_slice(&(ctx.header_len * 8).to_be_bytes());
            length_block[8..16].copy_from_slice(&(ctx.payload_len * 8).to_be_bytes());
            write_block(p, &length_block)?;
        }

        let mut tag = [0u8; 16];
        read_block(p, &mut tag)?;
        Ok(tag)
    }
}

/// Load a key, as 32-bit big-endian words, high register first: KEYR7 = key
/// MSB (key[0..3]), KEYR0 = key LSB (key[28..31]) for 256-bit. This order
/// matches the STM32Cube HAL's CRYP_SetKey() function.
fn load_key(p: pac::saes::Saes, key: &[u8]) {
    let key_words = key.len() / 4;
    for i in 0..key_words {
        let word = u32::from_be_bytes([key[i * 4], key[i * 4 + 1], key[i * 4 + 2], key[i * 4 + 3]]);
        p.keyr(key_words - 1 - i).write_value(word);
    }
}

/// Load an IV. Like the key, it goes in as big-endian words, high register
/// first: IVR3 = iv[0..4], IVR0 = iv[12..16] (HAL CRYP_SetIV).
fn load_iv(p: pac::saes::Saes, iv: &[u8]) {
    let iv_words = core::cmp::min(iv.len(), 16) / 4;
    for i in 0..iv_words {
        let word = u32::from_be_bytes([iv[i * 4], iv[i * 4 + 1], iv[i * 4 + 2], iv[i * 4 + 3]]);
        p.ivr(iv_words - 1 - i).write_value(word);
    }
}

/// Write back IV registers saved by `suspend`.
fn write_iv(p: pac::saes::Saes, iv: &[u32; 4]) {
    for i in 0..4 {
        p.ivr(i).write_value(iv[i]);
    }
}

/// Write a block to the peripheral.
fn write_block(p: pac::saes::Saes, block: &[u8; 16]) -> Result<(), Error> {
    if p.sr().read().wrerr() {
        return Err(Error::WriteError);
    }
    for i in 0..4 {
        let word = u32::from_be_bytes([block[i * 4], block[i * 4 + 1], block[i * 4 + 2], block[i * 4 + 3]]);
        p.dinr().write_value(word);
    }
    Ok(())
}

/// Read a block from the peripheral, waiting for it.
fn read_block(p: pac::saes::Saes, block: &mut [u8; 16]) -> Result<(), Error> {
    // Wait for CCF (Computation Complete Flag) in ISR — BUSY is not a reliable completion
    // signal as it also clears during init/RNG-fetch/key-transfer.
    while !p.isr().read().ccf() {}

    if p.isr().read().rweif() {
        clear_flags(p);
        return Err(Error::ReadError);
    }

    for i in 0..4 {
        block[i * 4..i * 4 + 4].copy_from_slice(&p.doutr().read().to_be_bytes());
    }

    clear_flags(p);
    Ok(())
}

/// Cipher modes whose state the SAES can save and restore, so that their
/// operations can be split over several calls with [`Saes::start`].
///
/// The SAES cannot suspend GCM and GMAC: run those in one call with
/// [`Saes::run_blocking`]. Neither can it suspend an operation on a hardware
/// key ([`Saes::run_with_hw_key_blocking`]).
#[allow(private_bounds)]
pub trait Resumable: SealedResumable {}
trait SealedResumable {}
impl<'c, const K: usize> SealedResumable for AesEcb<'c, K> {}
impl<'c, const K: usize> Resumable for AesEcb<'c, K> {}
impl<'c, const K: usize> SealedResumable for AesCbc<'c, K> {}
impl<'c, const K: usize> Resumable for AesCbc<'c, K> {}
#[cfg(not(saes_v1b))]
impl<'c, const K: usize> SealedResumable for AesCtr<'c, K> {}
#[cfg(not(saes_v1b))]
impl<'c, const K: usize> Resumable for AesCtr<'c, K> {}
#[cfg(not(saes_v1b))]
impl<'c, const K: usize, const I: usize, const G: usize> SealedResumable for AesCcm<'c, K, I, G> {}
#[cfg(not(saes_v1b))]
impl<'c, const K: usize, const I: usize, const G: usize> Resumable for AesCcm<'c, K, I, G> {}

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
    fn run(&mut self, cipher: &'c C, dir: Direction, aad: &[u8], data: &mut [u8]) -> Result<Option<[u8; 16]>, Error> {
        run::<T, C>(cipher, dir, None, aad, data)
    }
}

impl<'d, T: Instance> Saes<'d, T, Async> {
    /// Process authenticated additional data (AAD) for CCM (async facade).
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

    /// Finish cipher operation and return authentication tag for CCM (async facade).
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
