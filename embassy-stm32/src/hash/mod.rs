//! Hash generator (HASH)
use core::cmp::min;
#[cfg(any(hash_v2, hash_v3, hash_v4))]
use core::future::poll_fn;
use core::marker::PhantomData;
#[cfg(any(hash_v2, hash_v3, hash_v4))]
use core::ptr;
#[cfg(any(hash_v2, hash_v3, hash_v4))]
use core::task::Poll;

use embassy_hal_internal::PeripheralType;
use embassy_sync::waitqueue::AtomicWaker;
use stm32_metapac::hash::regs::*;
use stm32_metapac::hash::vals;

#[cfg(any(hash_v2, hash_v3, hash_v4))]
use crate::dma::ChannelAndRequest;
#[cfg(any(hash_v2, hash_v3, hash_v4))]
use crate::interrupt::typelevel::Interrupt;
#[cfg(any(hash_v2, hash_v3, hash_v4))]
use crate::mode::Async;
use crate::mode::{Blocking, Mode};
use crate::peripherals::HASH;
use crate::rcc::{PowerMode, WakeGuard};
use crate::suspend::SealedSuspendablePeripheral;
use crate::{Peri, interrupt, pac, peripherals, rcc};

static HASH_WAKER: AtomicWaker = AtomicWaker::new();

/// HASH interrupt handler.
pub struct InterruptHandler<T: Instance> {
    _marker: PhantomData<T>,
}

impl<T: Instance> interrupt::typelevel::Handler<T::Interrupt> for InterruptHandler<T> {
    unsafe fn on_interrupt() {
        let bits = T::regs().sr().read();
        if bits.dinis() {
            T::regs().imr().modify(|reg| reg.set_dinie(false));
            HASH_WAKER.wake();
        }
        if bits.dcis() {
            T::regs().imr().modify(|reg| reg.set_dcie(false));
            HASH_WAKER.wake();
        }
    }
}

///Hash algorithm selection
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Algorithm {
    /// SHA-1 Algorithm
    SHA1 = 0,

    #[cfg(any(hash_v1, hash_v2, hash_v4))]
    /// MD5 Algorithm
    MD5 = 1,

    /// SHA-224 Algorithm
    SHA224 = 2,

    /// SHA-256 Algorithm
    SHA256 = 3,

    #[cfg(stm32h5ef)]
    /// SHA3-224 Algorithm
    SHA3_224 = 4,

    #[cfg(stm32h5ef)]
    /// SHA3-256 Algorithm
    SHA3_256 = 5,

    #[cfg(stm32h5ef)]
    /// SHA3-384 Algorithm
    SHA3_384 = 6,

    #[cfg(stm32h5ef)]
    /// SHA3-512 Algorithm
    SHA3_512 = 7,

    #[cfg(stm32h5ef)]
    /// SHAKE128 Algorithm
    SHAKE128 = 8,

    #[cfg(stm32h5ef)]
    /// SHAKE256 Algorithm
    SHAKE256 = 9,

    #[cfg(hash_v3)]
    /// SHA-384 Algorithm
    SHA384 = 12,

    #[cfg(hash_v3)]
    /// SHA-512/224 Algorithm
    SHA512_224 = 13,

    #[cfg(hash_v3)]
    /// SHA-512/256 Algorithm
    SHA512_256 = 14,

    #[cfg(hash_v3)]
    /// SHA-256 Algorithm
    SHA512 = 15,
}

#[allow(missing_docs)]
pub trait AlgorithmSpec {
    const ALGORITHM: Algorithm;
    const BLOCK_SIZE: usize;
    const DIGEST_WORDS: usize;
    type BlockingBuffer: BufferStorage;
    type AsyncBuffer: BufferStorage;
    type KeyBuffer: BufferStorage;
    type NonHmacCsr: CsrStorage;
    type HmacCsr: CsrStorage;
}

#[allow(missing_docs)]
#[derive(Clone, Copy)]
pub struct Sha1;
#[allow(missing_docs)]
#[derive(Clone, Copy)]
pub struct Sha224;
#[allow(missing_docs)]
#[derive(Clone, Copy)]
pub struct Sha256;
#[cfg(any(hash_v1, hash_v2, hash_v4))]
#[allow(missing_docs)]
#[derive(Clone, Copy)]
pub struct Md5;
#[cfg(hash_v3)]
#[allow(missing_docs)]
#[derive(Clone, Copy)]
pub struct Sha384;
#[cfg(hash_v3)]
#[allow(missing_docs)]
#[derive(Clone, Copy)]
pub struct Sha512_224;
#[cfg(hash_v3)]
#[allow(missing_docs)]
#[derive(Clone, Copy)]
pub struct Sha512_256;
#[cfg(hash_v3)]
#[allow(missing_docs)]
#[derive(Clone, Copy)]
pub struct Sha512;
#[cfg(stm32h5ef)]
#[allow(missing_docs)]
#[derive(Clone, Copy)]
pub struct Sha3_224;
#[cfg(stm32h5ef)]
#[allow(missing_docs)]
#[derive(Clone, Copy)]
pub struct Sha3_256;
#[cfg(stm32h5ef)]
#[allow(missing_docs)]
#[derive(Clone, Copy)]
pub struct Sha3_384;
#[cfg(stm32h5ef)]
#[allow(missing_docs)]
#[derive(Clone, Copy)]
pub struct Sha3_512;
#[cfg(stm32h5ef)]
#[allow(missing_docs)]
#[derive(Clone, Copy)]
pub struct Shake128;
#[cfg(stm32h5ef)]
#[allow(missing_docs)]
#[derive(Clone, Copy)]
pub struct Shake256;

#[derive(Debug, Clone)]
#[allow(missing_docs)]
pub struct HashBuffer<const N: usize>([u8; N]);

#[allow(missing_docs)]
pub trait BufferStorage: Clone + core::fmt::Debug {
    fn new() -> Self;
    fn as_slice(&self) -> &[u8];
    fn as_mut_slice(&mut self) -> &mut [u8];
}

#[allow(missing_docs)]
pub trait CsrStorage: Clone + core::fmt::Debug {
    fn new() -> Self;
    fn get(&self, index: usize) -> u32;
    fn set(&mut self, index: usize, value: u32);
}

impl<const N: usize> CsrStorage for [u32; N] {
    fn new() -> Self {
        [0; N]
    }
    fn get(&self, index: usize) -> u32 {
        self[index]
    }
    fn set(&mut self, index: usize, value: u32) {
        self[index] = value;
    }
}

impl<const N: usize> BufferStorage for HashBuffer<N> {
    fn new() -> Self {
        Self([0; N])
    }
    fn as_slice(&self) -> &[u8] {
        &self.0
    }
    fn as_mut_slice(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

macro_rules! impl_algorithm {
    ($type:ident, $algorithm:expr, $block:expr, $digest:expr) => {
        impl AlgorithmSpec for $type {
            const ALGORITHM: Algorithm = $algorithm;
            const BLOCK_SIZE: usize = $block;
            const DIGEST_WORDS: usize = $digest;
            type BlockingBuffer = HashBuffer<{ $block + 4 }>;
            type AsyncBuffer = HashBuffer<{ 2 * $block }>;
            type KeyBuffer = HashBuffer<$block>;
            type NonHmacCsr = [u32; csr_count($algorithm, false)];
            type HmacCsr = [u32; csr_count($algorithm, true)];
        }
    };
}

impl_algorithm!(Sha1, Algorithm::SHA1, 64, 5);
impl_algorithm!(Sha224, Algorithm::SHA224, 64, 7);
impl_algorithm!(Sha256, Algorithm::SHA256, 64, 8);
#[cfg(any(hash_v1, hash_v2, hash_v4))]
impl_algorithm!(Md5, Algorithm::MD5, 64, 4);
#[cfg(hash_v3)]
impl_algorithm!(Sha384, Algorithm::SHA384, 128, 12);
#[cfg(hash_v3)]
impl_algorithm!(Sha512_224, Algorithm::SHA512_224, 128, 7);
#[cfg(hash_v3)]
impl_algorithm!(Sha512_256, Algorithm::SHA512_256, 128, 8);
#[cfg(hash_v3)]
impl_algorithm!(Sha512, Algorithm::SHA512, 128, 16);
#[cfg(stm32h5ef)]
impl_algorithm!(Sha3_224, Algorithm::SHA3_224, 144, 7);
#[cfg(stm32h5ef)]
impl_algorithm!(Sha3_256, Algorithm::SHA3_256, 136, 8);
#[cfg(stm32h5ef)]
impl_algorithm!(Sha3_384, Algorithm::SHA3_384, 104, 12);
#[cfg(stm32h5ef)]
impl_algorithm!(Sha3_512, Algorithm::SHA3_512, 72, 16);
// The block size of a SHAKE in Table 458 is its sponge rate: the input
// quantum, and the output words a single DCAL produces (H0..H41 for
// SHAKE128, H0..H33 for SHAKE256).
#[cfg(stm32h5ef)]
impl_algorithm!(Shake128, Algorithm::SHAKE128, 168, 42);
#[cfg(stm32h5ef)]
impl_algorithm!(Shake256, Algorithm::SHAKE256, 136, 34);

#[allow(missing_docs)]
pub trait HmacMode<A: AlgorithmSpec> {
    const HMAC: bool;
    type Key;
    type Csr: CsrStorage;
    const CSR_COUNT: usize;
    fn key(key: A::KeyBuffer) -> Self::Key;
    fn key_ref(key: &Self::Key) -> Option<&[u8]>;
}

#[allow(missing_docs)]
#[derive(Clone, Copy)]
pub struct NonHmac;
#[allow(missing_docs)]
#[derive(Clone, Copy)]
pub struct Hmac;

impl<A: AlgorithmSpec> HmacMode<A> for NonHmac {
    const HMAC: bool = false;
    type Key = ();
    type Csr = A::NonHmacCsr;
    const CSR_COUNT: usize = csr_count(A::ALGORITHM, false);
    fn key(_key: A::KeyBuffer) -> Self::Key {}
    fn key_ref(_key: &Self::Key) -> Option<&[u8]> {
        None
    }
}

impl<A: AlgorithmSpec> HmacMode<A> for Hmac {
    const HMAC: bool = true;
    type Key = A::KeyBuffer;
    type Csr = A::HmacCsr;
    const CSR_COUNT: usize = csr_count(A::ALGORITHM, true);
    fn key(key: A::KeyBuffer) -> Self::Key {
        key
    }
    fn key_ref(key: &Self::Key) -> Option<&[u8]> {
        Some(key.as_slice())
    }
}

/// Input data width selection
#[repr(u8)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[derive(Debug, Clone, Copy)]
pub enum DataType {
    ///32-bit data, no data is swapped.
    Width32 = 0,
    ///16-bit data, each half-word is swapped.
    Width16 = 1,
    ///8-bit data, all bytes are swapped.
    Width8 = 2,
    ///1-bit data, all bits are swapped.
    Width1 = 3,
}

/// Stores the state of the HASH peripheral for suspending/resuming
/// digest calculation.
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[derive(Debug, Clone)]
pub struct Context<A: AlgorithmSpec, M: Mode, H: HmacMode<A>>
where
    A: ContextBufferType<M>,
{
    id: u32,
    peripheral_initialized: bool,
    hmac_key_processed: bool,
    /// True when the IN buffer holds the staged trigger word (the saveable
    /// state: NBWP = 1, DINIS = 1). False when the buffer is empty (NBWP = 0,
    /// e.g. right after INIT or after any DCAL-drained phase such as HMAC key
    /// processing). The next feed unit must be block+1 words (17 for
    /// SHA-256) from empty, and exactly one block (16 words) from the
    /// saveable state; see update_blocking. Recorded from hardware at
    /// store_context on hash_v3/v4 (where DINIS = 1 makes NBWP unambiguous);
    /// tracked in software on hash_v1/v2, which have no readable equivalent.
    staged: bool,
    buffer: ContextBuffer<A, M>,
    buflen: usize,
    imr: u32,
    str: u32,
    cr: u32,
    csr: H::Csr,
    key: H::Key,
    /// Holds Stop off for the duration of the operation.
    _wake_guard: crate::rcc::WakeGuard,
}

/// The output side of a SHAKE computation: the saved sponge state plus the
/// output block the core produced most recently.
///
/// The state lives in the context so that squeezing interleaves with other
/// users of the peripheral through the usual save/restore mechanism: every
/// block beyond the first is produced by a `DCAL` from the restored state.
#[cfg(stm32h5ef)]
#[derive(Clone)]
pub struct XofReader<A: AlgorithmSpec> {
    ctx: Context<A, Blocking, NonHmac>,
    /// The most recent output block, `A::BLOCK_SIZE` bytes of it valid.
    block: [u8; 168],
    block_len: usize,
    pos: usize,
}

#[allow(missing_docs)]
pub trait ContextBufferType<M: Mode> {
    type Buffer: BufferStorage;
}

impl<A: AlgorithmSpec> ContextBufferType<Blocking> for A {
    type Buffer = A::BlockingBuffer;
}

#[cfg(any(hash_v2, hash_v3, hash_v4))]
impl<A: AlgorithmSpec> ContextBufferType<Async> for A {
    type Buffer = A::AsyncBuffer;
}

type ContextBuffer<A, M> = <A as ContextBufferType<M>>::Buffer;

impl<A: AlgorithmSpec, M: Mode, H: HmacMode<A>> Context<A, M, H>
where
    A: ContextBufferType<M>,
{
    fn buffer(&self) -> &[u8] {
        self.buffer.as_slice()
    }
    fn buffer_mut(&mut self) -> &mut [u8] {
        self.buffer.as_mut_slice()
    }
}

/// HASH driver.
pub struct Hash<'d, T: Instance, M: Mode> {
    _peripheral: Peri<'d, T>,
    _marker: PhantomData<M>,
    current_id: Option<u32>,
    #[cfg(any(hash_v2, hash_v3, hash_v4))]
    dma: M::IfAsync<ChannelAndRequest<'d>>,
    next_id: u32,
}

impl<'d, T: Instance, M: Mode> Drop for Hash<'d, T, M> {
    fn drop(&mut self) {
        rcc::disable_no_refcount::<T>();
    }
}

/// Returns the number of CSR registers that must be saved/restored
/// for the given algorithm and HMAC mode.
const fn csr_count(algo: Algorithm, hmac: bool) -> usize {
    #[cfg(hash_v1)]
    {
        let _ = algo;
        if hmac { 51 } else { 38 }
    }
    #[cfg(any(hash_v2, hash_v4))]
    {
        let _ = algo;
        if hmac { 54 } else { 38 }
    }
    #[cfg(hash_v3)]
    {
        match algo {
            // RM0517: "HASH_CSR0 to HASH_CSR71, when SHA-3 is selected, plus
            // HASH_CSR72 to HASH_CSR87 if a SHA3-384 or SHA3-512 HMAC
            // operation was ongoing". Every SHA-3 HMAC saves the full range:
            // for SHA3-224/256 HMAC those registers sit outside the
            // algorithm's state, so restoring them is a no-op, while saving
            // too few would corrupt the context -- store/load run around
            // every update, not only on suspend.
            #[cfg(stm32h5ef)]
            Algorithm::SHA3_224 | Algorithm::SHA3_256 | Algorithm::SHA3_384 | Algorithm::SHA3_512 => {
                if hmac {
                    88
                } else {
                    72
                }
            }
            // SHAKE is SHA-3 mode too (the same "when SHA-3 is selected"
            // range). HMAC is not defined for SHAKE, so the count does not
            // depend on the mode.
            #[cfg(stm32h5ef)]
            Algorithm::SHAKE128 | Algorithm::SHAKE256 => 72,
            Algorithm::SHA384 | Algorithm::SHA512_224 | Algorithm::SHA512_256 | Algorithm::SHA512 => {
                if hmac {
                    103
                } else {
                    91
                }
            }
            _ => {
                if hmac {
                    54
                } else {
                    38
                }
            }
        }
    }
}

impl<'d, T: Instance> Hash<'d, T, Blocking> {
    /// Instantiates, resets, and enables the HASH peripheral.
    pub fn new_blocking(
        peripheral: Peri<'d, T>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
    ) -> Self {
        critical_section::with(|cs| rcc::enable_and_reset_with_cs_no_refcount::<HASH>(cs));

        Self {
            _peripheral: peripheral,
            _marker: PhantomData,
            current_id: None,
            #[cfg(any(hash_v2, hash_v3, hash_v4))]
            dma: (),
            next_id: 1,
        }
    }
}

impl<'d, T: Instance, M: Mode> Hash<'d, T, M> {
    /// Starts computation of a new hash and returns the saved peripheral state.
    pub fn start<A: AlgorithmSpec, H: HmacMode<A>>(&mut self, format: DataType, key: Option<&[u8]>) -> Context<A, M, H>
    where
        A: ContextBufferType<M>,
    {
        // Batch configure the control register.
        let mut cr = Cr(0);
        cr.set_datatype(vals::Datatype::from_bits(format as u8));

        // Select the algorithm.
        #[cfg(hash_v1)]
        if A::ALGORITHM == Algorithm::MD5 {
            cr.set_algo(vals::Algo::Md5);
        }
        #[cfg(not(hash_v1))]
        cr.set_algo(vals::Algo::from_bits(A::ALGORITHM as u8));

        let mut hmac_key = <A::KeyBuffer>::new();
        let mut long_hmac_key = false;
        if H::HMAC {
            let key = key.unwrap_or(&[]);
            if key.len() <= A::BLOCK_SIZE {
                hmac_key.as_mut_slice()[..key.len()].copy_from_slice(key);
            } else {
                long_hmac_key = true;
                cr.set_init(true);
                T::regs().cr().write_value(cr);
                self.accumulate_blocking::<A>(key);
                T::regs().str().write(|w| w.set_dcal(true));
                while !T::regs().sr().read().dcis() {}

                for i in 0..A::DIGEST_WORDS {
                    let word = T::regs().hr(i).read();
                    hmac_key.as_mut_slice()[(i * 4)..((i * 4) + 4)].copy_from_slice(word.to_be_bytes().as_slice());
                }
            }
        }

        // Define a context for this new computation.
        let mut ctx = Context::<A, M, H> {
            id: 0,
            peripheral_initialized: long_hmac_key,
            hmac_key_processed: false,
            staged: false,
            buffer: <ContextBuffer<A, M>>::new(),
            buflen: 0,
            imr: 0,
            str: 0,
            cr: 0,
            csr: H::Csr::new(),
            key: H::key(hmac_key),
            _wake_guard: WakeGuard::new(PowerMode::Sleep),
        };

        // Configure HMAC mode with the normalized key.
        if H::HMAC {
            cr.set_mode(vals::Mode::Hmac);
        }

        cr.set_init(true);

        // Process the normalized HMAC key if requested.
        if long_hmac_key {
            let key = H::key_ref(&ctx.key).unwrap();
            T::regs().cr().write_value(cr);
            self.accumulate_blocking::<A>(key);
            T::regs().str().write(|w| w.set_dcal(true));
            while !T::regs().sr().read().dinis() {}
            ctx.hmac_key_processed = true;
        }

        trace!("start: algo={:?}, format={:?}, key={}", A::ALGORITHM, format, H::HMAC);
        if long_hmac_key {
            self.store_context(&mut ctx);
        } else {
            ctx.cr = cr.0;
            ctx.id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1);
            trace!("start: assigned lazy initial id={}", ctx.id);
        }
        ctx
    }

    /// Restores the peripheral state using the given context,
    /// then updates the state with the provided data.
    /// Peripheral state is saved upon return.
    pub fn update_blocking<A: AlgorithmSpec, H: HmacMode<A>>(&mut self, ctx: &mut Context<A, Blocking, H>, input: &[u8])
    where
        A: ContextBufferType<Blocking>,
    {
        trace!(
            "update_blocking: input_len={}, ctx.buflen={}, ctx.id={}",
            input.len(),
            ctx.buflen,
            ctx.id
        );

        // Feed discipline (RM software feeding + suspend procedure):
        //
        // A block's digest is triggered only by the FIRST WORD OF THE NEXT
        // BLOCK. The saveable state at store_context is therefore "total
        // words fed == 1 (mod 16)": one staged word in DIN, FIFO empty,
        // DINIS = 1. Measured on STM32H563 (v3 dump): 17 words from empty
        // -> NBWP=1 (saveable); 17 words from the saveable state -> NBWP=2
        // (DINIS never returns, store spins forever).
        //
        // Hence the feed unit is 16 words (one block) once the peripheral
        // is in the saveable state, and 17 words (block + trigger) only
        // from the empty state. ctx.buffer holds exactly one 17-word unit
        // (A::BLOCK_SIZE + 4 bytes). DINIS is polled before each unit by
        // accumulate_blocking, so a unit is never written while the
        // previous block's digest is still draining the FIFO.
        let total = input.len() + ctx.buflen;
        let min_feed = if ctx.staged { A::BLOCK_SIZE } else { ctx.buffer().len() };

        if total < min_feed {
            let buflen = ctx.buflen;
            ctx.buffer_mut()[buflen..total].copy_from_slice(input);
            ctx.buflen = total;
            return;
        }

        self.load_context(ctx);

        // The HMAC key phase ends with DCAL, which drains the DIN buffer to
        // empty -- the message that follows restarts at the block+trigger unit.
        let mut unit = if ctx.staged { A::BLOCK_SIZE } else { ctx.buffer().len() };
        if !ctx.hmac_key_processed
            && let Some(key) = H::key_ref(&ctx.key)
        {
            self.accumulate_blocking::<A>(key);
            T::regs().str().write(|w| w.set_dcal(true));
            while !T::regs().sr().read().dinis() {}
            ctx.hmac_key_processed = true;
            ctx.staged = false;
            unit = ctx.buffer().len();
        }

        // Append input to the buffer, feeding one unit at a time.
        let mut remaining = input;
        while ctx.buflen + remaining.len() >= unit {
            let fill = min(unit - ctx.buflen, remaining.len());
            let buflen = ctx.buflen;
            ctx.buffer_mut()[buflen..buflen + fill].copy_from_slice(&remaining[..fill]);
            ctx.buflen += fill;
            remaining = &remaining[fill..];

            if ctx.buflen == unit {
                self.accumulate_blocking::<A>(&ctx.buffer()[..unit]);
                ctx.buflen = 0;
                // A full unit always ends with the trigger word of the next
                // block sitting in the IN buffer (FIFO empty, DIN holding one
                // word): the saveable "staged" state. Tracked in software
                // here; on hash_v3/v4 store_context re-reads it from NBWP/
                // DINNE for hardware truth.
                ctx.staged = true;
                // Subsequent units are whole blocks (16 words).
                unit = A::BLOCK_SIZE;
            }
        }

        // Buffer the tail (< one block). The sub-block remainder is legal
        // here only because finish_blocking ends the message with DCAL.
        let buflen = ctx.buflen;
        ctx.buffer_mut()[buflen..buflen + remaining.len()].copy_from_slice(remaining);
        ctx.buflen += remaining.len();

        self.store_context(ctx);
    }

    /// Computes a digest for the given context.
    /// The digest buffer must be large enough to accommodate a digest for the selected algorithm.
    /// The largest returned digest size is 128 bytes for SHA-512.
    /// Panics if the supplied digest buffer is too short.
    pub fn finish_blocking<A: AlgorithmSpec, H: HmacMode<A>>(
        &mut self,
        mut ctx: Context<A, Blocking, H>,
        digest: &mut [u8],
    ) -> usize
    where
        A: ContextBufferType<Blocking>,
    {
        if H::HMAC && !ctx.staged && ctx.buflen == 0 {
            return self.finish_hmac_empty_blocking(&ctx, digest);
        }

        // Restore the peripheral state.
        self.load_context(&ctx);

        if !ctx.hmac_key_processed
            && let Some(key) = H::key_ref(&ctx.key)
        {
            self.accumulate_blocking::<A>(key);
            T::regs().str().write(|w| w.set_dcal(true));
            while !T::regs().sr().read().dinis() {}
            ctx.hmac_key_processed = true;
        }

        // Hash the leftover bytes, if any.
        self.accumulate_blocking::<A>(&ctx.buffer()[0..ctx.buflen]);
        ctx.buflen = 0;

        // Start the digest calculation. With an empty HMAC message this DCAL
        // directly follows the key phase's, and is ignored while the core is
        // still busy with the key block.
        while T::regs().sr().read().busy() {}
        T::regs().str().write(|w| w.set_dcal(true));

        // For HMAC, after message digest the peripheral waits for the outer key.
        if let Some(key) = H::key_ref(&ctx.key) {
            while !T::regs().sr().read().dinis() {}
            self.accumulate_blocking::<A>(key);
            T::regs().str().write(|w| w.set_dcal(true));
        }
        // Block until digest computation is complete.
        while !T::regs().sr().read().dcis() {}

        // The hardware no longer holds a resumable context. Clones of `ctx`
        // share its id, so they must not skip the restore in `load_context`.
        self.current_id = None;

        // Return the digest.
        let digest_words = A::DIGEST_WORDS;
        let digest_len_bytes = digest_words * 4;
        // Panics if the supplied digest buffer is too short.
        if digest.len() < digest_len_bytes {
            panic!("Digest buffer must be at least {} bytes long.", digest_len_bytes);
        }

        let mut hr = [0u32; 16];
        for i in 0..digest_words {
            hr[i] = T::regs().hr(i).read();
        }
        for i in 0..digest_words {
            let word = hr[i];
            digest[(i * 4)..((i * 4) + 4)].copy_from_slice(word.to_be_bytes().as_slice());
        }

        digest_len_bytes
    }

    /// Finish the absorbing phase of a SHAKE computation: flush the tail,
    /// apply the padding and run the first output permutation, then read the
    /// first output block and save the sponge state for further squeezes.
    #[cfg(stm32h5ef)]
    pub fn finalize_xof_blocking<A: AlgorithmSpec>(&mut self, mut ctx: Context<A, Blocking, NonHmac>) -> XofReader<A>
    where
        A: ContextBufferType<Blocking>,
    {
        // Mirror finish_blocking up to the first output block.
        self.load_context(&ctx);

        // Hash the leftover bytes, if any.
        self.accumulate_blocking::<A>(&ctx.buffer()[0..ctx.buflen]);
        ctx.buflen = 0;

        // Apply the padding and run the first output permutation.
        while T::regs().sr().read().busy() {}
        T::regs().str().write(|w| w.set_dcal(true));
        while !T::regs().sr().read().dcis() {}

        let mut reader = XofReader {
            ctx,
            block: [0u8; 168],
            block_len: A::BLOCK_SIZE,
            pos: 0,
        };
        for i in 0..A::BLOCK_SIZE / 4 {
            let word = T::regs().hr(i).read();
            reader.block[i * 4..i * 4 + 4].copy_from_slice(word.to_be_bytes().as_slice());
        }

        // Keep the sponge resumable: the peripheral may serve another
        // computation between two squeezes, so the state goes through the
        // context like a digest's does.
        self.store_context(&mut reader.ctx);
        reader
    }

    /// Squeeze the next `out.len()` bytes of XOF output. Every block beyond
    /// the one already read triggers another permutation of the saved sponge
    /// state, restored and stored around the `DCAL`.
    #[cfg(stm32h5ef)]
    pub fn squeeze_blocking<A: AlgorithmSpec>(&mut self, reader: &mut XofReader<A>, out: &mut [u8])
    where
        A: ContextBufferType<Blocking>,
    {
        let mut dst = out;
        while !dst.is_empty() {
            if reader.pos >= reader.block_len {
                self.load_context(&reader.ctx);
                while T::regs().sr().read().busy() {}
                T::regs().str().write(|w| w.set_dcal(true));
                while !T::regs().sr().read().dcis() {}
                for i in 0..A::BLOCK_SIZE / 4 {
                    let word = T::regs().hr(i).read();
                    reader.block[i * 4..i * 4 + 4].copy_from_slice(word.to_be_bytes().as_slice());
                }
                reader.pos = 0;
                self.store_context(&mut reader.ctx);
            }
            let n = min(reader.block_len - reader.pos, dst.len());
            dst[..n].copy_from_slice(&reader.block[reader.pos..reader.pos + n]);
            reader.pos += n;
            dst = &mut dst[n..];
        }
    }

    /// HMAC of an empty message.
    ///
    /// The core ignores the message-phase DCAL when no data was written after
    /// the key phase, so it cannot compute this on its own (the ST HAL rejects
    /// a zero-length HMAC input for the same reason). Compute it from the
    /// definition instead, `H((K ^ opad) || H(K ^ ipad))`, with `K` the
    /// normalized, block-sized key, as two plain hashes.
    fn finish_hmac_empty_blocking<A: AlgorithmSpec, CM: Mode, H: HmacMode<A>>(
        &mut self,
        ctx: &Context<A, CM, H>,
        digest: &mut [u8],
    ) -> usize
    where
        A: ContextBufferType<CM>,
    {
        let key = H::key_ref(&ctx.key).unwrap();
        let bs = A::BLOCK_SIZE;
        let digest_len_bytes = A::DIGEST_WORDS * 4;
        if digest.len() < digest_len_bytes {
            panic!("Digest buffer must be at least {} bytes long.", digest_len_bytes);
        }

        // Same algorithm and data type as the context, but a plain hash.
        let mut cr = Cr(ctx.cr);
        cr.set_mode(vals::Mode::Hash);
        cr.set_init(true);

        // One block of padded key, followed by the inner digest. The largest
        // block is the 144 bytes of SHA3-224.
        let mut buf = [0u8; 144 + 64];

        // Inner: H(K ^ ipad).
        buf[..bs].fill(0x36);
        for (b, k) in buf[..bs].iter_mut().zip(key) {
            *b ^= k;
        }
        T::regs().cr().write_value(cr);
        self.accumulate_blocking::<A>(&buf[..bs]);
        T::regs().str().write(|w| w.set_dcal(true));
        while !T::regs().sr().read().dcis() {}
        for i in 0..A::DIGEST_WORDS {
            buf[bs + i * 4..bs + i * 4 + 4].copy_from_slice(&T::regs().hr(i).read().to_be_bytes());
        }

        // Outer: H((K ^ opad) || inner).
        buf[..bs].fill(0x5c);
        for (b, k) in buf[..bs].iter_mut().zip(key) {
            *b ^= k;
        }
        T::regs().cr().write_value(cr);
        self.accumulate_blocking::<A>(&buf[..bs + digest_len_bytes]);
        T::regs().str().write(|w| w.set_dcal(true));
        while !T::regs().sr().read().dcis() {}

        // The hardware no longer holds any context.
        self.current_id = None;

        for i in 0..A::DIGEST_WORDS {
            digest[i * 4..i * 4 + 4].copy_from_slice(&T::regs().hr(i).read().to_be_bytes());
        }
        digest_len_bytes
    }

    /// Push data into the hash core.
    ///
    /// Per the RM software-feeding procedure, software may write a new
    /// quantum only once DINIS = 1 ("16 IN-buffer locations are free"). One
    /// quantum is NBWE words (the block plus the word that triggers the
    /// block's digest); after each quantum the buffer holds at most the one
    /// staged word in DIN, which is the only state in which the context may
    /// be saved. A partial final quantum is legal only when the caller ends
    /// the message with DCAL (finish and HMAC key paths).
    fn accumulate_blocking<A: AlgorithmSpec>(&mut self, input: &[u8]) {
        if input.is_empty() {
            return;
        }
        // Set the number of valid bits for the final partial word.
        let num_valid_bits: u8 = (8 * (input.len() % 4)) as u8;
        T::regs().str().modify(|w| w.set_nblw(num_valid_bits));

        let quantum = A::BLOCK_SIZE / 4 + 1;
        let total_words = input.len() / 4 + usize::from(!input.len().is_multiple_of(4));
        let mut word = 0;
        while word < total_words {
            if word % quantum == 0 {
                // DINIS = 1: one full quantum can be accepted.
                while !T::regs().sr().read().dinis() {}
            }
            let byte = word * 4;
            let n = min(4, input.len() - byte);
            let mut data: [u8; 4] = [0; 4];
            data[..n].copy_from_slice(&input[byte..byte + n]);
            T::regs().din().write_value(u32::from_ne_bytes(data));
            word += 1;
        }
    }

    /// Save the peripheral state to a context.
    fn store_context<A: AlgorithmSpec, CM: Mode, H: HmacMode<A>>(&mut self, ctx: &mut Context<A, CM, H>)
    where
        A: ContextBufferType<CM>,
    {
        trace!(
            "store_context: old_ctx_id={} -> new_id={}, next={}",
            ctx.id,
            self.next_id,
            self.next_id.wrapping_add(1)
        );

        // RM suspend (software-fed): "wait for BUSY = 0 then poll DINIS".
        // DINIS = 1 guarantees <= 1 word remains in the IN buffer, which is
        // the only state whose context is saveable.
        while T::regs().sr().read().busy() {}
        while !T::regs().sr().read().dinis() {}

        // DINIS = 1 means NBWP <= 1: the buffer either holds exactly the
        // staged trigger word (saveable; next feed unit = one block) or is
        // empty (next unit = block + trigger word). Record which.
        //
        // NBWP/DINNE only exist on hash_v3/hash_v4 status registers. On
        // hash_v1/hash_v2 the identical staged state cannot be read back, so
        // it is tracked in software (see update_blocking); the RM feed
        // discipline is the same on all versions ("16 words, plus one if it
        // is the first block" == NBWE words), so the tracked value matches
        // what the hardware read would return.
        #[cfg(any(hash_v3, hash_v4))]
        {
            let sr = T::regs().sr().read();
            ctx.staged = sr.nbwp() != 0 || sr.dinne();
        }

        // Store peripheral context.
        ctx.imr = T::regs().imr().read().0;
        ctx.str = T::regs().str().read().0;
        ctx.cr = T::regs().cr().read().0;
        let count = H::CSR_COUNT;
        trace!(
            "store_context: saving {} of {} CSR regs for {:?} hmac={}",
            count,
            H::CSR_COUNT,
            A::ALGORITHM,
            H::HMAC
        );
        let mut i = 0;
        while i < count {
            ctx.csr.set(i, T::regs().csr(i).read());
            i += 1;
        }
        ctx.peripheral_initialized = true;
        trace!("store_context: csr[0..{}] saved", count);

        ctx.id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.current_id = Some(ctx.id);
        trace!("store_context: saved, current_id set to {}", ctx.id);
    }

    /// Restore the peripheral state from a context.
    fn load_context<A: AlgorithmSpec, CM: Mode, H: HmacMode<A>>(&mut self, ctx: &Context<A, CM, H>)
    where
        A: ContextBufferType<CM>,
    {
        trace!("load_context: current={:?}, ctx.id={}", self.current_id, ctx.id);
        if self.current_id == Some(ctx.id) {
            trace!("load_context: ids match, skipping CSR restore");
            return;
        }
        let count = H::CSR_COUNT;
        trace!(
            "load_context: restoring {} CSR regs for {:?} hmac={}",
            count,
            A::ALGORITHM,
            H::HMAC
        );
        // Restore the peripheral state from the context.
        T::regs().imr().write_value(Imr(ctx.imr));
        T::regs().str().write_value(Str(ctx.str));
        T::regs().cr().write_value(Cr(ctx.cr));
        T::regs().cr().modify(|w| w.set_init(true));
        if ctx.peripheral_initialized {
            for i in 0..count {
                T::regs().csr(i).write_value(ctx.csr.get(i));
            }
        }
        // A full restore rewrites CR+INIT, so the hardware now holds THIS
        // context's state regardless of what current_id said before. Claim
        // ownership: without this, a subsequent ids-match skip on the
        // previously-current context would use clobbered hardware (found by
        // test_boundary_sizes n=68 m=1: finish of a fresh context between
        // store and finish of another silently corrupts the digest).
        self.current_id = Some(ctx.id);
        trace!("load_context: csr[0..{}] restored", count);
    }
}

#[cfg(any(hash_v2, hash_v3, hash_v4))]
impl<'d, T: Instance> Hash<'d, T, Async> {
    /// Instantiates, resets, and enables the HASH peripheral.
    pub fn new<D: Dma<T>>(
        peripheral: Peri<'d, T>,
        dma: Peri<'d, D>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>>
        + interrupt::typelevel::Binding<D::Interrupt, crate::dma::InterruptHandler<D>>
        + 'd,
    ) -> Self {
        critical_section::with(|cs| rcc::enable_and_reset_with_cs_no_refcount::<HASH>(cs));
        let instance = Self {
            _peripheral: peripheral,
            _marker: PhantomData,
            current_id: None,
            dma: new_dma_nonopt!(dma, _irq),
            next_id: 1,
        };

        T::Interrupt::unpend();
        unsafe { T::Interrupt::enable() };

        instance
    }

    /// Restores the peripheral state using the given context,
    /// then updates the state with the provided data.
    /// Peripheral state is saved upon return.
    pub async fn update<A: AlgorithmSpec, H: HmacMode<A>>(&mut self, ctx: &mut Context<A, Async, H>, input: &[u8])
    where
        A: ContextBufferType<Async>,
    {
        trace!(
            "update: input_len={}, ctx.buflen={}, ctx.id={}",
            input.len(),
            ctx.buflen,
            ctx.id
        );

        let bs = A::BLOCK_SIZE;
        let total = ctx.buflen + input.len();
        // Buffer data if there isn't enough to both DMA and leave a block for the context-save release.
        let buffer_len = ctx.buffer().len();
        if total < buffer_len {
            let buflen = ctx.buflen;
            ctx.buffer_mut()[buflen..buflen + input.len()].copy_from_slice(input);
            ctx.buflen += input.len();
            return;
        }

        // Restore the peripheral state.
        self.load_context(ctx);

        if !ctx.hmac_key_processed
            && let Some(key) = H::key_ref(&ctx.key)
        {
            self.accumulate(key).await;
            T::regs().str().write(|w| w.set_dcal(true));
            while !T::regs().sr().read().dinis() {}
            ctx.hmac_key_processed = true;
        }

        // Enable multiple DMA transfers.
        T::regs().cr().modify(|w| w.set_mdmat(true));

        // Reserve the last full block and any tail bytes.
        let tail = total % bs;
        let reserve = bs + tail;
        let feed = total - reserve;

        // Extract the reserve before DMA starts to ensure a contiguous buffer for manual writing.
        // reserve = block + tail is below two blocks; the largest block is the
        // 144 bytes of SHA3-224. Written concretely: `2 * A::BLOCK_SIZE`
        // would be a generic constant expression.
        let mut scratch = [0u8; 2 * 144];
        for (i, p) in (feed..total).enumerate() {
            scratch[i] = if p < ctx.buflen {
                ctx.buffer()[p]
            } else {
                input[p - ctx.buflen]
            };
        }

        // DMA the data in block-aligned chunks.
        if feed <= ctx.buflen {
            self.accumulate(&ctx.buffer()[..feed]).await;
        } else {
            let buf_blocks = ctx.buflen / bs * bs;
            if buf_blocks > 0 {
                self.accumulate(&ctx.buffer()[..buf_blocks]).await;
            }
            let buf_rem = ctx.buflen - buf_blocks;
            let mut in_idx = 0;
            if buf_rem > 0 {
                let buflen = ctx.buflen;
                ctx.buffer_mut().copy_within(buf_blocks..buflen, 0);
                let need = bs - buf_rem;
                ctx.buffer_mut()[buf_rem..bs].copy_from_slice(&input[..need]);
                self.accumulate(&ctx.buffer()[..bs]).await;
                in_idx = need;
            }
            let in_blocks = feed - buf_blocks - if buf_rem > 0 { bs } else { 0 };
            if in_blocks > 0 {
                self.accumulate(&input[in_idx..in_idx + in_blocks]).await;
            }
        }

        // The peripheral holds the last DMA'd block in DIN. Push reserved words
        // manually to force the core to drain, making the context saveable.
        let mut rp = 0;
        while rp + 4 <= reserve && !T::regs().sr().read().dinis() {
            T::regs()
                .din()
                .write_value(u32::from_ne_bytes(scratch[rp..rp + 4].try_into().unwrap()));
            while T::regs().sr().read().busy() {}
            rp += 4;
        }
        ctx.buffer_mut()[..reserve - rp].copy_from_slice(&scratch[rp..reserve]);
        ctx.buflen = reserve - rp;

        // Save the peripheral context.
        self.store_context(ctx);
    }

    /// Computes a digest for the given context.
    /// The digest buffer must be large enough to accommodate a digest for the selected algorithm.
    /// The largest returned digest size is 128 bytes for SHA-512.
    /// Panics if the supplied digest buffer is too short.
    pub async fn finish<A: AlgorithmSpec, H: HmacMode<A>>(
        &mut self,
        mut ctx: Context<A, Async, H>,
        digest: &mut [u8],
    ) -> usize
    where
        A: ContextBufferType<Async>,
    {
        if H::HMAC && !ctx.staged && ctx.buflen == 0 {
            return self.finish_hmac_empty_blocking(&ctx, digest);
        }

        // Restore the peripheral state.
        self.load_context(&ctx);

        if !ctx.hmac_key_processed
            && let Some(key) = H::key_ref(&ctx.key)
        {
            self.accumulate(key).await;
            T::regs().str().write(|w| w.set_dcal(true));
            while !T::regs().sr().read().dinis() {}
            ctx.hmac_key_processed = true;
        }

        // Must be cleared prior to the last DMA transfer.
        T::regs().cr().modify(|w| w.set_mdmat(false));

        // Finalize the hash. Carried bytes automatically trigger the digest;
        // otherwise, we must trigger it manually.
        if ctx.buflen > 0 {
            self.accumulate(&ctx.buffer()[0..ctx.buflen]).await;
        }
        // See finish_blocking: never issue DCAL while the core is busy.
        while T::regs().sr().read().busy() {}
        T::regs().str().write(|w| w.set_dcal(true));
        ctx.buflen = 0;

        // For HMAC, after message digest the peripheral waits for the outer key.
        if let Some(key) = H::key_ref(&ctx.key) {
            while !T::regs().sr().read().dinis() {}
            self.accumulate(key).await;
            T::regs().str().write(|w| w.set_dcal(true));
        }
        // Wait for completion.
        poll_fn(|cx| {
            // Check if already done.
            let bits = T::regs().sr().read();
            if bits.dcis() {
                return Poll::Ready(());
            }
            // Register waker, then enable interrupts.
            HASH_WAKER.register(cx.waker());
            T::regs().imr().modify(|reg| reg.set_dcie(true));
            // Check for completion.
            let bits = T::regs().sr().read();
            if bits.dcis() { Poll::Ready(()) } else { Poll::Pending }
        })
        .await;

        // The hardware no longer holds a resumable context. Clones of `ctx`
        // share its id, so they must not skip the restore in `load_context`.
        self.current_id = None;

        // Return the digest.
        let digest_words = A::DIGEST_WORDS;
        let digest_len_bytes = digest_words * 4;
        // Panics if the supplied digest buffer is too short.
        if digest.len() < digest_len_bytes {
            panic!("Digest buffer must be at least {} bytes long.", digest_len_bytes);
        }

        let mut hr = [0u32; 16];
        for i in 0..digest_words {
            hr[i] = T::regs().hr(i).read();
        }
        for i in 0..digest_words {
            let word = hr[i];
            digest[(i * 4)..((i * 4) + 4)].copy_from_slice(word.to_be_bytes().as_slice());
        }
        digest_len_bytes
    }

    /// Push data into the hash core.
    async fn accumulate(&mut self, input: &[u8]) {
        // Ignore an input length of 0.
        if input.is_empty() {
            return;
        }

        // Set the number of valid bits.
        let num_valid_bits: u8 = (8 * (input.len() % 4)) as u8;
        T::regs().str().modify(|w| w.set_nblw(num_valid_bits));

        // Configure DMA to transfer input to hash core.
        let dst_ptr: *mut u32 = T::regs().din().as_ptr();
        let mut num_words = input.len() / 4;
        if !input.len().is_multiple_of(4) {
            num_words += 1;
        }
        let src_ptr: *const [u8] = ptr::slice_from_raw_parts(input.as_ptr().cast(), num_words * 4);

        let dma_transfer = unsafe { self.dma.write_raw(src_ptr, dst_ptr as *mut u32, Default::default()) };
        T::regs().cr().modify(|w| w.set_dmae(true));

        // Wait for the transfer to complete.
        dma_transfer.await;
    }
}

impl<'d> SealedSuspendablePeripheral for Hash<'d, HASH, Blocking> {
    type InternalState = (Option<u32>, u32);

    fn resume(state: Self::InternalState) -> Self {
        // Re-enable the clock without resetting and without taking a Stop blocker:
        // the operation context holds its own guard while work is in flight.
        critical_section::with(rcc::enable_with_cs_no_refcount::<HASH>);

        Self {
            _peripheral: unsafe { core::mem::transmute(()) },
            _marker: PhantomData,
            current_id: state.0,
            #[cfg(any(hash_v2, hash_v3, hash_v4))]
            dma: (),
            next_id: state.1,
        }
    }

    fn suspend(self) -> Self::InternalState {
        // `self` is dropped at the end of this function; its `Drop` impl gates the
        // peripheral clock and releases the low-power Stop blocker.
        (self.current_id, self.next_id)
    }
}

#[cfg(any(
    feature = "embassy-crypto-md5",
    feature = "embassy-crypto-sha1",
    feature = "embassy-crypto-sha224",
    feature = "embassy-crypto-sha256",
    feature = "embassy-crypto-sha384",
    feature = "embassy-crypto-sha512",
    feature = "embassy-crypto-sha512-224",
    feature = "embassy-crypto-sha512-256",
    feature = "embassy-crypto-sha3-224",
    feature = "embassy-crypto-sha3-256",
    feature = "embassy-crypto-sha3-384",
    feature = "embassy-crypto-sha3-512",
    feature = "embassy-crypto-hmac-sha1",
    feature = "embassy-crypto-hmac-sha224",
    feature = "embassy-crypto-hmac-sha256",
    feature = "embassy-crypto-hmac-sha384",
    feature = "embassy-crypto-hmac-sha512",
    feature = "embassy-crypto-hmac-sha512-224",
    feature = "embassy-crypto-hmac-sha512-256",
    feature = "embassy-crypto-hmac-sha3-224",
    feature = "embassy-crypto-hmac-sha3-256",
    feature = "embassy-crypto-hmac-sha3-384",
    feature = "embassy-crypto-hmac-sha3-512",
    feature = "embassy-crypto-shake128",
    feature = "embassy-crypto-shake256",
))]
mod driver {
    //! `embassy-crypto` drivers served by the HASH peripheral, one per
    //! `embassy-crypto-*` feature. Features for algorithms the peripheral
    //! revision does not implement are compile errors
    //! (`require_crypto_feature!` in `lib.rs`).

    #![allow(unused_imports, dead_code)]

    use embassy_crypto::driver;
    use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, PanicRawMutex};
    use embassy_sync::mutex::Mutex;

    #[cfg(any(hash_v1, hash_v2, hash_v4))]
    use crate::hash::Md5;
    use crate::hash::{Context, DataType, Hash, Hmac, NonHmac, Sha1, Sha224, Sha256};
    #[cfg(stm32h5ef)]
    use crate::hash::{Sha3_224, Sha3_256, Sha3_384, Sha3_512, Shake128, Shake256, XofReader};
    #[cfg(hash_v3)]
    use crate::hash::{Sha384, Sha512, Sha512_224, Sha512_256};
    use crate::mode::Blocking;
    use crate::peripherals::HASH;
    use crate::suspend::ResumablePeripheral;

    static DRIVER: Mutex<PanicRawMutex, ResumablePeripheral<Hash<'static, HASH, Blocking>>> =
        Mutex::new(ResumablePeripheral::new_suspended((None, 0)));

    struct HashDriver;

    #[allow(unused_macros)]
    macro_rules! impl_digest_driver {
        (
            $trait:path, $algo:ty, $size:literal,
            $impl_macro:path
        ) => {
            impl $trait for HashDriver {
                type Context = Context<$algo, Blocking, NonHmac>;

                fn init() -> Self::Context {
                    DRIVER.try_lock().unwrap().borrow().start(DataType::Width8, None)
                }

                fn update(ctx: &mut Self::Context, data: &[u8]) {
                    DRIVER.try_lock().unwrap().borrow().update_blocking(ctx, data)
                }

                fn finalize(ctx: Self::Context, out: &mut [u8; $size]) {
                    DRIVER.try_lock().unwrap().borrow().finish_blocking(ctx, out);
                }
            }
            $impl_macro!(HashDriver);
        };
    }

    // =====================================================================
    // HMAC driver macro
    // =====================================================================

    #[allow(unused_macros)]
    macro_rules! impl_hmac_driver {
        (
            $trait:path, $algo:ty, $size:literal,
            $impl_macro:path
        ) => {
            impl $trait for HashDriver {
                type Context = Context<$algo, Blocking, Hmac>;

                fn init(key: &[u8]) -> Self::Context {
                    DRIVER
                        .try_lock()
                        .unwrap()
                        .borrow()
                        .start(DataType::Width8, Some(key))
                }

                fn update(ctx: &mut Self::Context, data: &[u8]) {
                    DRIVER.try_lock().unwrap().borrow().update_blocking(ctx, data)
                }

                fn finalize(ctx: Self::Context, out: &mut [u8; $size]) {
                    DRIVER.try_lock().unwrap().borrow().finish_blocking(ctx, out);
                }
            }
            $impl_macro!(HashDriver);
        };
    }

    #[cfg(all(feature = "embassy-crypto-md5", any(hash_v1, hash_v2, hash_v4)))]
    impl_digest_driver!(driver::Md5, Md5, 16, embassy_crypto::md5_impl);
    #[cfg(feature = "embassy-crypto-sha1")]
    impl_digest_driver!(driver::Sha1, Sha1, 20, embassy_crypto::sha1_impl);
    #[cfg(feature = "embassy-crypto-sha224")]
    impl_digest_driver!(driver::Sha224, Sha224, 28, embassy_crypto::sha224_impl);
    #[cfg(feature = "embassy-crypto-sha256")]
    impl_digest_driver!(driver::Sha256, Sha256, 32, embassy_crypto::sha256_impl);
    #[cfg(all(feature = "embassy-crypto-sha384", hash_v3))]
    impl_digest_driver!(driver::Sha384, Sha384, 48, embassy_crypto::sha384_impl);
    #[cfg(all(feature = "embassy-crypto-sha512-224", hash_v3))]
    impl_digest_driver!(driver::Sha512_224, Sha512_224, 28, embassy_crypto::sha512_224_impl);
    #[cfg(all(feature = "embassy-crypto-sha512-256", hash_v3))]
    impl_digest_driver!(driver::Sha512_256, Sha512_256, 32, embassy_crypto::sha512_256_impl);
    #[cfg(all(feature = "embassy-crypto-sha512", hash_v3))]
    impl_digest_driver!(driver::Sha512, Sha512, 64, embassy_crypto::sha512_impl);

    #[cfg(feature = "embassy-crypto-hmac-sha1")]
    impl_hmac_driver!(driver::HmacSha1, Sha1, 20, embassy_crypto::hmac_sha1_impl);
    #[cfg(feature = "embassy-crypto-hmac-sha224")]
    impl_hmac_driver!(driver::HmacSha224, Sha224, 28, embassy_crypto::hmac_sha224_impl);
    #[cfg(feature = "embassy-crypto-hmac-sha256")]
    impl_hmac_driver!(driver::HmacSha256, Sha256, 32, embassy_crypto::hmac_sha256_impl);
    #[cfg(all(feature = "embassy-crypto-hmac-sha384", hash_v3))]
    impl_hmac_driver!(driver::HmacSha384, Sha384, 48, embassy_crypto::hmac_sha384_impl);
    #[cfg(all(feature = "embassy-crypto-hmac-sha512-224", hash_v3))]
    impl_hmac_driver!(
        driver::HmacSha512_224,
        Sha512_224,
        28,
        embassy_crypto::hmac_sha512_224_impl
    );
    #[cfg(all(feature = "embassy-crypto-hmac-sha512-256", hash_v3))]
    impl_hmac_driver!(
        driver::HmacSha512_256,
        Sha512_256,
        32,
        embassy_crypto::hmac_sha512_256_impl
    );
    #[cfg(all(feature = "embassy-crypto-hmac-sha512", hash_v3))]
    impl_hmac_driver!(driver::HmacSha512, Sha512, 64, embassy_crypto::hmac_sha512_impl);
    // =====================================================================
    // XOF (SHAKE) driver macro
    // =====================================================================

    #[allow(unused_macros)]
    macro_rules! impl_xof_driver {
        (
            $trait:path, $algo:ty,
            $impl_macro:path
        ) => {
            impl $trait for HashDriver {
                type Context = Context<$algo, Blocking, NonHmac>;
                type Reader = XofReader<$algo>;

                fn init() -> Self::Context {
                    DRIVER.try_lock().unwrap().borrow().start(DataType::Width8, None)
                }

                fn update(ctx: &mut Self::Context, data: &[u8]) {
                    DRIVER.try_lock().unwrap().borrow().update_blocking(ctx, data)
                }

                fn finalize(ctx: Self::Context) -> Self::Reader {
                    DRIVER.try_lock().unwrap().borrow().finalize_xof_blocking(ctx)
                }

                fn squeeze(reader: &mut Self::Reader, out: &mut [u8]) {
                    DRIVER.try_lock().unwrap().borrow().squeeze_blocking(reader, out)
                }
            }
            $impl_macro!(HashDriver);
        };
    }

    #[cfg(all(feature = "embassy-crypto-sha3-224", stm32h5ef))]
    impl_digest_driver!(driver::Sha3_224, Sha3_224, 28, embassy_crypto::sha3_224_impl);
    #[cfg(all(feature = "embassy-crypto-sha3-256", stm32h5ef))]
    impl_digest_driver!(driver::Sha3_256, Sha3_256, 32, embassy_crypto::sha3_256_impl);
    #[cfg(all(feature = "embassy-crypto-sha3-384", stm32h5ef))]
    impl_digest_driver!(driver::Sha3_384, Sha3_384, 48, embassy_crypto::sha3_384_impl);
    #[cfg(all(feature = "embassy-crypto-sha3-512", stm32h5ef))]
    impl_digest_driver!(driver::Sha3_512, Sha3_512, 64, embassy_crypto::sha3_512_impl);

    #[cfg(all(feature = "embassy-crypto-hmac-sha3-224", stm32h5ef))]
    impl_hmac_driver!(driver::HmacSha3_224, Sha3_224, 28, embassy_crypto::hmac_sha3_224_impl);
    #[cfg(all(feature = "embassy-crypto-hmac-sha3-256", stm32h5ef))]
    impl_hmac_driver!(driver::HmacSha3_256, Sha3_256, 32, embassy_crypto::hmac_sha3_256_impl);
    #[cfg(all(feature = "embassy-crypto-hmac-sha3-384", stm32h5ef))]
    impl_hmac_driver!(driver::HmacSha3_384, Sha3_384, 48, embassy_crypto::hmac_sha3_384_impl);
    #[cfg(all(feature = "embassy-crypto-hmac-sha3-512", stm32h5ef))]
    impl_hmac_driver!(driver::HmacSha3_512, Sha3_512, 64, embassy_crypto::hmac_sha3_512_impl);
    #[cfg(all(feature = "embassy-crypto-shake128", stm32h5ef))]
    impl_xof_driver!(driver::Shake128, Shake128, embassy_crypto::shake128_impl);
    #[cfg(all(feature = "embassy-crypto-shake256", stm32h5ef))]
    impl_xof_driver!(driver::Shake256, Shake256, embassy_crypto::shake256_impl);
}

trait SealedInstance {
    fn regs() -> pac::hash::Hash;
}

/// HASH instance trait.
#[allow(private_bounds)]
pub trait Instance: SealedInstance + PeripheralType + crate::rcc::RccPeripheral + 'static + Send {
    /// Interrupt for this HASH instance.
    type Interrupt: interrupt::typelevel::Interrupt;
}

foreach_interrupt!(
    ($inst:ident, hash, HASH, GLOBAL, $irq:ident) => {
        impl Instance for peripherals::$inst {
            type Interrupt = crate::interrupt::typelevel::$irq;
        }

        impl SealedInstance for peripherals::$inst {
            fn regs() -> crate::pac::hash::Hash {
                crate::pac::$inst
            }
        }
    };
);

dma_trait!(Dma, Instance);
