//! GPDMA ring buffer implementation.
//!
//! FIXME: Stop the DMA, if a user does not queue new transfers (chain of linked-list items ends automatically).
use core::future::poll_fn;
use core::mem::MaybeUninit;
use core::sync::atomic::{Ordering, fence};
use core::task::Waker;

use super::{Channel, STATE, TransferOptions};
use crate::dma::gpdma::linked_list::{LinearItem, RunMode, Table};
use crate::dma::ringbuffer::{DmaCtrl, ReadableDmaRingBuffer, WritableDmaRingBuffer};
use crate::dma::word::Word;
use crate::dma::{Dir, Request, RingBufferError};
use crate::rcc::{MaybeWakeGuard, PowerMode};

/// Storage for the ring buffer DMA linked-list table.
/// `Table<LinearItem, 1>` is 24 bytes.
pub struct RingBufferTableSlot {
    pub(crate) inner: MaybeUninit<Table<LinearItem, 1>>,
}

impl RingBufferTableSlot {
    /// Create storage for the ring buffer DMA linked-list table.
    pub const fn new() -> Self {
        Self {
            inner: MaybeUninit::uninit(),
        }
    }
}

/// DmaCtrl implementation for GPDMA linked-list ring buffers.
///
/// Uses a critical section in `reset_complete_count` to atomically snapshot both
/// `complete_count` and the hardware BNDT register. This prevents the DMA ISR from
/// updating `complete_count` or `lli_index` between the two reads, which would cause
/// `dma_sync` (which calls `reset_complete_count` then `get_remaining_transfers`) to
/// see an inconsistent position.
struct DmaCtrlImpl<'a> {
    channel: Channel<'a>,
    /// Remaining transfers cached by the last `reset_complete_count` call.
    cached_remaining: usize,
}

impl<'a> DmaCtrlImpl<'a> {
    fn new(channel: Channel<'a>) -> Self {
        Self {
            channel,
            cached_remaining: 0,
        }
    }

    /// Compute remaining transfers from hardware and LLI state.
    fn compute_remaining(&self, _cs: critical_section::CriticalSection) -> usize {
        let state = &STATE[self.channel.channel as usize];
        let lli_count = state.lli_state.count.load(Ordering::Relaxed);

        if lli_count > 0 {
            let lli_index = state.lli_state.index.load(Ordering::Relaxed);
            let single_transfer_count = state.lli_state.transfer_count.load(Ordering::Relaxed) / lli_count;
            let current_remaining = self.channel.get_remaining_transfers() as usize;

            // Read after BNDT, see `remaining_in_lap`.
            let info = self.channel.info();
            let tcf = info.dma.ch(info.num).sr().read().tcf();

            remaining_in_lap(lli_count, lli_index, single_transfer_count, current_remaining, tcf)
        } else {
            self.channel.get_remaining_transfers() as usize
        }
    }
}

/// Transfers left until the DMA wraps, with `lli_count` LLIs of `lli_len` transfers each, of which
/// the ISR has counted `lli_index`, and `bndt` transfers left in the current one.
///
/// During LLI reload, BNDT can momentarily read as 0: the LLI just completed. In a critical
/// section the ISR can't run, so whether it counted that is known from TCF, which it clears. If it
/// did, `lli_index` is the next LLI's already, which has all its transfers to go. If not, treat it
/// as 1 to avoid pos = cap which would double-count with the pending complete_count increment.
fn remaining_in_lap(lli_count: usize, lli_index: usize, lli_len: usize, bndt: usize, tcf: bool) -> usize {
    let current = match bndt {
        0 if !tcf => lli_len,
        n => n.max(1),
    };
    (lli_count - lli_index - 1) * lli_len + current
}

impl<'a> DmaCtrl for DmaCtrlImpl<'a> {
    fn get_remaining_transfers(&self) -> usize {
        self.cached_remaining
    }

    fn reset_complete_count(&mut self) -> usize {
        let state = &STATE[self.channel.channel as usize];

        // Snapshot complete_count and BNDT atomically by disabling interrupts.
        // This prevents the DMA ISR from modifying complete_count or lli_index
        // between the two reads, eliminating the race that causes DmaUnsynced.
        critical_section::with(|cs| {
            let count = state.complete_count.swap(0, Ordering::AcqRel);
            self.cached_remaining = self.compute_remaining(cs);
            count
        })
    }

    fn set_waker(&mut self, waker: &Waker) {
        STATE[self.channel.channel as usize].waker.register(waker);
    }
}

/// Ringbuffer for receiving data using GPDMA linked-list mode.
pub struct ReadableRingBuffer<'a, W: Word> {
    channel: Channel<'a>,
    wake_guard: MaybeWakeGuard,
    ringbuf: ReadableDmaRingBuffer<'a, W>,
}

impl<'a, W: Word> ReadableRingBuffer<'a, W> {
    /// Create a new empty ring buffer.
    ///
    /// You must call [`start`](Self::start) after creating ring buffer for it to work.
    ///
    /// Transfer options are applied to the individual linked list items.
    /// Half-transfer and transfer-complete IRQs are always enabled (same as BDMA ring
    /// buffers) so async `read_exact` / `write_exact` can wake at half-buffer boundaries.
    pub unsafe fn new<PW: Word>(
        mut channel: Channel<'a>,
        request: Request,
        peri_addr: *mut PW,
        buffer: &'a mut [W],
        slot: &'a mut RingBufferTableSlot,
        mut options: TransferOptions,
    ) -> Self {
        options.half_transfer_ir = true;
        options.complete_transfer_ir = true;

        let table = slot.inner.write(Table::<LinearItem, 1>::new_circular::<W, PW>(
            request,
            peri_addr,
            buffer,
            Dir::PeripheralToMemory,
            Default::default(),
        ));

        unsafe {
            channel.configure_linked_list_raw(
                table.base_address(),
                table.offset_address(0),
                1,
                table.transfer_count(),
                options,
                false,
            );
        }

        table.link(RunMode::Circular);

        DmaCtrlImpl::new(channel.reborrow()).reset_complete_count();

        Self {
            wake_guard: MaybeWakeGuard::new(PowerMode::Sleep),
            channel,
            ringbuf: ReadableDmaRingBuffer::new(buffer),
        }
    }

    /// Start the ring buffer operation.
    ///
    /// You must call this after creating ring buffer for it to work.
    pub fn start(&mut self) {
        self.wake_guard.enable();
        self.channel.request_resume(); // clear SUSP if previously paused
    }

    /// Set the frame alignment for the ring buffer.
    ///
    /// See [`ReadableDmaRingBuffer::set_alignment`] for details.
    pub fn set_alignment(&mut self, alignment: usize) {
        self.ringbuf.set_alignment(alignment);
    }

    /// Clear all data in the ring buffer.
    pub fn clear(&mut self) {
        self.ringbuf.reset(&mut DmaCtrlImpl::new(self.channel.reborrow()));
    }

    /// Read elements from the ring buffer
    /// Return a tuple of the length read and the length remaining in the buffer
    /// If not all of the elements were read, then there will be some elements in the buffer remaining
    /// The length remaining is the capacity, ring_buf.sync_len(), less the elements remaining after the read
    /// Error is returned if the portion to be read was overwritten by the DMA controller.
    pub fn read(&mut self, buf: &mut [W]) -> Result<(usize, usize), RingBufferError> {
        Ok(self.ringbuf.read(&mut DmaCtrlImpl::new(self.channel.reborrow()), buf)?)
    }

    /// Read an exact number of elements from the ringbuffer.
    ///
    /// Returns the remaining number of elements available for immediate reading.
    /// Error is returned if the portion to be read was overwritten by the DMA controller.
    ///
    /// Async/Wake Behavior:
    /// The underlying DMA peripheral only can wake us when its buffer pointer has reached the halfway point,
    /// and when it wraps around. This means that when called with a buffer of length 'M', when this
    /// ring buffer was created with a buffer of size 'N':
    /// - If M equals N/2 or N/2 divides evenly into M, this function will return every N/2 elements read on the DMA source.
    /// - Otherwise, this function may need up to N/2 extra elements to arrive before returning.
    pub async fn read_exact(&mut self, buffer: &mut [W]) -> Result<usize, RingBufferError> {
        Ok(self
            .ringbuf
            .read_exact(&mut DmaCtrlImpl::new(self.channel.reborrow()), buffer)
            .await?)
    }

    /// The current length of the ringbuffer
    pub fn len(&mut self) -> Result<usize, RingBufferError> {
        Ok(self.ringbuf.sync_len(&mut DmaCtrlImpl::new(self.channel.reborrow()))?)
    }

    /// Read the most recent elements from the ring buffer, discarding any older data.
    ///
    /// Returns the number of elements actually read into `buf`. Unlike [`read`](Self::read),
    /// this method **never returns an overrun error**. If the DMA has lapped the read pointer,
    /// old data is silently discarded and only the most recent samples are returned.
    ///
    /// This is ideal for use cases like ADC sampling where the consumer only cares about
    /// the latest values.
    pub fn read_latest(&mut self, buf: &mut [W]) -> usize {
        self.ringbuf
            .read_latest(&mut DmaCtrlImpl::new(self.channel.reborrow()), buf)
    }

    /// The capacity of the ringbuffer
    pub const fn capacity(&self) -> usize {
        self.ringbuf.cap()
    }

    /// Set a waker to be woken when at least one byte is received.
    pub fn set_waker(&mut self, waker: &Waker) {
        DmaCtrlImpl::new(self.channel.reborrow()).set_waker(waker);
    }

    /// Stop the ring buffer operation and release its low-power Stop blocker.
    /// To resume the transfer, call [`start`](Self::start).
    pub fn stop(&mut self) {
        self.channel.pause_and_wait();
        self.wake_guard.disable();
    }

    /// Return whether this transfer is still running.
    ///
    /// If this returns `false`, it can be because either the transfer finished, or
    /// it was requested to stop early with [`request_pause`](Self::request_pause).
    pub fn is_running(&mut self) -> bool {
        self.channel.is_running()
    }

    /// Warning:
    /// This function is legacy and on GPDMA has no effect except waiting.
    ///
    /// Stop the DMA transfer and await until the buffer is full.
    ///
    /// This disables the DMA transfer's circular mode so that the transfer
    /// stops when the buffer is full.
    ///
    /// This is designed to be used with streaming input data such as the
    /// I2S/SAI or ADC.
    pub async fn disable_circular_and_wait(&mut self) {
        // wait until cr.susp reads as true
        poll_fn(|cx| {
            self.set_waker(cx.waker());
            self.channel.poll_stop()
        })
        .await
    }
}

impl<'a, W: Word> Drop for ReadableRingBuffer<'a, W> {
    fn drop(&mut self) {
        self.channel.request_reset();
        while self.is_running() {}

        // "Subsequent reads and writes cannot be moved ahead of preceding reads."
        fence(Ordering::SeqCst);
    }
}

/// Ringbuffer for writing data using GPDMA linked-list mode.
pub struct WritableRingBuffer<'a, W: Word> {
    channel: Channel<'a>,
    wake_guard: MaybeWakeGuard,
    ringbuf: WritableDmaRingBuffer<'a, W>,
}

impl<'a, W: Word> WritableRingBuffer<'a, W> {
    /// Create a new ring buffer filled with the given buffer data.
    ///
    /// You must call [`start`](Self::start) after creating ring buffer for it to work.
    ///
    /// Transfer options are applied to the individual linked list items.
    /// Half-transfer and transfer-complete IRQs are always enabled (same as BDMA ring
    /// buffers) so async `read_exact` / `write_exact` can wake at half-buffer boundaries.
    pub unsafe fn new<PW: Word>(
        mut channel: Channel<'a>,
        request: Request,
        peri_addr: *mut PW,
        buffer: &'a mut [W],
        slot: &'a mut RingBufferTableSlot,
        mut options: TransferOptions,
    ) -> Self {
        options.half_transfer_ir = true;
        options.complete_transfer_ir = true;

        let table = slot.inner.write(Table::<LinearItem, 1>::new_circular::<W, PW>(
            request,
            peri_addr,
            buffer,
            Dir::MemoryToPeripheral,
            Default::default(),
        ));

        unsafe {
            channel.configure_linked_list_raw(
                table.base_address(),
                table.offset_address(0),
                1,
                table.transfer_count(),
                options,
                false,
            );
        }

        table.link(RunMode::Circular);

        DmaCtrlImpl::new(channel.reborrow()).reset_complete_count();

        Self {
            wake_guard: MaybeWakeGuard::new(PowerMode::Sleep),
            channel,
            ringbuf: WritableDmaRingBuffer::new(buffer),
        }
    }

    /// Start the ring buffer operation.
    ///
    /// You must call this after creating ring buffer for it to work.
    pub fn start(&mut self) {
        self.wake_guard.enable();
        self.channel.request_resume(); // clear SUSP if previously paused
    }

    /// Clear all data in the ring buffer.
    pub fn clear(&mut self) {
        self.ringbuf.reset(&mut DmaCtrlImpl::new(self.channel.reborrow()));
    }

    /// Write elements from the ring buffer
    /// Return a tuple of the length written and the length remaining in the buffer
    pub fn write(&mut self, buf: &[W]) -> Result<(usize, usize), RingBufferError> {
        Ok(self
            .ringbuf
            .write(&mut DmaCtrlImpl::new(self.channel.reborrow()), buf)?)
    }

    /// Write an exact number of elements to the ringbuffer.
    pub async fn write_exact(&mut self, buffer: &[W]) -> Result<usize, RingBufferError> {
        Ok(self
            .ringbuf
            .write_exact(&mut DmaCtrlImpl::new(self.channel.reborrow()), buffer)
            .await?)
    }

    /// Wait for any ring buffer write error.
    pub async fn wait_write_error(&mut self) -> Result<usize, RingBufferError> {
        Ok(self
            .ringbuf
            .wait_write_error(&mut DmaCtrlImpl::new(self.channel.reborrow()))
            .await?)
    }

    /// The free capacity of the ring buffer.
    pub fn len(&mut self) -> Result<usize, RingBufferError> {
        Ok(self.ringbuf.sync_len(&mut DmaCtrlImpl::new(self.channel.reborrow()))?)
    }

    /// The capacity of the ringbuffer
    pub const fn capacity(&self) -> usize {
        self.ringbuf.cap()
    }

    /// Return the current write position in the DMA buffer.
    ///
    /// See [`WritableDmaRingBuffer::write_pos`] for details.
    pub fn write_pos(&self) -> usize {
        self.ringbuf.write_pos()
    }

    /// Set a waker to be woken when at least one byte is received.
    pub fn set_waker(&mut self, waker: &Waker) {
        DmaCtrlImpl::new(self.channel.reborrow()).set_waker(waker);
    }

    /// Stop the ring buffer operation and release its low-power Stop blocker.
    /// To resume the transfer, call [`start`](Self::start).
    pub fn stop(&mut self) {
        self.channel.pause_and_wait();
        self.wake_guard.disable();
    }

    /// Return whether DMA is still running.
    ///
    /// If this returns `false`, it can be because either the transfer finished, or
    /// it was requested to stop early with [`request_stop`](Self::request_stop).
    pub fn is_running(&mut self) -> bool {
        self.channel.is_running()
    }

    /// Warning:
    /// This function is legacy and on GPDMA has no effect except waiting.
    ///
    /// Stop the DMA transfer and await until the buffer is full.
    ///
    /// This disables the DMA transfer's circular mode so that the transfer
    /// stops when the buffer is full.
    ///
    /// This is designed to be used with streaming input data such as the
    /// I2S/SAI or ADC.
    ///
    /// When using the UART, you probably want `request_stop()`.
    pub async fn disable_circular_and_wait(&mut self) {
        // wait until cr.susp reads as true
        poll_fn(|cx| {
            self.set_waker(cx.waker());
            self.channel.poll_stop()
        })
        .await
    }
}

impl<'a, W: Word> Drop for WritableRingBuffer<'a, W> {
    fn drop(&mut self) {
        self.channel.request_reset();
        while self.is_running() {}

        // "Subsequent reads and writes cannot be moved ahead of preceding reads."
        fence(Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use std::vec;

    use super::*;

    const CAP: usize = 8;

    /// A DMA that `laps` laps were counted for since the last sync.
    struct Dma {
        laps: usize,
        remaining: usize,
    }

    impl DmaCtrl for Dma {
        fn get_remaining_transfers(&self) -> usize {
            self.remaining
        }
        fn reset_complete_count(&mut self) -> usize {
            core::mem::take(&mut self.laps)
        }
        fn set_waker(&mut self, _waker: &Waker) {}
    }

    #[test]
    fn remaining_within_an_lli() {
        for tcf in [false, true] {
            assert_eq!(remaining_in_lap(1, 0, CAP, CAP, tcf), CAP);
            assert_eq!(remaining_in_lap(1, 0, CAP, 3, tcf), 3);
            assert_eq!(remaining_in_lap(2, 0, CAP, 3, tcf), CAP + 3);
            assert_eq!(remaining_in_lap(2, 1, CAP, 3, tcf), 3);
        }
    }

    #[test]
    fn remaining_during_lli_reload() {
        // The ISR hasn't counted the LLI: just before its end.
        assert_eq!(remaining_in_lap(1, 0, CAP, 0, true), 1);
        assert_eq!(remaining_in_lap(2, 0, CAP, 0, true), CAP + 1);
        // It has: at the start of the next one.
        assert_eq!(remaining_in_lap(1, 0, CAP, 0, false), CAP);
        assert_eq!(remaining_in_lap(2, 1, CAP, 0, false), CAP);
    }

    /// Reads at the end of a lap, while BNDT is 0, are neither an overrun nor ahead of the DMA.
    #[test]
    fn read_during_lli_reload() {
        for counted in [false, true] {
            let mut rb = ReadableDmaRingBuffer::<u8>::new(vec![0; CAP].leak());
            let mut dma = Dma { laps: 0, remaining: 2 };
            let mut buf = [0; CAP];
            assert_eq!(rb.read(&mut dma, &mut buf[..4]), Ok((4, 2)));

            dma.laps = counted as usize;
            dma.remaining = remaining_in_lap(1, 0, CAP, 0, !counted);
            // The last transfer only shows once the lap is counted.
            let available = if counted { 4 } else { 3 };
            assert_eq!(rb.read(&mut dma, &mut buf), Ok((available, 0)));

            // Two transfers into the next lap, counted by now.
            dma.laps = !counted as usize;
            dma.remaining = CAP - 2;
            assert_eq!(rb.read(&mut dma, &mut buf), Ok((6 - available, 0)));
        }
    }
}
