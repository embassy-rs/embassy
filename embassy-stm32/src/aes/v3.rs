//! Driver shell for the `aes_v3a`/`aes_v3b` hardware revisions (STM32U5, H5, WBA).
//!
//! The cipher types and the GCM/CCM state machine live in [`super::common`];
//! this module provides the [`Aes`] driver, its interrupt handler, instance
//! wiring, and constructors. `aes_v3b` parts have a dedicated AES interrupt and
//! DMA channels, so both a blocking constructor and a DMA-capable async
//! constructor are offered.
//!
//! # Key sizes
//!
//! - 128-bit (16 bytes) and 256-bit (32 bytes); 192-bit keys are not supported.
//!
//! # Example (blocking GCM)
//!
//! ```no_run
//! use embassy_stm32::aes::{Aes, AesGcm, Direction};
//! use embassy_stm32::{bind_interrupts, peripherals};
//!
//! bind_interrupts!(struct Irqs {
//!     AES => embassy_stm32::aes::InterruptHandler<peripherals::AES>;
//! });
//!
//! let key = [0u8; 16];
//! let iv = [0u8; 12];
//! let cipher = AesGcm::new(&key, &iv);
//!
//! let mut aes = Aes::new_blocking(p.AES, Irqs);
//! let mut ctx = aes.start(&cipher, Direction::Encrypt);
//! aes.aad_blocking(&mut ctx, b"metadata", true).unwrap();
//! let mut ciphertext = [0u8; 16];
//! aes.payload_blocking(&mut ctx, &[0u8; 16], &mut ciphertext, true).unwrap();
//! let _tag = aes.finish_blocking(ctx).unwrap();
//! ```

use core::marker::PhantomData;

use embassy_hal_internal::{Peri, PeripheralType};
use embassy_sync::waitqueue::AtomicWaker;

use super::common::{
    self, Cipher, CipherAuthenticated, CipherSized, Context, Direction, Error, IVSized, SealedInstance,
};
use crate::dma::ChannelAndRequest;
use crate::interrupt::typelevel::Interrupt;
use crate::mode::{Async, Blocking, Mode};
use crate::{interrupt, peripherals, rcc};

static AES_WAKER: AtomicWaker = AtomicWaker::new();

/// AES interrupt handler.
pub struct InterruptHandler<T: Instance> {
    _marker: PhantomData<T>,
}

impl<T: Instance> interrupt::typelevel::Handler<T::Interrupt> for InterruptHandler<T> {
    unsafe fn on_interrupt() {
        let sr = T::regs().sr().read();

        // Wake on completion flag.
        if sr.ccf() {
            T::regs().icr().write(|w| w.0 = 0xFFFF_FFFF);
            AES_WAKER.wake();
        }

        // Clear error flags if any.
        if sr.rderr() || sr.wrerr() {
            T::regs().icr().write(|w| w.0 = 0xFFFF_FFFF);
        }
    }
}

/// AES driver.
pub struct Aes<'d, T: Instance, M: Mode> {
    _peripheral: Peri<'d, T>,
    _marker: PhantomData<M>,
    #[allow(dead_code)] // Reserved for future async/DMA implementation
    dma_in: M::IfAsync<ChannelAndRequest<'d>>,
    #[allow(dead_code)] // Reserved for future async/DMA implementation
    dma_out: M::IfAsync<ChannelAndRequest<'d>>,
}

impl<'d, T: Instance, M: Mode> Drop for Aes<'d, T, M> {
    fn drop(&mut self) {
        rcc::disable::<T>();
    }
}

impl<'d, T: Instance> Aes<'d, T, Blocking> {
    /// Instantiates, resets, and enables the AES peripheral.
    pub fn new_blocking(
        peripheral: Peri<'d, T>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>> + 'd,
    ) -> Self {
        rcc::enable_and_reset::<T>();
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

impl<'d, T: Instance> crate::suspend::SealedSuspendablePeripheral for Aes<'d, T, Blocking> {
    type InternalState = Peri<'d, T>;

    fn resume(state: Self::InternalState) -> Self {
        // Re-enable the clock without resetting: the driver saves and restores the
        // cipher state itself, so a reset here would only discard it. `enable_with_cs`
        // (unlike the `_no_refcount` variant) also re-acquires the Stop blocker, so
        // the matching `Drop` releases exactly what this acquired.
        critical_section::with(|cs| rcc::enable_with_cs::<T>(cs));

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

impl<'d, T: Instance> Aes<'d, T, Async> {
    /// Instantiates, resets, and enables the AES peripheral with DMA support.
    pub fn new<D1: DmaIn<T>, D2: DmaOut<T>>(
        peripheral: Peri<'d, T>,
        dma_in: Peri<'d, D1>,
        dma_out: Peri<'d, D2>,
        _irq: impl interrupt::typelevel::Binding<T::Interrupt, InterruptHandler<T>>
        + interrupt::typelevel::Binding<D1::Interrupt, crate::dma::InterruptHandler<D1>>
        + interrupt::typelevel::Binding<D2::Interrupt, crate::dma::InterruptHandler<D2>>
        + 'd,
    ) -> Self {
        rcc::enable_and_reset::<T>();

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

impl<'d, T: Instance, M: Mode> Aes<'d, T, M> {
    /// Starts a new cipher operation and returns the context.
    pub fn start<'c, C>(&mut self, cipher: &'c C, dir: Direction) -> Context<'c, C>
    where
        C: Cipher<'c> + CipherSized + IVSized,
    {
        common::op_start(T::regs(), cipher, dir)
    }

    /// Process authenticated additional data (AAD) for GCM/CCM modes.
    /// Must be called after `start` and before `payload_blocking`.
    /// Set `last` to true for the final AAD block.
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
        common::op_payload(T::regs(), ctx, input, output, last)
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
impl<'d, 'c, T: Instance, C> crate::crypto::BlockingCipherOps<'c, C> for Aes<'d, T, Blocking>
where
    C: Cipher<'c> + CipherSized + IVSized + 'c,
{
    type Context = Context<'c, C>;

    fn start(&mut self, cipher: &'c C, dir: Direction) -> Result<Self::Context, Error> {
        Ok(common::op_start(T::regs(), cipher, dir))
    }

    fn aad(&mut self, ctx: &mut Self::Context, aad: &[u8], last: bool) -> Result<(), Error>
    where
        C: CipherAuthenticated<16>,
    {
        common::op_aad::<C, 16>(T::regs(), ctx, aad, last)
    }

    fn payload(&mut self, ctx: &mut Self::Context, input: &[u8], output: &mut [u8], last: bool) -> Result<(), Error> {
        common::op_payload(T::regs(), ctx, input, output, last)
    }

    fn finish(&mut self, ctx: Self::Context) -> Result<Option<[u8; 16]>, Error> {
        common::op_finish(T::regs(), ctx)
    }
}

/// AES instance trait.
#[allow(private_bounds)]
pub trait Instance: SealedInstance + PeripheralType + crate::rcc::RccPeripheral + 'static + Send {
    /// Interrupt for this AES instance.
    type Interrupt: interrupt::typelevel::Interrupt;
}

foreach_interrupt!(
    ($inst:ident, aes, AES, GLOBAL, $irq:ident) => {
        impl Instance for peripherals::$inst {
            type Interrupt = crate::interrupt::typelevel::$irq;
        }
    };
);

dma_trait!(DmaIn, Instance);
dma_trait!(DmaOut, Instance);
