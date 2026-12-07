//! The configuration descriptor of a high-speed device at both speeds.
//!
//! A high-speed device can also run at full speed, when the host or a hub on the way doesn't do
//! high speed. USB 2.0 §9.2.6.6 requires it to report the configuration for the speed the bus runs
//! at in `GET_DESCRIPTOR(CONFIGURATION)`, and the one for the other speed in
//! `GET_DESCRIPTOR(OTHER_SPEED_CONFIGURATION)`.
//!
//! The two differ only in the `wMaxPacketSize` and `bInterval` of some endpoint descriptors, at
//! the same offsets. So the device keeps one configuration descriptor, built for high speed, and
//! next to it the full-speed values of the fields that differ. Exchanging them, with [`swap`],
//! turns the descriptor into the one for the other speed.

use crate::descriptor::OTHER_SPEED_FIELDS_LEN;

/// Exchanges the endpoint fields in `config_descriptor` with the ones in `other_speed_fields`.
///
/// Each record in `other_speed_fields` is the offset of an endpoint descriptor, then its
/// `wMaxPacketSize` and `bInterval` for the other speed, as written by
/// [`DescriptorWriter::other_speed_fields`](crate::descriptor::DescriptorWriter::other_speed_fields).
/// Swapping twice gives the original back.
pub(crate) fn swap(config_descriptor: &mut [u8], other_speed_fields: &mut [u8]) {
    for record in other_speed_fields.chunks_exact_mut(OTHER_SPEED_FIELDS_LEN) {
        let offset = usize::from(u16::from_le_bytes([record[0], record[1]]));
        // `wMaxPacketSize` and `bInterval` are at offsets 4..7 of the endpoint descriptor.
        config_descriptor[offset + 4..offset + 7].swap_with_slice(&mut record[2..]);
    }
}
