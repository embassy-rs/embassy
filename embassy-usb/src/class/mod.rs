//! Implementations of well-known USB classes.

pub mod bth;
pub mod ccid;
pub mod cdc_acm;
pub mod cdc_ecm;
pub mod cdc_ncm {
    //! CDC NCM (Ethernet over USB) class.
    #[cfg(feature = "device-base")]
    pub mod device;
}
pub mod cmsis_dap_v2 {
    //! CMSIS-DAP v2 class.
    #[cfg(feature = "device-base")]
    pub mod device;
}
pub mod dfu {
    //! Device Firmware Upgrade (DFU) class.
    #[cfg(feature = "device-base")]
    pub mod device;
}
pub mod gip {
    //! Xbox Gaming Input Protocol (GIP) class.
    #[cfg(feature = "host")]
    pub mod host;
}
pub mod gud {
    //! GUD (Generic USB Display) class.
    #[cfg(feature = "device-base")]
    pub mod device;
}
pub mod hid;
pub mod hub {
    //! USB hub class.
    #[cfg(feature = "host")]
    pub mod host;
}
pub mod midi;
pub mod msc;
pub mod mtp;
pub mod printer;
pub mod uac;
pub mod usbtmc;
pub mod uvc {
    //! USB Video Class (UVC).
    #[cfg(feature = "device-base")]
    pub mod device;
}
pub mod vcp {
    //! Vendor-specific serial (VCP) adapters.
    #[cfg(feature = "host")]
    pub mod host;
}
pub mod vendor;
pub mod web_usb {
    //! WebUSB class.
    #[cfg(all(feature = "device-base", feature = "webusb"))]
    pub mod device;
}

#[cfg(feature = "device-base")]
#[allow(dead_code)]
pub(crate) async fn read_packet<E: crate::driver::EndpointOut>(
    ep: &mut E,
    buf: &mut [u8],
) -> Result<usize, crate::driver::EndpointError> {
    let cap = buf.len().min(ep.info().max_packet_size as usize);
    ep.read_transfer(&mut buf[..cap]).await
}

/// Converts the error of an endpoint operation that can't overflow into
/// [`EndpointDisabledError`](crate::driver::EndpointDisabledError).
#[cfg(feature = "device-base")]
pub(crate) trait NoOverflow<T> {
    /// Panics on [`EndpointError::BufferOverflow`](crate::driver::EndpointError::BufferOverflow).
    /// Use it for writes to bulk and interrupt endpoints, and for writes of at most
    /// `max_packet_size` bytes to isochronous endpoints.
    fn no_overflow(self) -> Result<T, crate::driver::EndpointDisabledError>;
}

#[cfg(feature = "device-base")]
impl<T> NoOverflow<T> for Result<T, crate::driver::EndpointError> {
    fn no_overflow(self) -> Result<T, crate::driver::EndpointDisabledError> {
        self.map_err(|e| match e {
            crate::driver::EndpointError::Disabled => crate::driver::EndpointDisabledError,
            _ => unreachable!("endpoint operation can't overflow"),
        })
    }
}

#[cfg(feature = "device-base")]
#[allow(dead_code)]
pub(crate) async fn write_packet<E: crate::driver::EndpointIn>(
    ep: &mut E,
    buf: &[u8],
) -> Result<(), crate::driver::EndpointError> {
    if buf.len() > ep.info().max_packet_size as usize {
        return Err(crate::driver::EndpointError::BufferOverflow);
    }
    ep.write_transfer(buf, false).await?;
    Ok(())
}
