//! D-cache maintenance of the memory that a DMA or another bus master reads or writes, behind
//! the cache's back.
//!
//! Cortex-M7 and Cortex-M55 cores (STM32F7, H7, H7RS, N6) can have a write-back data cache,
//! which a bus master doesn't see. The operations work on whole 32-byte lines, the line size of
//! both, by cortex-m's maintenance by address, and do nothing while the cache is off (SCB CCR.DC,
//! which reads 0 on cores without one) or for an empty range.
//!
//! Without the `dcache` feature, nothing is maintained: that memory then has to be in memory the
//! D-cache doesn't cache (an MPU region), or the cache has to be off.
#![allow(dead_code)]

use aligned::{Aligned, Alignment};

pub(crate) use self::maintenance::*;

/// Bytes of a D-cache line. Without the `dcache` feature, only the alignment of [`CacheAligned`].
pub(crate) const LINE: usize = align_of::<LineAlign>();

/// The lines `buf` is in, as their addresses `(first, end)`, `end` exclusive, if there is any
/// maintenance to do: the cache is on and `buf` isn't empty.
fn maintained<T>(buf: *const [T]) -> Option<(usize, usize)> {
    let (start, end) = bytes(buf);
    (start != end && enabled()).then(|| (start & !(LINE - 1), end.next_multiple_of(LINE)))
}

/// The addresses `buf` starts and ends at.
fn bytes<T>(buf: *const [T]) -> (usize, usize) {
    let start = buf as *const T as usize;
    (start, start + buf.len() * size_of::<T>())
}

/// Write the dirty lines of `buf` to memory, for a DMA to read it.
pub(crate) fn clean<T>(buf: *const [T]) {
    if let Some((first, end)) = maintained(buf) {
        clean_lines(first, end);
    }
}

/// [`clean`] of the `len` values at `ptr`.
pub(crate) fn clean_raw_parts<T>(ptr: *const T, len: usize) {
    clean(core::ptr::slice_from_raw_parts(ptr, len));
}

/// [`clean`] of one value.
pub(crate) fn clean_value<T>(value: *const T) {
    clean_raw_parts(value, 1);
}

/// Write the dirty lines of `buf` to memory, and drop `buf` from the cache: for a DMA to read it,
/// or to write it without dirty lines evicted over what it wrote.
pub(crate) fn clean_invalidate<T>(buf: *const [T]) {
    if let Some((first, end)) = maintained(buf) {
        clean_invalidate_lines(first, end);
    }
}

/// Drop `buf` from the cache after a DMA wrote it, so the CPU reads what it wrote (the core may
/// have fetched the lines again meanwhile).
///
/// A line `buf` only partly covers is shared with other data, which the CPU may have written
/// meanwhile: it is cleaned and invalidated rather than invalidated, which keeps what the CPU
/// wrote there, but writes back what the cache had of `buf`'s part of it over what the DMA
/// wrote, if the CPU wrote that line during the transfer. A buffer a DMA writes should therefore
/// start and end at a line (32 bytes), like [`CacheAligned`].
pub(crate) fn written<T>(buf: *const [T]) {
    if let Some((first, end)) = maintained(buf) {
        // The lines `buf` covers whole. None if `whole_start >= whole_end`.
        let (start, whole_end) = bytes(buf);
        let (whole_start, whole_end) = (start.next_multiple_of(LINE), whole_end & !(LINE - 1));
        // The lines it shares, at its start and end: none, or one each (which may be the same).
        clean_invalidate_lines(first, whole_start);
        clean_invalidate_lines(whole_end, end);
        // SAFETY: these lines are `buf`'s only, which the DMA wrote.
        unsafe { invalidate_lines(whole_start, whole_end) };
    }
}

/// [`written`] of the `len` values at `ptr`.
pub(crate) fn written_raw_parts<T>(ptr: *const T, len: usize) {
    written(core::ptr::slice_from_raw_parts(ptr, len));
}

/// [`written`] of one value.
pub(crate) fn written_value<T>(value: *const T) {
    written_raw_parts(value, 1);
}

/// `T` on D-cache lines of its own: memory a DMA writes, with the lines it is in to itself. What
/// the CPU writes next to it while the DMA runs can't be lost when it is dropped from the cache
/// (see [`written`]). Aligned to 4 bytes without the `dcache` feature.
pub(crate) type CacheAligned<T> = Aligned<LineAlign, T>;

/// Constructor of [`CacheAligned`], like [`Aligned`]'s: an alias of a type has none.
#[allow(non_snake_case)]
pub(crate) const fn CacheAligned<T>(value: T) -> CacheAligned<T> {
    Aligned(value)
}

/// A buffer of `N` bytes at a D-cache line, to read a small buffer into that doesn't start and end at
/// one, and copy it over after. The lines such a buffer shares with other data could lose what the
/// CPU writes there during the transfer, or what the DMA wrote (see [`written`]). `A` is the alignment
/// of the buffers. Holds no buffer without the `dcache` feature.
pub(crate) struct Bounce<const N: usize, A: Alignment>([CacheAligned<Aligned<A, [u8; N]>>; BOUNCE_BUFFERS]);

impl<const N: usize, A: Alignment> Bounce<N, A> {
    pub(crate) fn new() -> Self {
        Self([const { CacheAligned(Aligned([0; N])) }; BOUNCE_BUFFERS])
    }

    /// The buffer to read `buf`'s data into, and whether that is this one: this one, while the
    /// cache is on, if `buf` fits and doesn't start and end at a line.
    pub(crate) fn target<'b>(&'b mut self, buf: &'b mut Aligned<A, [u8]>) -> (&'b mut Aligned<A, [u8]>, bool) {
        let len = buf.len();
        if let Some(bounce) = self.0.first_mut()
            && enabled()
            && len <= N
            && (buf.as_ptr() as usize | len) % LINE != 0
        {
            let whole: &mut Aligned<A, [u8]> = &mut **bounce;
            return (&mut whole[..len], true);
        }
        (buf, false)
    }

    /// After the read: copies what it got to `buf`, if it went here.
    pub(crate) fn copy_out(&self, bounced: bool, buf: &mut Aligned<A, [u8]>) {
        if let Some(bounce) = self.0.first()
            && bounced
        {
            let len = buf.len();
            buf.copy_from_slice(&bounce[..len]);
        }
    }
}

/// With the `dcache` feature.
#[cfg(feature = "dcache")]
mod maintenance {
    use aligned::A32;
    use cortex_m::peripheral::SCB;

    use super::*;

    /// The alignment of a D-cache line.
    pub(crate) type LineAlign = A32;

    /// The buffers a [`Bounce`] holds.
    pub(super) const BOUNCE_BUFFERS: usize = 1;

    /// Whether the D-cache is on.
    pub(crate) fn enabled() -> bool {
        SCB::dcache_enabled()
    }

    /// The SCB, for its cache maintenance operations.
    fn scb() -> SCB {
        // SAFETY: only the cache maintenance operations are used, which are writes to write-only
        // registers.
        unsafe { cortex_m::Peripherals::steal() }.SCB
    }

    // The operations on the lines from `start` up to `end` (line addresses). cortex-m's operations
    // order themselves after the accesses before them, and what follows after them, and do nothing
    // for no lines.

    /// Write the dirty lines from `start` up to `end` to memory.
    pub(super) fn clean_lines(start: usize, end: usize) {
        scb().clean_dcache_by_address(start, end - start);
    }

    /// Write the dirty lines from `start` up to `end` to memory, and drop them.
    pub(super) fn clean_invalidate_lines(start: usize, end: usize) {
        scb().clean_invalidate_dcache_by_address(start, end - start);
    }

    /// Drop the lines from `start` up to `end` (none if that's before `start`), without writing
    /// them back.
    ///
    /// # Safety
    ///
    /// None of them may hold anything the CPU wrote and memory doesn't have yet.
    pub(super) unsafe fn invalidate_lines(start: usize, end: usize) {
        // SAFETY: the caller's.
        unsafe { scb().invalidate_dcache_by_address(start, end.saturating_sub(start)) };
    }

    /// For memory a bus master writes, whose transfer may be dropped before it's done.
    /// [`new`](Self::new) cleans and invalidates it before the transfer starts, and dropping the
    /// guard drops it from the cache again ([`written`]). Holds the range as integers, so a future
    /// holding it stays `Send`.
    pub(crate) struct DmaWrite {
        addr: usize,
        len: usize,
    }

    impl DmaWrite {
        /// Before the transfer writes `buf`.
        pub(crate) fn new<T>(buf: *mut [T]) -> Self {
            clean_invalidate(buf);
            let (addr, end) = bytes(buf);
            Self { addr, len: end - addr }
        }

        /// For a transfer that writes no memory.
        pub(crate) const fn none() -> Self {
            Self { addr: 0, len: 0 }
        }

        /// Once the bus master is done with the memory: drops it from the cache now, not when the
        /// guard is dropped. Does nothing the second time.
        pub(crate) fn finish(&mut self) {
            *self = Self::none();
        }
    }

    impl Drop for DmaWrite {
        fn drop(&mut self) {
            written_raw_parts(self.addr as *const u8, self.len);
        }
    }
}

/// Without the `dcache` feature: the same items, which do and hold nothing.
#[cfg(not(feature = "dcache"))]
mod maintenance {
    pub(crate) type LineAlign = aligned::A4;

    pub(super) const BOUNCE_BUFFERS: usize = 0;

    pub(crate) const fn enabled() -> bool {
        false
    }

    pub(super) fn clean_lines(_start: usize, _end: usize) {}

    pub(super) fn clean_invalidate_lines(_start: usize, _end: usize) {}

    pub(super) unsafe fn invalidate_lines(_start: usize, _end: usize) {}

    pub(crate) struct DmaWrite;

    impl DmaWrite {
        pub(crate) fn new<T>(_buf: *mut [T]) -> Self {
            Self
        }

        pub(crate) const fn none() -> Self {
            Self
        }

        pub(crate) fn finish(&mut self) {}
    }
}

#[cfg(test)]
mod tests {
    use aligned::A4;

    use super::*;

    #[cfg(feature = "dcache")]
    #[test]
    fn whole_lines() {
        assert_eq!(align_of::<CacheAligned<u8>>(), LINE);
        assert_eq!(size_of::<CacheAligned<[u8; 33]>>(), 2 * LINE);
        assert_eq!(size_of::<Bounce<512, A4>>(), 512);
    }

    #[cfg(not(feature = "dcache"))]
    #[test]
    fn no_overhead() {
        assert_eq!(size_of::<CacheAligned<[u32; 3]>>(), 12);
        assert_eq!(size_of::<Bounce<512, A4>>(), 0);
        assert_eq!(size_of::<DmaWrite>(), 0);
    }
}
