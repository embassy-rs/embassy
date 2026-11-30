//! STM32U5 SRAM4
//! 
use embassy_hal_internal::Peri;

use crate::_generated::MEMORY_REGION_SRAM4;
use crate::peripherals::SRAM4 as _SRAM4;

/// SRAM4 for when it's not part of the contiguous SRAM (STM32U5) 
pub struct SRAM4 {}

impl SRAM4 {
    /// Setup SRAM4
    pub fn new(_sram4: Peri<'static, _SRAM4>) -> Self {
        Self {  }
    }

    /// Get a raw pointer to the usable region of SRAM4
    pub fn as_mut_ptr(&self) -> *mut u8 {
        MEMORY_REGION_SRAM4.start as *mut u8
    }

    /// Get the size of the usable region of SRAM4 in bytes
    pub fn size(&self) -> usize {
        MEMORY_REGION_SRAM4.len()
    }
}