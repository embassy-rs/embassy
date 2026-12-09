//! Driver shell for the `aes_v1` (STM32L0, L1, L4, F423), `aes_v2`
//! (STM32G0, G4, L5, U0, WL) and `aes_f7` (STM32F72x, F73x) hardware revisions.
//!
//! The cipher types and the GCM/CCM state machine live in [`super::common`];
//! this module provides the [`Aes`] driver, instance wiring, and constructors.
//! `aes_v1` has no GCM/CCM phases, so the AAD entry points do not exist there.
//!
//! A blocking API is always available. An interrupt-driven async API is also
//! offered on parts whose AES engine has a dedicated interrupt vector (L4, L5,
//! WL), gated on [`InterruptableInstance`]; on parts where the engine shares its
//! vector or has none (L0, U0, G0, G4) only the blocking API compiles in.

use core::future::poll_fn;
use core::marker::PhantomData;
use core::mem::DropGuard;
use core::task::Poll;

use embassy_hal_internal::{Peri, PeripheralType};

#[cfg(not(aes_v1))]
use super::common::CipherAuthenticated;
use super::common::{self, Cipher, CipherSized, Context, Direction, Error, IVSized, SealedInstance};
use crate::interrupt::typelevel::Interrupt;
use crate::rcc::{PowerMode, WakeGuard};
use crate::{interrupt, peripherals, rcc};

/// Await the computation-complete flag (CCF), driven by the AES interrupt.
///
/// The interrupt is enabled through `CCFIE` only after the waker is registered.
/// The ISR masks `CCFIE` when it fires (it does not clear `CCF`), so the caller
/// still reads `DOUTR` and clears `CCF` itself. `CCFIE` is also masked on the
/// already-complete fast path to avoid a spurious interrupt before the flag is
/// cleared.
async fn wait_ccf<T: SealedInstance>() {
    let p = T::regs();
    poll_fn(|cx| {
        if p.sr().read().ccf() {
            p.cr().modify(|w| w.set_ccfie(false));
            return Poll::Ready(());
        }
        T::waker().register(cx.waker());
        p.cr().modify(|w| w.set_ccfie(true));
        // Re-check after arming to close the register/enable race.
        if p.sr().read().ccf() {
            p.cr().modify(|w| w.set_ccfie(false));
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await
}

/// AES driver.
pub struct Aes<'d, T: Instance> {
    _peripheral: Peri<'d, T>,
}

impl<'d, T: Instance> Drop for Aes<'d, T> {
    fn drop(&mut self) {
        rcc::disable_no_refcount::<T>();
    }
}

impl<'d, T: Instance> Aes<'d, T> {
    /// Instantiates, resets, and enables the AES peripheral.
    ///
    /// Unlike the `aes_v3b` driver, no interrupt binding is required: on
    /// `aes_v2` parts the engine has no dedicated interrupt, so the driver
    /// polls the completion flag.
    pub fn new_blocking(peripheral: Peri<'d, T>) -> Self {
        critical_section::with(|cs| rcc::enable_and_reset_with_cs_no_refcount::<T>(cs));
        Self {
            _peripheral: peripheral,
        }
    }

    /// Starts a new cipher operation and returns its context.
    ///
    /// The peripheral is only set up by the first call that has data for it.
    pub fn start<'c, C>(&mut self, cipher: &'c C, dir: Direction) -> Context<'c, C>
    where
        C: Cipher<'c> + CipherSized + IVSized,
    {
        Context::new(cipher, dir)
    }

    /// Process authenticated additional data (AAD) for GCM/CCM modes.
    /// Must be called after `start` and before `payload_blocking`.
    /// Set `last` to true for the final AAD block.
    #[cfg(not(aes_v1))]
    pub fn aad_blocking<'c, C, const TAG_SIZE: usize>(
        &mut self,
        ctx: &mut Context<'c, C>,
        aad: &[u8],
        last: bool,
    ) -> Result<(), Error>
    where
        C: Cipher<'c> + CipherAuthenticated<TAG_SIZE>,
    {
        common::op_aad(T::regs(), ctx, aad, last)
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
        let data = common::copy_input(input, output)?;
        common::op_payload(T::regs(), ctx, data, last)
    }

    /// Finishes the cipher operation and returns the authentication tag (for GCM/CCM).
    pub fn finish_blocking<'c, C>(&mut self, ctx: Context<'c, C>) -> Result<Option<[u8; 16]>, Error>
    where
        C: Cipher<'c>,
    {
        common::op_finish(T::regs(), ctx)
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
impl<'d, 'c, T: Instance, C> crate::crypto::BlockingCipherOps<'c, C> for Aes<'d, T>
where
    C: Cipher<'c> + CipherSized + IVSized + 'c,
{
    fn run(&mut self, cipher: &'c C, dir: Direction, aad: &[u8], data: &mut [u8]) -> Result<Option<[u8; 16]>, Error> {
        common::op_run(T::regs(), cipher, dir, aad, data)
    }
}

impl<'d, T: Instance> crate::suspend::SealedSuspendablePeripheral for Aes<'d, T> {
    type InternalState = Peri<'d, T>;

    fn resume(state: Self::InternalState) -> Self {
        // Re-enable the clock without resetting and without taking a Stop blocker:
        // the operation context holds its own guard while work is in flight.
        critical_section::with(|cs| rcc::enable_with_cs_no_refcount::<T>(cs));

        Self { _peripheral: state }
    }

    fn suspend(self) -> Self::InternalState {
        // `self` is dropped at the end of this function; its `Drop` impl gates the clock.
        unsafe { self._peripheral.clone_unchecked() }
    }
}

/// Interrupt handler for the async AES API.
///
/// Bind this to the instance's interrupt with `bind_interrupts!` before calling
/// [`Aes::new`].
pub struct InterruptHandler<T: InterruptableInstance> {
    _marker: PhantomData<T>,
}

impl<T: InterruptableInstance> interrupt::typelevel::Handler<T::Interrupt> for InterruptHandler<T> {
    unsafe fn on_interrupt() {
        let p = T::regs();
        if p.sr().read().ccf() {
            // Mask our own source without clearing CCF: the awaiting task reads
            // DOUTR` and clears CCF itself. This prevents an interrupt storm.
            p.cr().modify(|w| w.set_ccfie(false));
            T::waker().wake();
        }
    }
}

impl<'d, T: InterruptableInstance> Aes<'d, T> {
    /// Instantiates, resets, and enables the AES peripheral for interrupt-driven
    /// async operation.
    ///
    /// This is only available on parts whose AES engine has a dedicated
    /// interrupt vector (e.g. STM32L5 and WL). On parts where the engine shares
    /// its vector with another peripheral or has none (U0, G0, G4), use
    /// [`new_blocking`](Aes::new_blocking) instead.
    pub fn new(
        peripheral: Peri<'d, T>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
    ) -> Self {
        critical_section::with(|cs| rcc::enable_and_reset_with_cs_no_refcount::<T>(cs));
        T::Interrupt::unpend();
        unsafe { T::Interrupt::enable() };
        Self {
            _peripheral: peripheral,
        }
    }

    /// Processes authenticated additional data (AAD) for GCM/CCM modes.
    /// Must be called after [`start`](Aes::start) and before
    /// [`payload_async`](Aes::payload_async). Set `last` to true for the final block.
    #[cfg(not(aes_v1))]
    pub async fn aad_async<'c, C, const TAG_SIZE: usize>(
        &mut self,
        ctx: &mut Context<'c, C>,
        mut aad: &[u8],
        last: bool,
    ) -> Result<(), Error>
    where
        C: Cipher<'c> + CipherAuthenticated<TAG_SIZE>,
    {
        ctx.check_aad(aad)?;
        if ctx.header_processed {
            return Ok(());
        }
        if ctx.queue_aad(aad, last) {
            let p = T::regs();
            let _wake_guard = WakeGuard::new(PowerMode::Sleep);
            // If the call is dropped halfway, leave the peripheral disabled.
            let _disable = DropGuard::new((), |()| p.cr().modify(|w| w.set_en(false)));
            common::resume(p, ctx);
            let res = async {
                common::enter_header(p);
                while let Some(block) = ctx.next_aad_block(&mut aad, last) {
                    common::write_block(p, &block)?;
                    wait_ccf::<T>().await;
                    common::clear_ccf(p);
                }
                Ok(())
            }
            .await;
            common::suspend(p, ctx);
            res?;
        } else {
            while ctx.next_aad_block(&mut aad, last).is_some() {}
        }
        if last {
            ctx.header_processed = true;
        }
        Ok(())
    }

    /// Processes payload data.
    ///
    /// Set `last` to true for the final block. Intermediate chunks (`last=false`)
    /// must be block-aligned (16 bytes); only the final chunk can be partial.
    pub async fn payload_async<'c, C>(
        &mut self,
        ctx: &mut Context<'c, C>,
        input: &[u8],
        output: &mut [u8],
        last: bool,
    ) -> Result<(), Error>
    where
        C: Cipher<'c>,
    {
        let data = common::copy_input(input, output)?;
        ctx.check_payload(data.len(), last)?;
        ctx.header_processed = true;
        if data.is_empty() {
            return Ok(());
        }

        let p = T::regs();
        let _wake_guard = WakeGuard::new(PowerMode::Sleep);
        let _disable = DropGuard::new((), |()| p.cr().modify(|w| w.set_en(false)));
        common::resume(p, ctx);
        let res = async {
            common::enter_payload(p, ctx);
            for chunk in data.chunks_mut(16) {
                let mut block = [0u8; 16];
                block[..chunk.len()].copy_from_slice(chunk);
                if chunk.len() < 16 {
                    common::set_final_npblb(p, ctx, chunk.len())?;
                }
                common::write_block(p, &block)?;
                self.read_block_async(&mut block).await?;
                chunk.copy_from_slice(&block[..chunk.len()]);
                ctx.payload_len += chunk.len() as u64;
            }
            Ok(())
        }
        .await;
        common::suspend(p, ctx);
        res
    }

    /// Finishes the cipher operation and returns the authentication tag (for GCM/CCM).
    pub async fn finish_async<'c, C>(&mut self, ctx: Context<'c, C>) -> Result<Option<[u8; 16]>, Error>
    where
        C: Cipher<'c>,
    {
        // The other modes are done with the last payload block.
        if !ctx.cipher.uses_gcm_phases() {
            return Ok(None);
        }
        #[cfg(aes_v1)]
        unreachable!();
        #[cfg(not(aes_v1))]
        {
            let mut ctx = ctx;
            ctx.check_payload(0, true)?;
            let p = T::regs();
            let _wake_guard = WakeGuard::new(PowerMode::Sleep);
            let _disable = DropGuard::new((), |()| p.cr().modify(|w| w.set_en(false)));
            common::resume(p, &mut ctx);
            common::begin_final(p, &ctx);
            wait_ccf::<T>().await;
            let mut tag = [0u8; 16];
            common::read_out_block(p, &mut tag);
            common::clear_ccf(p);
            Ok(Some(tag))
        }
    }

    /// Reads a 16-byte block from the AES peripheral, awaiting completion.
    async fn read_block_async(&mut self, block: &mut [u8]) -> Result<(), Error> {
        let p = T::regs();

        wait_ccf::<T>().await;

        if p.sr().read().rderr() {
            common::clear_flags(p);
            return Err(Error::ReadError);
        }

        common::read_out_block(p, block);
        common::clear_ccf(p);

        Ok(())
    }
}

/// AES instance trait.
#[allow(private_bounds)]
pub trait Instance: SealedInstance + PeripheralType + crate::rcc::RccPeripheral + 'static + Send {}

/// Marks an AES instance that has its own dedicated interrupt vector.
///
/// The async API ([`Aes::new`] and the async cipher flow) is only available for
/// instances implementing this trait. It is implemented automatically for parts
/// whose metapac binds a dedicated `GLOBAL` AES interrupt (e.g. STM32L5, WL),
/// and is absent where the engine shares its vector with another peripheral
/// (U0, G0, G4) — on those, use the blocking API.
pub trait InterruptableInstance: Instance {
    /// The dedicated interrupt for this AES instance.
    type Interrupt: interrupt::typelevel::Interrupt;
}

foreach_peripheral!(
    (aes, $inst:ident) => {
        impl Instance for peripherals::$inst {}
    };
);

// Self-selecting: this only expands on parts whose metapac binds a dedicated
// GLOBAL AES interrupt, so the async API compiles in exactly where it is usable.
foreach_interrupt!(
    ($inst:ident, aes, AES, GLOBAL, $irq:ident) => {
        impl InterruptableInstance for peripherals::$inst {
            type Interrupt = crate::interrupt::typelevel::$irq;
        }
    };
);
