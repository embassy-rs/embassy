use core::sync::atomic::{Ordering, compiler_fence};

#[allow(unused_imports)]
use embassy_hal_internal::Peri;

use super::AdcRegs;
#[allow(unused_imports)]
use crate::adc::{Instance, RxDma};
use crate::dma::Channel;
#[allow(unused_imports)]
use crate::dma::{ReadableRingBuffer, TransferOptions};
use crate::rcc::{MaybeWakeGuard, RccInfo};

/// The DMA ring buffer was not read fast enough and samples were lost.
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct OverrunError;

/// ADC streaming samples into a circular DMA buffer, created by [`Adc::into_ring_buffered`](crate::adc::Adc::into_ring_buffered).
#[allow(private_bounds)]
pub struct RingBufferedAdc<'d, R: AdcRegs> {
    regs: R,
    info: RccInfo,
    ring_buf: ReadableRingBuffer<'d, u16>,
    wake_guard: MaybeWakeGuard,
}

#[allow(private_bounds)]
impl<'d, R: AdcRegs> RingBufferedAdc<'d, R> {
    pub(crate) fn new<T: Instance<Regs = R>, D: RxDma<T>>(
        dma: Peri<'d, D>,
        irq: impl crate::interrupt::typelevel::Binding<D::Interrupt, crate::dma::InterruptHandler<D>> + 'd,
        dma_buf: &'d mut [u16],
        #[cfg(any(gpdma, lpdma))] slot: &mut crate::dma::LinearTableSlot<1>,
        sequence_len: usize,
    ) -> Self {
        let opts = Default::default();

        // Safety: we forget the struct before this function returns.
        let request = dma.request();

        let mut ring_buf = unsafe {
            ReadableRingBuffer::new(
                Channel::new(dma, irq),
                request,
                T::regs().data(),
                dma_buf,
                #[cfg(any(gpdma, lpdma))]
                slot,
                opts,
            )
        };

        // Align reads to the scan sequence boundary so that channel assignments
        // never shift after an overrun recovery.
        ring_buf.set_alignment(sequence_len);

        Self {
            regs: T::regs(),
            info: T::RCC_INFO,
            wake_guard: T::RCC_INFO.wake_guard().into(),
            ring_buf,
        }
    }

    /// Turns on ADC if it is not already turned on and starts continuous DMA transfer.
    ///
    /// Can be called after [`stop`] to resume a suspended scan without repeating the
    /// full channel/DMA configuration — the ring buffer and sequence are preserved.
    pub fn start(&mut self) {
        self.wake_guard.enable();
        compiler_fence(Ordering::SeqCst);
        self.ring_buf.start();

        self.regs.start();
    }

    /// Suspend the continuous DMA scan.
    ///
    /// Issues ADSTP on the ADC hardware (leaving the ADC *enabled* and fully
    /// configured) and pauses the DMA ring buffer.  The channel sequence, DMA
    /// buffer, and all ADC register settings are preserved; call [`start`] to
    /// resume from where the scan left off.
    ///
    /// This is intended as a lightweight suspend/resume pair for cases such as
    /// low-power sleep modes where the caller needs to temporarily halt the scan
    /// and optionally reconfigure the ADC (e.g. change trigger source, enable an
    /// analog watchdog) before resuming.  It does **not** disable the ADC, so
    /// CFGR1 and other configuration registers can be written immediately after
    /// this call without going through the enable sequence again.
    pub fn stop(&mut self) {
        // Stop ADC hardware first (ADSTP, leave ADEN=1) so it stops issuing DMA
        // requests before we pause the DMA channel.
        self.regs.stop();

        self.ring_buf.stop();
        self.wake_guard.disable();

        compiler_fence(Ordering::SeqCst);
    }

    /// Discard all samples currently in the ring buffer.
    pub fn clear(&mut self) {
        self.ring_buf.clear();
    }

    /// See [`ReadableDmaRingBuffer::set_alignment`] for details.
    pub fn set_alignment(&mut self, alignment: usize) {
        self.ring_buf.set_alignment(alignment);
    }

    /// Reads measurements from the DMA ring buffer.
    ///
    /// This method fills the provided `measurements` array with ADC readings from the DMA buffer.
    /// The length of the `measurements` array should be exactly half of the DMA buffer length.
    /// Because interrupts are only generated if half or full DMA transfer completes.
    ///
    /// Each call to `read` will populate the `measurements` array in the same order as the channels
    /// defined with `sequence`. There will be many sequences worth of measurements in this array
    /// because it only returns if at least half of the DMA buffer is filled. For example if 2
    /// channels are sampled `measurements` contain: `[sq0 sq1 sq0 sq1 sq0 sq1 ..]`.
    ///
    /// Note that the ADC Datarate can be very fast, it is suggested to use DMA mode inside tightly
    /// running tasks. Otherwise, you'll see constant Overrun errors occurring, this means that
    /// you're sampling too quickly for the task to handle, and you may need to increase the buffer size.
    /// Example:
    /// ```rust,ignore
    /// const DMA_BUF_LEN: usize = 120;
    /// use embassy_stm32::adc::{Adc, AdcChannel}
    ///
    /// let mut adc = Adc::new(p.ADC1);
    /// let adc_dma_buf = [0u16; DMA_BUF_LEN];
    ///
    /// let mut ring_buffered_adc: RingBufferedAdc<embassy_stm32::peripherals::ADC1> = adc.into_ring_buffered(
    ///     p.DMA2_CH0,
    ///      adc_dma_buf, [
    ///         (p.PA0.reborrow_adc(), SampleTime::CYCLES160_5),
    ///         (p.PA1.reborrow_adc(), SampleTime::CYCLES160_5),
    ///     ].into_iter());
    ///
    ///
    /// let mut measurements = [0u16; DMA_BUF_LEN / 2];
    /// loop {
    ///     match ring_buffered_adc.read(&mut measurements).await {
    ///         Ok(_) => {
    ///             defmt::info!("adc1: {}", measurements);
    ///         }
    ///         Err(e) => {
    ///             defmt::warn!("Error: {:?}", e);
    ///         }
    ///     }
    /// }
    /// ```
    ///
    ///
    /// [`teardown_adc`]: #method.teardown_adc
    /// [`start_continuous_sampling`]: #method.start_continuous_sampling
    pub async fn read(&mut self, measurements: &mut [u16]) -> Result<usize, OverrunError> {
        assert_eq!(
            self.ring_buf.capacity() / 2,
            measurements.len(),
            "Buffer size must be half the size of the ring buffer"
        );

        if !self.ring_buf.is_running() {
            self.start();
        }

        //        #[cfg(adc_v1_f4)]
        //        {
        //            // Clear overrun flag if set.
        //            if T::regs().sr().read().ovr() {
        //                self.stop();
        //
        //                return Err(OverrunError);
        //            }
        //        }

        self.ring_buf.read_exact(measurements).await.map_err(|_| OverrunError)
    }

    /// Read the most recent ADC measurements, discarding any older data.
    ///
    /// Returns the number of samples actually read into `measurements`. Unlike [`read`](Self::read),
    /// this method **never returns an overrun error**. If the DMA has lapped the consumer
    /// (e.g. because the task was not scheduled quickly enough), old data is silently
    /// discarded and only the most recent samples are returned.
    ///
    /// This is ideal for use cases like ADC oversampling where the consumer only cares about
    /// the latest values and stale data can be safely ignored.
    pub fn read_latest(&mut self, measurements: &mut [u16]) -> usize {
        if !self.ring_buf.is_running() {
            self.start();
        }

        self.ring_buf.read_latest(measurements)
    }

    /// Read bytes that are readily available in the ring buffer.
    /// If no bytes are currently available in the buffer the call waits until the some
    /// bytes are available (at least one byte and at most half the buffer size)
    ///
    /// Background receive is started if `start_continuous_sampling()` has not been previously called.
    ///
    /// Receive in the background is terminated if an error is returned.
    /// It must then manually be started again by calling `start_continuous_sampling()` or by re-calling `blocking_read()`.
    pub fn blocking_read(&mut self, buf: &mut [u16]) -> Result<usize, OverrunError> {
        if !self.ring_buf.is_running() {
            self.start();
        }

        //        #[cfg(adc_v1_f4)]
        //        {
        //            // Clear overrun flag if set.
        //            if T::regs().sr().read().ovr() {
        //                self.stop();
        //
        //                return Err(OverrunError);
        //            }
        //        }

        loop {
            match self.ring_buf.read(buf) {
                Ok((0, _)) => {}
                Ok((len, _)) => {
                    return Ok(len);
                }
                Err(_) => {
                    self.stop();

                    return Err(OverrunError);
                }
            }
        }
    }
}

impl<R: AdcRegs> Drop for RingBufferedAdc<'_, R> {
    fn drop(&mut self) {
        self.regs.stop();
        self.regs.power_down();

        compiler_fence(Ordering::SeqCst);

        self.ring_buf.stop();
        self.info.disable();
    }
}
