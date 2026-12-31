//! Companion descriptors of endpoints.

use embassy_usb_driver::EndpointType;

use super::{
    DescriptorError, EndpointDescriptor, ExtendableDescriptor, RawDescriptorIterator, USBDescriptor,
    WritableDescriptor, descriptor_type,
};

impl RawDescriptorIterator<'_> {
    /// Returns the next descriptor, and advances past it, only if it is a valid `D`.
    pub fn next_if_descriptor<D: USBDescriptor>(&mut self) -> Option<D> {
        let mut ahead = self.clone();
        let (_, bytes) = ahead.next()?;
        let descriptor = D::try_from_bytes(bytes).ok()?;
        *self = ahead;
        Some(descriptor)
    }
}

impl EndpointDescriptor {
    /// Reads this endpoint's companions from the `descriptors` after it, advancing past them.
    pub(super) fn take_companions(&mut self, descriptors: &mut RawDescriptorIterator<'_>) {
        self.companion = descriptors.next_if_descriptor();
        if self.ep_type() == EndpointType::Isochronous
            && self.companion.is_some_and(|c| c.has_ssp_isochronous_companion())
        {
            self.ssp_isochronous_companion = descriptors.next_if_descriptor();
        }
    }
}

/// SuperSpeed Endpoint Companion descriptor (USB 3.2).
///
/// Follows each endpoint descriptor of a SuperSpeed device.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SuperSpeedEndpointCompanionDescriptor {
    /// The endpoint bursts up to `max_burst + 1` packets.
    pub max_burst: u8,
    /// Attribute bitmap: `MaxStreams` for a bulk endpoint, `Mult` and whether a SuperSpeedPlus
    /// companion follows for an isochronous one.
    pub attributes: u8,
    /// Bytes per service interval of a periodic endpoint.
    pub bytes_per_interval: u16,
}

impl SuperSpeedEndpointCompanionDescriptor {
    /// Whether a SuperSpeedPlus isochronous endpoint companion follows the companion of an
    /// isochronous endpoint (bit 7 of `bmAttributes`).
    pub const fn has_ssp_isochronous_companion(&self) -> bool {
        self.attributes & 0x80 != 0
    }
}

impl ExtendableDescriptor for SuperSpeedEndpointCompanionDescriptor {
    const MIN_LEN: u8 = 6;
}

impl USBDescriptor for SuperSpeedEndpointCompanionDescriptor {
    const BUF_SIZE: usize = Self::MIN_LEN as usize;
    const DESC_TYPE: u8 = descriptor_type::SUPERSPEED_ENDPOINT_COMPANION;
    type Error = DescriptorError;

    fn try_from_bytes(bytes: &[u8]) -> Result<Self, Self::Error> {
        Self::match_bytes(bytes)?;
        Ok(Self {
            max_burst: bytes[2],
            attributes: bytes[3],
            bytes_per_interval: u16::from_le_bytes([bytes[4], bytes[5]]),
        })
    }
}

impl WritableDescriptor for SuperSpeedEndpointCompanionDescriptor {
    fn write_to_bytes(&self, bytes: &mut [u8]) -> Result<usize, Self::Error> {
        Self::prepare_bytes(bytes, Self::MIN_LEN)?;
        bytes[2] = self.max_burst;
        bytes[3] = self.attributes;
        [bytes[4], bytes[5]] = self.bytes_per_interval.to_le_bytes();
        Ok(bytes[0] as usize)
    }
}

/// SuperSpeedPlus Isochronous Endpoint Companion descriptor (USB 3.2).
///
/// Follows the SuperSpeed Endpoint Companion descriptor that announces it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SuperSpeedPlusIsochronousEndpointCompanionDescriptor {
    /// Bytes per service interval.
    pub bytes_per_interval: u32,
}

impl ExtendableDescriptor for SuperSpeedPlusIsochronousEndpointCompanionDescriptor {
    const MIN_LEN: u8 = 8;
}

impl USBDescriptor for SuperSpeedPlusIsochronousEndpointCompanionDescriptor {
    const BUF_SIZE: usize = Self::MIN_LEN as usize;
    const DESC_TYPE: u8 = descriptor_type::SUPERSPEEDPLUS_ISOCHRONOUS_ENDPOINT_COMPANION;
    type Error = DescriptorError;

    fn try_from_bytes(bytes: &[u8]) -> Result<Self, Self::Error> {
        Self::match_bytes(bytes)?;
        Ok(Self {
            bytes_per_interval: u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
        })
    }
}

#[cfg(test)]
mod test {
    use embassy_usb_driver::Speed;
    use heapless::Vec;

    use super::*;
    use crate::host::descriptor::{ConfigurationDescriptorChain, DescriptorVisitor, InterfaceDescriptorChain};

    /// An endpoint takes the SuperSpeed companion that follows it, on both
    /// walks.
    #[test]
    fn endpoints_take_their_companion() {
        const BUF: [u8; 38] = [
            9, 2, 38, 0, 1, 1, 0, 0x80, 50, // configuration
            9, 4, 0, 0, 2, 0xff, 0, 0, 0, // interface with two endpoints
            7, 5, 0x81, 2, 0, 4, 0, // bulk IN, 1024 bytes
            6, 0x30, 15, 4, 0, 0, // companion, bMaxBurst 15, MaxStreams 4
            7, 5, 0x02, 2, 0, 4, 0, // bulk OUT without a companion
        ];
        let cfg = ConfigurationDescriptorChain::try_from_slice(&BUF).expect("configuration parses");
        let iface = cfg.iter_interface().next().expect("one interface");
        let companion = SuperSpeedEndpointCompanionDescriptor {
            max_burst: 15,
            attributes: 4,
            bytes_per_interval: 0,
        };
        let companions: Vec<_, 2> = iface.iter_endpoints().map(|e| e.companion).collect();
        assert_eq!(companions.as_slice(), &[Some(companion), None]);
        let info = iface
            .iter_endpoints()
            .next()
            .expect("bulk IN")
            .endpoint_info(Speed::Super);
        assert_eq!(info.max_burst, 15);

        // The companion belongs to its endpoint, so `on_other` never sees it.
        struct Companions(Vec<Option<SuperSpeedEndpointCompanionDescriptor>, 2>);
        impl<'a> DescriptorVisitor<'a> for Companions {
            type Error = ();
            fn on_endpoint(&mut self, _: &InterfaceDescriptorChain<'a>, e: &EndpointDescriptor) -> bool {
                self.0.push(e.companion).is_ok()
            }
            fn on_other(&mut self, _: Option<&InterfaceDescriptorChain<'a>>, raw: &[u8]) -> Result<bool, ()> {
                if raw[1] == descriptor_type::SUPERSPEED_ENDPOINT_COMPANION {
                    Err(())
                } else {
                    Ok(true)
                }
            }
        }
        let mut visitor = Companions(Vec::new());
        assert!(cfg.visit_descriptors(&mut visitor).is_ok());
        assert_eq!(visitor.0.as_slice(), &[Some(companion), None]);
    }

    /// `max_burst` comes from the companion, but only at SuperSpeed.
    #[test]
    fn endpoint_info_has_max_burst_only_at_superspeed() {
        const BULK_IN: [u8; 7] = [7, 5, 0x81, 2, 0, 4, 0];
        let mut endpoint = EndpointDescriptor::try_from_bytes(&BULK_IN).expect("endpoint parses");
        assert_eq!(endpoint.endpoint_info(Speed::Super).max_burst, 0);

        endpoint.companion = Some(SuperSpeedEndpointCompanionDescriptor {
            max_burst: 15,
            attributes: 0,
            bytes_per_interval: 0,
        });
        assert_eq!(endpoint.endpoint_info(Speed::Super).max_burst, 15);
        assert_eq!(endpoint.endpoint_info(Speed::SuperPlus).max_burst, 15);
        assert_eq!(endpoint.endpoint_info(Speed::High).max_burst, 0);
    }

    /// The companions of each endpoint, on both walks, which must agree.
    fn companions<const N: usize>(buf: &[u8]) -> ([EndpointDescriptor; N], Vec<u8, 8>) {
        struct Visitor(Vec<EndpointDescriptor, 4>, Vec<u8, 8>);
        impl<'a> DescriptorVisitor<'a> for Visitor {
            type Error = ();
            fn on_endpoint(&mut self, _: &InterfaceDescriptorChain<'a>, e: &EndpointDescriptor) -> bool {
                self.0.push(*e).is_ok()
            }
            fn on_other(&mut self, _: Option<&InterfaceDescriptorChain<'a>>, raw: &[u8]) -> Result<bool, ()> {
                self.1.push(raw[1]).map_err(|_| ())?;
                Ok(true)
            }
        }
        let cfg = ConfigurationDescriptorChain::try_from_slice(buf).expect("configuration parses");
        let mut visitor = Visitor(Vec::new(), Vec::new());
        assert!(cfg.visit_descriptors(&mut visitor).is_ok());
        let iface = cfg.iter_interface().next().expect("one interface");
        let walked: Vec<_, 4> = iface.iter_endpoints().collect();
        assert_eq!(walked, visitor.0);
        (walked.as_slice().try_into().expect("endpoint count"), visitor.1)
    }

    /// An isochronous endpoint takes the SuperSpeedPlus companion that its SuperSpeed companion
    /// announces.
    #[test]
    fn isochronous_endpoints_take_their_ssp_companion() {
        const BUF: [u8; 86] = [
            9, 2, 86, 0, 1, 1, 0, 0x80, 50, // configuration
            9, 4, 0, 0, 4, 0xff, 0, 0, 0, // interface with four endpoints
            7, 5, 0x81, 1, 0, 4, 1, // isochronous IN
            6, 0x30, 15, 0x80, 1, 0, // companion, announces a SuperSpeedPlus one
            8, 0x31, 0, 0, 0x00, 0x80, 0x01, 0x00, // 98304 bytes per interval
            7, 5, 0x82, 1, 0, 4, 1, // isochronous IN
            6, 0x30, 15, 0x80, 0, 4, // companion, announces one that is missing
            7, 5, 0x83, 1, 0, 4, 1, // isochronous IN
            6, 0x30, 15, 0x00, 0, 4, // companion, announces none
            7, 5, 0x04, 2, 0, 4, 0, // bulk OUT
            6, 0x30, 15, 0x80, 0, 0, // companion with the flag, reserved on bulk
            8, 0x31, 0, 0, 0x00, 0x80, 0x01, 0x00, // not for a bulk endpoint
        ];
        let (eps, other) = companions::<4>(&BUF);
        let ssp = SuperSpeedPlusIsochronousEndpointCompanionDescriptor {
            bytes_per_interval: 98304,
        };
        assert_eq!(
            eps.map(|ep| ep.ssp_isochronous_companion),
            [Some(ssp), None, None, None]
        );
        assert_eq!(
            other.as_slice(),
            &[descriptor_type::SUPERSPEEDPLUS_ISOCHRONOUS_ENDPOINT_COMPANION]
        );
    }

    /// A SuperSpeedPlus companion that isn't announced is left to `on_other`.
    #[test]
    fn unannounced_ssp_companion_is_not_taken() {
        const BUF: [u8; 39] = [
            9, 2, 39, 0, 1, 1, 0, 0x80, 50, // configuration
            9, 4, 0, 0, 1, 0xff, 0, 0, 0, // interface with one endpoint
            7, 5, 0x81, 1, 0, 4, 1, // isochronous IN
            6, 0x30, 15, 0x00, 0, 4, // companion, announces none
            8, 0x31, 0, 0, 0x00, 0x80, 0x01, 0x00, // 98304 bytes per interval
        ];
        let ([ep], other) = companions::<1>(&BUF);
        assert_eq!(ep.ssp_isochronous_companion, None);
        assert_eq!(
            other.as_slice(),
            &[descriptor_type::SUPERSPEEDPLUS_ISOCHRONOUS_ENDPOINT_COMPANION]
        );
    }

    /// `next_if_descriptor` takes the next descriptor only when it is a valid one of that type.
    #[test]
    fn next_if_descriptor_takes_only_a_match() {
        const BUF: [u8; 17] = [
            7, 5, 0x81, 2, 0, 4, 0, // endpoint
            6, 0x30, 15, 4, 0, 0, // companion
            4, 0x30, 15, 4, // companion that is too short
        ];
        type Companion = SuperSpeedEndpointCompanionDescriptor;
        let mut descriptors = RawDescriptorIterator::new(&BUF);
        assert_eq!(descriptors.next_if_descriptor::<Companion>(), None);
        let endpoint = descriptors.next_if_descriptor::<EndpointDescriptor>();
        assert_eq!(endpoint.map(|endpoint| endpoint.endpoint_address), Some(0x81));
        let companion = Companion {
            max_burst: 15,
            attributes: 4,
            bytes_per_interval: 0,
        };
        assert_eq!(descriptors.next_if_descriptor(), Some(companion));
        assert_eq!(descriptors.next_if_descriptor::<Companion>(), None);
        assert_eq!(descriptors.next(), Some((13, &BUF[13..])));
    }
}
