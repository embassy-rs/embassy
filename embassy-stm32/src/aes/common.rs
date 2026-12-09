//! Register-agnostic AES layer shared by the `aes_v1`, `aes_v2` and `aes_v3` drivers.
//!
//! This module holds the register primitives, the key/IV/block data movement,
//! and the GCM/CCM state machine ([`op_aad`], [`op_payload`], [`op_finish`],
//! with [`resume`] and [`suspend`] around each). The hardware
//! revisions are identical at this level; they differ only in a handful of
//! register primitives, which are selected with `#[cfg(any(aes_v1, aes_v2, aes_f7))]` /
//! `#[cfg(any(aes_v3a, aes_v3b))]` below, and in `aes_v1` lacking the GCM/CCM
//! phases, the 256-bit key size and the `BUSY` flag altogether, so that
//! everything authenticated is compiled out there. The version modules (`v2`,
//! `v3`) provide the `Aes` driver shell, instance wiring, and constructors, and
//! delegate the algorithm here. The cipher-mode types themselves (`Cipher`,
//! the `Aes*` modes, `Context`, `Error`, `Direction`, `KeySize` and the marker
//! traits) are register-agnostic and live in [`crate::crypto`], shared with
//! `saes`; they are re-exported here.

pub use crate::crypto::*;
use crate::pac::aes::vals::{Chmod, Datatype, Mode};
#[cfg(not(aes_v1))]
use crate::pac::aes::vals::{Gcmph, Keysize};
use crate::{pac, peripherals};

// Register primitives — the only points where aes_v1/aes_v2/aes_f7 and aes_v3a/aes_v3b diverge.

/// Read the computation-complete flag (CCF).
#[cfg(any(aes_v1, aes_v2, aes_f7))]
#[inline]
pub(crate) fn ccf(p: pac::aes::Aes) -> bool {
    p.sr().read().ccf()
}
#[cfg(any(aes_v3a, aes_v3b))]
#[inline]
pub(crate) fn ccf(p: pac::aes::Aes) -> bool {
    p.isr().read().ccf()
}

/// Clear the computation-complete flag (CCF).
#[cfg(any(aes_v1, aes_v2, aes_f7))]
#[inline]
pub(crate) fn clear_ccf(p: pac::aes::Aes) {
    // aes_v2 has no ICR; CCF is cleared through the CCFC bit of CR.
    p.cr().modify(|w| w.set_ccfc(true));
}
#[cfg(any(aes_v3a, aes_v3b))]
#[inline]
pub(crate) fn clear_ccf(p: pac::aes::Aes) {
    p.icr().write(|w| w.0 = 0xFFFF_FFFF);
}

/// Clear the computation-complete and read/write error flags together.
#[cfg(any(aes_v1, aes_v2, aes_f7))]
#[inline]
pub(crate) fn clear_flags(p: pac::aes::Aes) {
    p.cr().modify(|w| {
        w.set_ccfc(true);
        w.set_errc(true);
    });
}
#[cfg(any(aes_v3a, aes_v3b))]
#[inline]
pub(crate) fn clear_flags(p: pac::aes::Aes) {
    p.icr().write(|w| w.0 = 0xFFFF_FFFF);
}

/// Write a 32-bit word to the data input register.
#[inline]
pub(crate) fn write_din(p: pac::aes::Aes, word: u32) {
    p.dinr().write_value(word);
}

/// Read a 32-bit word from the data output register.
#[inline]
pub(crate) fn read_dout(p: pac::aes::Aes) -> u32 {
    p.doutr().read()
}

/// Read a 32-bit word from an initialization-vector register.
#[inline]
fn read_ivr(p: pac::aes::Aes, i: usize) -> u32 {
    p.ivr(i).read()
}

/// Write a 32-bit word to a key register.
#[inline]
fn write_keyr(p: pac::aes::Aes, i: usize, word: u32) {
    p.keyr(i).write_value(word);
}

/// Write a 32-bit word to an initialization-vector register.
#[inline]
fn write_ivr(p: pac::aes::Aes, i: usize, word: u32) {
    p.ivr(i).write_value(word);
}

/// Set the cipher mode (`CHMOD`).
#[inline]
fn set_chmod(p: pac::aes::Aes, bits: u8) {
    // aes_v1 only has the ECB, CBC and CTR modes.
    #[cfg(aes_v1)]
    debug_assert!(bits < 0b100);
    p.cr().modify(|w| w.set_chmod(Chmod::from_bits(bits)));
}

// Instance plumbing (register access, shared by all AES peripherals)

pub(crate) trait SealedInstance {
    fn regs() -> pac::aes::Aes;
    /// Woken by the instance's interrupt handler in the async API.
    #[cfg(any(aes_v1, aes_v2, aes_f7))]
    fn waker() -> &'static embassy_sync::waitqueue::AtomicWaker;
}

foreach_peripheral!(
    (aes, $inst:ident) => {
        impl SealedInstance for peripherals::$inst {
            fn regs() -> pac::aes::Aes {
                pac::$inst
            }
            #[cfg(any(aes_v1, aes_v2, aes_f7))]
            fn waker() -> &'static embassy_sync::waitqueue::AtomicWaker {
                static WAKER: embassy_sync::waitqueue::AtomicWaker = embassy_sync::waitqueue::AtomicWaker::new();
                &WAKER
            }
        }
    };
);

// Low-level data movement (shared)

/// Load a key into the AES peripheral (big-endian words, reverse register order).
pub(crate) fn load_key(p: pac::aes::Aes, key: &[u8]) {
    let key_words = key.len() / 4;
    for i in 0..key_words {
        let word = u32::from_be_bytes([key[i * 4], key[i * 4 + 1], key[i * 4 + 2], key[i * 4 + 3]]);
        write_keyr(p, key_words - 1 - i, word);
    }
}

/// Load an IV into the AES peripheral (big-endian words, reverse register order).
pub(crate) fn load_iv(p: pac::aes::Aes, iv: &[u8]) {
    if iv.is_empty() {
        return;
    }
    let iv_words = core::cmp::min(iv.len(), 16) / 4;
    for i in 0..iv_words {
        let word = u32::from_be_bytes([iv[i * 4], iv[i * 4 + 1], iv[i * 4 + 2], iv[i * 4 + 3]]);
        write_ivr(p, iv_words - 1 - i, word);
    }
}

/// Write a 16-byte block to the AES peripheral (no wait).
pub(crate) fn write_block(p: pac::aes::Aes, block: &[u8]) -> Result<(), Error> {
    for i in 0..4 {
        if p.sr().read().wrerr() {
            clear_flags(p);
            return Err(Error::WriteError);
        }
        let word = u32::from_be_bytes([block[i * 4], block[i * 4 + 1], block[i * 4 + 2], block[i * 4 + 3]]);
        write_din(p, word);
    }
    Ok(())
}

/// Read a 16-byte block from the AES peripheral, blocking on completion.
pub(crate) fn read_block_blocking(p: pac::aes::Aes, block: &mut [u8]) -> Result<(), Error> {
    while !ccf(p) {}
    if p.sr().read().rderr() {
        clear_flags(p);
        return Err(Error::ReadError);
    }
    read_out_block(p, block);
    clear_ccf(p);
    Ok(())
}

/// Read the four output words into a 16-byte block (assumes CCF already set).
pub(crate) fn read_out_block(p: pac::aes::Aes, block: &mut [u8]) {
    for i in 0..4 {
        let word = read_dout(p);
        block[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
}

/// Run the ECB/CBC decryption-key derivation (RM key-derivation sequence),
/// blocking until it completes. The key must already be loaded.
pub(crate) fn derive_key(p: pac::aes::Aes) {
    p.cr().modify(|w| w.set_mode(Mode::from_bits(1)));
    p.cr().modify(|w| w.set_en(true));
    while !ccf(p) {}
    clear_ccf(p);
}

// State machine (shared). Each call loads the operation into the peripheral
// (`resume`), processes its data, and saves the state back into the context
// (`suspend`), following the RM suspend/resume sequences. Calls that have no
// whole block for the peripheral don't touch it. The init phase and the key
// derivation are short one-shot steps, polled even on the async path.

/// Configure the peripheral and load key/IV. Returns whether GCM/CCM phases are used.
fn setup<'c, C>(p: pac::aes::Aes, cipher: &'c C, dir: Direction) -> bool
where
    C: Cipher<'c>,
{
    // Disable the peripheral.
    p.cr().modify(|w| w.set_en(false));

    // Clear the padding length. NPBLB is only written when a final partial
    // block needs it, but the hardware keeps the last value, so a leftover
    // count from an earlier operation would corrupt this one's tag.
    #[cfg(not(any(aes_v1, aes_f7)))]
    p.cr().modify(|w| w.set_npblb(0));

    // Data type (NO_SWAP) and key size.
    p.cr()
        .modify(|w| w.set_datatype(Datatype::from_bits(cipher.datatype())));
    let keysize = cipher.key_size();
    #[cfg(not(aes_v1))]
    p.cr().modify(|w| {
        w.set_keysize(if keysize == KeySize::Bits256 {
            Keysize::Bits256
        } else {
            Keysize::Bits128
        })
    });
    #[cfg(aes_v1)]
    assert!(keysize == KeySize::Bits128, "aes_v1 only takes 128-bit keys");

    // Direction.
    p.cr().modify(|w| w.set_mode(Mode::from_bits(dir as u8)));

    // Cipher mode (CHMOD).
    set_chmod(p, cipher.chmod_bits());

    let is_gcm_ccm = cipher.uses_gcm_phases();

    // For GCM/CCM, select the init phase BEFORE loading the key.
    #[cfg(not(aes_v1))]
    if is_gcm_ccm {
        p.cr().modify(|w| w.set_gcmph(Gcmph::from_bits(0)));
    }

    let needs_key_prep = dir == Direction::Decrypt && !is_gcm_ccm && !cipher.key().is_empty();

    if is_gcm_ccm {
        // GCM/CCM: load key first, then IV.
        load_key(p, cipher.key());
        if !cipher.iv().is_empty() {
            load_iv(p, cipher.iv());
        }
    } else if needs_key_prep {
        // ECB/CBC decryption: key derivation, then IV. Key derivation is a
        // one-shot hardware step; it is polled even on the async path. CTR
        // does not need it.
        load_key(p, cipher.key());
        if matches!(cipher.chmod_bits(), 0 | 1) {
            derive_key(p);
        }

        p.cr().modify(|w| w.set_mode(Mode::from_bits(dir as u8)));
        set_chmod(p, cipher.chmod_bits());

        if !cipher.iv().is_empty() {
            load_iv(p, cipher.iv());
        }
    } else {
        // ECB/CBC/CTR encryption: IV first, then key.
        if !cipher.iv().is_empty() {
            load_iv(p, cipher.iv());
        }
        load_key(p, cipher.key());
    }

    is_gcm_ccm
}

/// Whether ECB/CBC decryption, which runs on the derived decryption key.
fn needs_key_derivation<'c, C: Cipher<'c>>(ctx: &Context<'c, C>) -> bool {
    ctx.dir == Direction::Decrypt && matches!(ctx.cipher.chmod_bits(), 0 | 1)
}

/// Load the operation into the peripheral and enable it: the whole setup (and
/// the GCM/CCM init phase) on its first call, the state `suspend` saved after.
pub(crate) fn resume<'c, C: Cipher<'c>>(p: pac::aes::Aes, ctx: &mut Context<'c, C>) {
    if !ctx.started {
        let is_gcm_ccm = setup(p, ctx.cipher, ctx.dir);
        // GCMPH was set to init in `setup` before key loading, so enabling
        // starts the hash-key calculation, after which the hardware clears EN.
        p.cr().modify(|w| w.set_en(true));
        if is_gcm_ccm {
            while !ccf(p) {}
            clear_ccf(p);
        }
        ctx.started = true;
        return;
    }

    p.cr().modify(|w| w.set_en(false));

    // GCM/CCM: suspend registers, IV, then CR and key.
    #[cfg(not(aes_v1))]
    if ctx.cipher.uses_gcm_phases() {
        for i in 0..8 {
            p.suspr(i).write_value(ctx.suspr[i]);
        }
        for i in 0..4 {
            write_ivr(p, i, ctx.iv[i]);
        }
        p.cr().write(|w| w.0 = ctx.cr);
        load_key(p, ctx.cipher.key());
        p.cr().modify(|w| w.set_en(true));
        return;
    }

    // ECB/CBC/CTR: CR and key, the decryption key, then IV.
    p.cr().write(|w| w.0 = ctx.cr);
    load_key(p, ctx.cipher.key());
    if needs_key_derivation(ctx) {
        derive_key(p);
        p.cr().write(|w| w.0 = ctx.cr);
    }
    for i in 0..4 {
        write_ivr(p, i, ctx.iv[i]);
    }
    p.cr().modify(|w| w.set_en(true));
}

/// Save the operation's state into the context and disable the peripheral.
/// Every block written must have been read back (or, in the header phase,
/// completed).
pub(crate) fn suspend<'c, C: Cipher<'c>>(p: pac::aes::Aes, ctx: &mut Context<'c, C>) {
    #[cfg(not(aes_v1))]
    if ctx.cipher.uses_gcm_phases() {
        // In the GCM payload encryption phase, the hash of the last block may
        // still be running after CCF.
        while p.sr().read().busy() {}
        for i in 0..8 {
            ctx.suspr[i] = p.suspr(i).read();
        }
    }
    for i in 0..4 {
        ctx.iv[i] = read_ivr(p, i);
    }
    p.cr().modify(|w| w.set_en(false));
    ctx.cr = p.cr().read().0;
}

/// Enter the GCM/CCM header phase.
#[cfg(not(aes_v1))]
pub(crate) fn enter_header(p: pac::aes::Aes) {
    p.cr().modify(|w| w.set_gcmph(Gcmph::from_bits(1)));
    p.cr().modify(|w| w.set_en(true));
}

/// Enter the GCM/CCM payload phase. Enabling matters when the header phase was
/// skipped: the init phase leaves the peripheral disabled.
#[cfg(not(aes_v1))]
pub(crate) fn enter_payload<'c, C: Cipher<'c>>(p: pac::aes::Aes, ctx: &Context<'c, C>) {
    if ctx.cipher.uses_gcm_phases() {
        p.cr().modify(|w| w.set_gcmph(Gcmph::from_bits(2)));
        #[cfg(not(aes_f7))]
        p.cr().modify(|w| w.set_npblb(0));
        p.cr().modify(|w| w.set_en(true));
    }
}
#[cfg(aes_v1)]
pub(crate) fn enter_payload<'c, C: Cipher<'c>>(_p: pac::aes::Aes, _ctx: &Context<'c, C>) {}

/// Process authenticated additional data (AAD) for GCM/CCM modes (blocking).
#[cfg(not(aes_v1))]
pub(crate) fn op_aad<'c, C>(p: pac::aes::Aes, ctx: &mut Context<'c, C>, mut aad: &[u8], last: bool) -> Result<(), Error>
where
    C: Cipher<'c>,
{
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

/// Feed the queued header blocks to the resumed peripheral.
#[cfg(not(aes_v1))]
fn aad_blocks<'c, C: Cipher<'c>>(
    p: pac::aes::Aes,
    ctx: &mut Context<'c, C>,
    aad: &mut &[u8],
    last: bool,
) -> Result<(), Error> {
    enter_header(p);
    while let Some(block) = ctx.next_aad_block(aad, last) {
        write_block(p, &block)?;
        while !ccf(p) {}
        clear_ccf(p);
    }
    Ok(())
}

/// Process payload data in place (blocking).
pub(crate) fn op_payload<'c, C>(
    p: pac::aes::Aes,
    ctx: &mut Context<'c, C>,
    data: &mut [u8],
    last: bool,
) -> Result<(), Error>
where
    C: Cipher<'c>,
{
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

/// Encrypt or decrypt `data` in place on the resumed peripheral.
fn payload_blocks<'c, C: Cipher<'c>>(p: pac::aes::Aes, ctx: &mut Context<'c, C>, data: &mut [u8]) -> Result<(), Error> {
    enter_payload(p, ctx);
    for chunk in data.chunks_mut(16) {
        let mut block = [0u8; 16];
        block[..chunk.len()].copy_from_slice(chunk);
        if chunk.len() < 16 {
            set_final_npblb(p, ctx, chunk.len())?;
        }
        write_block(p, &block)?;
        read_block_blocking(p, &mut block)?;
        chunk.copy_from_slice(&block[..chunk.len()]);
        ctx.payload_len += chunk.len() as u64;
    }
    Ok(())
}

/// Finish the operation and return the authentication tag for GCM/CCM (blocking).
pub(crate) fn op_finish<'c, C>(p: pac::aes::Aes, ctx: Context<'c, C>) -> Result<Option<[u8; 16]>, Error>
where
    C: Cipher<'c>,
{
    // The other modes are done with the last payload block.
    if !ctx.cipher.uses_gcm_phases() {
        return Ok(None);
    }
    #[cfg(aes_v1)]
    {
        let _ = p;
        unreachable!()
    }
    #[cfg(not(aes_v1))]
    {
        let mut ctx = ctx;
        ctx.check_payload(0, true)?;
        resume(p, &mut ctx);
        begin_final(p, &ctx);
        while !ccf(p) {}
        let mut tag = [0u8; 16];
        read_out_block(p, &mut tag);
        clear_ccf(p);
        p.cr().modify(|w| w.set_en(false));
        Ok(Some(tag))
    }
}

/// Run a whole operation in place (blocking), without saving the state in between.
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
pub(crate) fn op_run<'c, C>(
    p: pac::aes::Aes,
    cipher: &'c C,
    dir: Direction,
    mut aad: &[u8],
    data: &mut [u8],
) -> Result<Option<[u8; 16]>, Error>
where
    C: Cipher<'c>,
{
    let mut ctx = Context::new(cipher, dir);
    if !aad.is_empty() && !cipher.uses_gcm_phases() {
        return Err(Error::ConfigError);
    }
    ctx.check_payload(data.len(), true)?;
    resume(p, &mut ctx);
    let res = (|| {
        #[cfg(not(aes_v1))]
        if ctx.queue_aad(aad, true) {
            aad_blocks(p, &mut ctx, &mut aad, true)?;
        }
        if !data.is_empty() {
            payload_blocks(p, &mut ctx, data)?;
        }
        #[cfg(not(aes_v1))]
        if cipher.uses_gcm_phases() {
            begin_final(p, &ctx);
            while !ccf(p) {}
            let mut tag = [0u8; 16];
            read_out_block(p, &mut tag);
            clear_ccf(p);
            return Ok(Some(tag));
        }
        Ok(None)
    })();
    p.cr().modify(|w| w.set_en(false));
    res
}

/// Set `NPBLB` for a final partial payload block, per GCM/CCM rules.
#[cfg(not(aes_v1))]
pub(crate) fn set_final_npblb<'c, C>(p: pac::aes::Aes, ctx: &Context<'c, C>, remaining: usize) -> Result<(), Error>
where
    C: Cipher<'c>,
{
    // GCM sets NPBLB for both directions; CCM only for decryption. The other
    // modes have no authentication to mask the padding out of.
    let should_set_npblb = if !ctx.cipher.uses_gcm_phases() {
        false
    } else if ctx.cipher.is_ccm_mode() {
        ctx.dir == Direction::Decrypt
    } else {
        true
    };
    if should_set_npblb {
        // aes_f7 has the GCM/CCM phases but no NPBLB field, so the hardware
        // always authenticates the whole padded block. The cases that need the
        // padding masked out are rejected instead of returning a wrong tag.
        #[cfg(aes_f7)]
        {
            let _ = remaining;
            return Err(Error::ConfigError);
        }
        #[cfg(not(aes_f7))]
        p.cr().modify(|w| w.set_npblb((16 - remaining) as u8));
    }
    let _ = p;
    Ok(())
}

// aes_v1 has neither the GCM/CCM phases nor NPBLB: a final partial block is
// only ever a CTR one, which the zero padding of the caller takes care of.
#[cfg(aes_v1)]
pub(crate) fn set_final_npblb<'c, C>(_p: pac::aes::Aes, _ctx: &Context<'c, C>, _remaining: usize) -> Result<(), Error>
where
    C: Cipher<'c>,
{
    Ok(())
}

/// Write the GCM length block (AAD bits || payload bits, big-endian) or, for
/// CCM, enable the peripheral to trigger the final tag computation.
#[cfg(not(aes_v1))]
pub(crate) fn begin_final<'c, C>(p: pac::aes::Aes, ctx: &Context<'c, C>)
where
    C: Cipher<'c>,
{
    // Without payload, go through an empty payload phase: from the init phase
    // this enables the peripheral, which must not be disabled on the way from
    // the header or payload phase to the final one.
    if p.cr().read().gcmph() != Gcmph::from_bits(2) {
        enter_payload(p, ctx);
    }

    // Draining the pipeline is short; poll BUSY directly.
    while p.sr().read().busy() {}

    p.cr().modify(|w| w.set_gcmph(Gcmph::from_bits(3)));

    if ctx.cipher.is_ccm_mode() {
        p.cr().modify(|w| w.set_en(true));
    } else {
        let header_bits = ctx.header_len * 8;
        let payload_bits = ctx.payload_len * 8;

        write_din(p, (header_bits >> 32) as u32);
        write_din(p, header_bits as u32);
        write_din(p, (payload_bits >> 32) as u32);
        write_din(p, payload_bits as u32);
    }
}
