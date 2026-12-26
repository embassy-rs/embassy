//! eUSB2 companion descriptor of isochronous endpoints.

use embassy_usb_driver::{EndpointInfo, EndpointType, Eusb2IsochronousEndpointCompanionInfo, Speed};

use super::{
    DescriptorError, EndpointDescriptor, ExtendableDescriptor, RawDescriptorIterator, USBDescriptor, descriptor_type,
};

impl EndpointDescriptor {
    /// Reads this endpoint's eUSB2 companion from the `descriptors` after it. It may be anywhere
    /// before the next endpoint or interface.
    pub(super) fn take_eusb2_companion(&mut self, descriptors: &RawDescriptorIterator<'_>) {
        if self.ep_type() == EndpointType::Isochronous && self.max_packet_size == 0 {
            self.eusb2_isochronous_companion = descriptors
                .clone()
                .take_while(|(_, bytes)| {
                    !matches!(
                        bytes.get(1),
                        Some(&descriptor_type::ENDPOINT | &descriptor_type::INTERFACE)
                    )
                })
                .find_map(|(_, bytes)| Eusb2IsochronousEndpointCompanionDescriptor::try_from_bytes(bytes).ok());
        }
    }

    /// Sets the eUSB2 companion of `info`, which only applies at high speed.
    pub(super) fn set_eusb2_companion_info(&self, info: &mut EndpointInfo, speed: Speed) {
        info.eusb2_isochronous_companion = self
            .eusb2_isochronous_companion
            .filter(|_| speed == Speed::High)
            .map(|c| Eusb2IsochronousEndpointCompanionInfo {
                max_packet_size: c.max_packet_size,
                bytes_per_interval: c.bytes_per_interval,
            });
    }
}

/// eUSB2 Isochronous Endpoint Companion descriptor (USB 2.0 Double Isochronous IN Bandwidth ECN,
/// and eUSB2V2).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Eusb2IsochronousEndpointCompanionDescriptor {
    /// Maximum packet size, in place of the endpoint descriptor's 0.
    pub max_packet_size: u16,
    /// Bytes per service interval.
    pub bytes_per_interval: u32,
}

impl ExtendableDescriptor for Eusb2IsochronousEndpointCompanionDescriptor {
    const MIN_LEN: u8 = 8;
}

impl USBDescriptor for Eusb2IsochronousEndpointCompanionDescriptor {
    const BUF_SIZE: usize = Self::MIN_LEN as usize;
    const DESC_TYPE: u8 = descriptor_type::EUSB2_ISOCHRONOUS_ENDPOINT_COMPANION;
    type Error = DescriptorError;

    fn try_from_bytes(bytes: &[u8]) -> Result<Self, Self::Error> {
        Self::match_bytes(bytes)?;
        Ok(Self {
            max_packet_size: u16::from_le_bytes([bytes[2], bytes[3]]),
            bytes_per_interval: u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
        })
    }
}

#[cfg(test)]
mod test {
    use super::super::test::companions;
    use super::*;

    /// A high-speed isochronous endpoint without a packet size takes the eUSB2 companion before the
    /// next endpoint, and reports its packet size and `dwBytesPerInterval`.
    #[test]
    fn isochronous_endpoints_take_their_eusb2_companion() {
        const BUF: [u8; 75] = [
            9, 2, 75, 0, 1, 1, 0, 0x80, 50, // configuration
            9, 4, 0, 0, 4, 0xff, 0, 0, 0, // interface with four endpoints
            7, 5, 0x81, 1, 0, 0, 1, // isochronous IN, wMaxPacketSize 0, without a companion
            7, 5, 0x82, 1, 0, 0, 1, // isochronous IN, wMaxPacketSize 0
            5, 0x25, 1, 0, 0, // class-specific endpoint descriptor
            8, 0x12, 0, 4, 0x00, 0x18, 0x00, 0x00, // 1024 bytes, 6144 bytes per interval
            7, 5, 0x83, 1, 0, 4, 1, // isochronous IN, 1024 bytes
            8, 0x12, 0, 4, 0x00, 0x18, 0x00, 0x00, // not for an endpoint with a packet size
            7, 5, 0x04, 1, 0, 0, 1, // isochronous OUT, wMaxPacketSize 0
            8, 0x12, 0, 4, 0x00, 0x18, 0x00, 0x00, // 1024 bytes, 6144 bytes per interval
        ];
        let (eps, other) = companions::<4>(&BUF);
        let eusb2 = Eusb2IsochronousEndpointCompanionDescriptor {
            max_packet_size: 1024,
            bytes_per_interval: 6144,
        };
        assert_eq!(
            eps.map(|ep| ep.eusb2_isochronous_companion),
            [None, Some(eusb2), None, Some(eusb2)]
        );
        let infos = eps.map(|ep| ep.endpoint_info(Speed::High));
        assert_eq!(infos.map(|info| info.max_bytes_per_interval()), [0, 6144, 1024, 6144]);
        let expected = Eusb2IsochronousEndpointCompanionInfo {
            max_packet_size: 1024,
            bytes_per_interval: 6144,
        };
        assert_eq!(
            infos.map(|info| info.eusb2_isochronous_companion),
            [None, Some(expected), None, Some(expected)]
        );
        // The endpoint's own packet size stays 0, so drivers without support refuse it.
        assert_eq!(infos.map(|info| info.max_packet_size), [0, 0, 1024, 0]);
        // Nothing else is consumed while looking for it.
        assert_eq!(other.as_slice(), &[0x25, 0x12, 0x12, 0x12]);
    }
}
