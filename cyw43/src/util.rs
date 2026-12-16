#![allow(unused)]

use core::{mem, ops, ptr, slice};

use aligned::{A4, Aligned, Alignment};
use embassy_time::{Duration, Ticker};

use crate::WithContext;

/// Defines a `repr(u8)` enum and implements a `from()` associated function to instantiate it from
/// a `u8`, defaulting to the variant decorated with `#[default]`.
macro_rules! enum_from_u8 {
    (
        $( #[$enum_attr:meta] )*
        enum $enum:ident {
            // NOTE: The default variant must be the first variant.
            // Additionally, the `#[default]` attribute must be placed before any other attributes
            // on the variant, to avoid a parsing ambiguity.
            #[default]
            $( #[$default_variant_attr:meta] )*
            $default_variant:ident = $default_value:literal,
            $(
                $( #[$variant_attr:meta] )*
                $variant:ident = $value:literal
            ),+
            $(,)?
        }
    ) => {
        $( #[$enum_attr] )*
        #[repr(u8)]
        pub enum $enum {
            $( #[$default_variant_attr] )*
            $default_variant = $default_value,
            $(
                $( #[$variant_attr] )*
                $variant = $value
            ),+
        }

        impl $enum {
            pub fn from(value: u8) -> Self {
                match value {
                    $default_value => Self::$default_variant,
                    $( $value => Self::$variant ),+,
                    _ => Self::$default_variant,
                }
            }
        }
    };
}
pub(crate) use enum_from_u8;

pub(crate) fn is_aligned(a: u32, x: u32) -> bool {
    (a & (x - 1)) == 0
}

pub(crate) fn round_down(x: u32, a: u32) -> u32 {
    debug_assert!(a.is_power_of_two());

    x & !(a - 1)
}

pub(crate) fn round_up(x: u32, a: u32) -> u32 {
    debug_assert!(a.is_power_of_two());

    (x + (a - 1)) & !(a - 1)
}

pub(crate) async fn try_until(mut func: impl AsyncFnMut() -> bool, duration: Duration) -> crate::Result<()> {
    let tick = Duration::from_millis(1);
    let mut ticker = Ticker::every(tick);
    let ticks = duration.as_ticks() / tick.as_ticks();

    for _ in 0..ticks {
        if func().await {
            return Ok(());
        }

        ticker.next().await;
    }

    Err(crate::Error)
}

/// Buffer with space for a cmd
pub struct WriteBuffer {
    buf: Aligned<A4, [u8]>,
}

impl WriteBuffer {
    pub fn new(buf: &mut Aligned<A4, [u8]>) -> &mut Self {
        unsafe { &mut *(buf as *mut Aligned<A4, [u8]> as *mut Self) }
    }

    pub fn cmd(&mut self) -> &mut [u8] {
        &mut self.buf[..4]
    }

    pub fn buf(&mut self) -> &mut [u8] {
        &mut self.buf[4..]
    }

    pub fn cmd_buf(&self) -> &Aligned<A4, [u8]> {
        &self.buf
    }
}

impl ops::Index<ops::RangeTo<usize>> for WriteBuffer {
    type Output = Self;

    fn index(&self, mut range: ops::RangeTo<usize>) -> &Self::Output {
        range.end += 4;

        unsafe { &*(&self.buf[range] as *const Aligned<A4, [u8]> as *const [u8] as *const WriteBuffer) }
    }
}

impl ops::IndexMut<ops::RangeTo<usize>> for WriteBuffer {
    fn index_mut(&mut self, mut range: ops::RangeTo<usize>) -> &mut Self::Output {
        range.end += 4;

        unsafe { &mut *(&mut self.buf[range] as *mut Aligned<A4, [u8]> as *mut [u8] as *mut WriteBuffer) }
    }
}

// nvram text processing

const fn is_ws(b: u8) -> bool {
    // NOTE: str::trim_end() trims Unicode whitespace; this trims ASCII only.
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

const fn put(out: &mut [u8], n: usize, b: u8) {
    if n < out.len() {
        out[n] = b;
    }
}

/// Convert an nvram text file to the blob the chip takes: strip `#` comments and trailing
/// whitespace, drop empty lines, NUL-terminate each line and end with a double NUL.
///
/// Writes as much of the blob as fits in `out` and returns its full length.
const fn nvram_process(input: &[u8], out: &mut [u8]) -> usize {
    let mut n = 0;
    let mut i = 0;
    while i < input.len() {
        let mut eol = i;
        while eol < input.len() && input[eol] != b'\n' {
            eol += 1;
        }

        let mut end = i;
        while end < eol && input[end] != b'#' {
            end += 1;
        }
        while end > i && is_ws(input[end - 1]) {
            end -= 1;
        }

        if end > i {
            while i < end {
                put(out, n, input[i]);
                n += 1;
                i += 1;
            }
            put(out, n, 0);
            n += 1;
        }
        i = eol + 1;
    }
    put(out, n, 0);
    put(out, n + 1, 0);
    n + 2
}

/// Length of the blob [`nvram_render`] makes from `input`. Used by [`nvram_bytes!`](crate::nvram_bytes).
pub const fn nvram_output_len(input: &[u8]) -> usize {
    nvram_process(input, &mut [])
}

/// Convert an nvram text file to the blob the chip takes. `N` must be [`nvram_output_len`] of
/// `input`. Used by [`nvram_bytes!`](crate::nvram_bytes).
pub const fn nvram_render<const N: usize>(input: &[u8]) -> [u8; N] {
    let mut out = [0u8; N];
    core::assert!(nvram_process(input, &mut out) == N);
    out
}
