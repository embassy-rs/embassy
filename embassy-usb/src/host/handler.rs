//! USB host device enumeration helpers.
#![allow(missing_docs)]

use embassy_time::Timer;
use embassy_usb_driver::Speed;
use embassy_usb_driver::host::pipe::{self, IsIn, IsOut};
use embassy_usb_driver::host::{HostError, PipeError, SplitInfo, SplitSpeed, UsbPipe};

use crate::host::control::ControlPipeExt;
use crate::host::descriptor::{ConfigurationDescriptor, ConfigurationDescriptorChain, DeviceDescriptor, USBDescriptor};

/// How many times a descriptor read is re-attempted before its failure is
/// taken as the answer.
pub(crate) const DESCRIPTOR_RETRIES: u32 = 3;

/// Milliseconds between those attempts.
pub(crate) const DESCRIPTOR_RETRY_MS: u64 = 5;

/// Runs a descriptor read, re-attempting it a few times before taking a
/// failure as the answer.
///
/// Some devices STALL a descriptor read once and answer the identical
/// request milliseconds later — nothing about the request differs between
/// the two. Observed here on a USB gamepad (0428:4001), which refuses the
/// first configuration-descriptor read issued after it is addressed.
/// Linux's usbcore makes the same allowance for every descriptor read in
/// `usb_get_descriptor`, commented "some devices are flakey".
///
/// Safe in a way it would not be for a state-changing request: a
/// descriptor read is idempotent, and a control transfer restarts from
/// its SETUP, which clears a control endpoint's protocol stall (USB 2.0
/// §8.5.3.4) — so there is nothing left over from the failed attempt to
/// undo first. `SET_ADDRESS` and `SET_CONFIGURATION` deliberately do not
/// go through here: repeating one of those is not the same as issuing it
/// once.
///
/// A disconnect is returned immediately because the device is gone.
/// Retrying would start another transfer after detach, which cannot
/// meaningfully succeed and may remain pending depending on the host driver.
pub(crate) async fn retry_descriptor<T, E>(mut read: impl AsyncFnMut() -> Result<T, E>) -> Result<T, E>
where
    E: Copy + Into<HostError>,
{
    let mut retries = DESCRIPTOR_RETRIES;
    loop {
        match read().await {
            Ok(value) => return Ok(value),
            Err(e) => {
                if retries == 0 || matches!(e.into(), HostError::PipeError(PipeError::Disconnected)) {
                    return Err(e);
                }
                retries -= 1;
                Timer::after_millis(DESCRIPTOR_RETRY_MS).await;
            }
        }
    }
}

/// How a device's traffic reaches it on the bus.
///
/// Unifies the device speed with the optional split-transaction (or legacy
/// `PRE` prefix) routing. Illegal combinations (a high-speed device reached
/// through a TT or PRE) are unrepresentable: [`BusRoute::Translated`] wraps
/// a [`SplitInfo`] whose [`SplitSpeed`] only admits low or full speed.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum BusRoute {
    /// No bus-level translation. The device runs at its native speed and is
    /// addressed directly. Covers root-port devices and any device whose
    /// traffic is not re-clocked by an intermediate hub (high-speed device
    /// behind a high-speed hub, full-speed device behind a full-speed hub).
    Direct(Speed),

    /// The device is reached through a transaction translator on a
    /// high-speed controller (USB 2.0 §11.14), or via a legacy `PRE` prefix
    /// on a full-speed controller (USB 1.1 §11.8.6). The device's speed is
    /// recorded inside the [`SplitInfo`].
    Translated(SplitInfo),
}

impl BusRoute {
    /// Speed at which the target device operates.
    pub const fn device_speed(self) -> Speed {
        match self {
            BusRoute::Direct(s) => s,
            BusRoute::Translated(info) => match info.device_speed() {
                SplitSpeed::Low => Speed::Low,
                SplitSpeed::Full => Speed::Full,
            },
        }
    }

    /// Returns the [`SplitInfo`] describing TT/PRE routing, or `None` when
    /// the device is reached directly.
    pub const fn split(self) -> Option<SplitInfo> {
        match self {
            BusRoute::Direct(_) => None,
            BusRoute::Translated(info) => Some(info),
        }
    }
}

/// Whether `speed` is SuperSpeed or SuperSpeedPlus.
pub(crate) const fn is_super(speed: Speed) -> bool {
    matches!(speed, Speed::Super | Speed::SuperPlus)
}

/// EP0 max packet size for a device descriptor's `bMaxPacketSize0`, or
/// `None` if the value is illegal at `speed`. USB 2.0 §9.6.1 allows 8, 16,
/// 32 and 64; a SuperSpeed device reports the exponent 9, for 2^9 = 512 (USB 3.2),
/// which needs the `superspeed` feature.
pub(crate) const fn decode_max_packet_size0(speed: Speed, raw: u8) -> Option<u16> {
    match raw {
        8 | 16 | 32 | 64 if !is_super(speed) => Some(raw as u16),
        #[cfg(feature = "superspeed")]
        9 if is_super(speed) => Some(1 << raw),
        _ => None,
    }
}

/// Information obtained through preliminary enumeration.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct EnumerationInfo {
    /// Assigned device address.
    pub device_address: u8,
    /// How the device's traffic reaches it on the bus (speed + optional
    /// split-transaction / PRE-prefix routing).
    pub route: BusRoute,
    /// Parsed device descriptor.
    pub device_desc: DeviceDescriptor,
}

impl EnumerationInfo {
    /// Negotiated device speed.
    pub const fn speed(&self) -> Speed {
        self.route.device_speed()
    }

    /// EP0 max packet size. A SuperSpeed device descriptor holds its
    /// exponent, so the size is 2^`bMaxPacketSize0`.
    ///
    /// A `bMaxPacketSize0` that is illegal at this speed, which enumeration
    /// rejects, is returned as is.
    pub const fn max_packet_size0(&self) -> u16 {
        let raw = self.device_desc.max_packet_size0;
        match decode_max_packet_size0(self.speed(), raw) {
            Some(size) => size,
            None => raw as u16,
        }
    }

    /// Split-transaction routing, when this device is behind a hub that
    /// requires splits (HS host reaching LS/FS device through a HS hub, or
    /// FS host reaching LS device through a FS hub). `None` for a device
    /// reached directly.
    pub const fn split(&self) -> Option<SplitInfo> {
        self.route.split()
    }
}

impl EnumerationInfo {
    /// Retrieves the active device configuration, or sets the default if none is active.
    pub async fn active_config_or_set_default<'a, D: IsIn + IsOut, C: UsbPipe<pipe::Control, D>>(
        &self,
        channel: &mut C,
        cfg_desc_buf: &'a mut [u8],
    ) -> Result<ConfigurationDescriptorChain<'a>, HostError> {
        Ok(match channel.active_configuration_value().await? {
            Some(_) => self.get_active_configuration(channel, cfg_desc_buf).await?.unwrap(),
            None => {
                let default_cfg = self.get_configuration(0, channel, cfg_desc_buf).await?;
                channel.set_configuration(default_cfg.configuration_value).await?;
                default_cfg
            }
        })
    }

    /// Retrieves the active device configuration, or `None` if none is active.
    pub async fn get_active_configuration<'a, D: IsIn, C: UsbPipe<pipe::Control, D>>(
        &self,
        channel: &mut C,
        cfg_desc_buf: &'a mut [u8],
    ) -> Result<Option<ConfigurationDescriptorChain<'a>>, HostError> {
        let cfg_id = match channel.active_configuration_value().await? {
            Some(v) => v.into(),
            None => return Ok(None),
        };

        let mut index = None;
        let mut cfg_len = 0;
        for i in 0..self.device_desc.num_configurations {
            let cfg_desc_short = retry_descriptor(async || {
                channel
                    .request_descriptor::<ConfigurationDescriptor, { ConfigurationDescriptor::BUF_SIZE }>(i, false)
                    .await
            })
            .await?;

            if cfg_desc_short.configuration_value == cfg_id {
                if cfg_desc_short.total_len as usize > cfg_desc_buf.len() {
                    return Err(HostError::InsufficientMemory);
                }
                cfg_len = cfg_desc_short.total_len as usize;
                index.replace(i);
                break;
            }
        }

        let index = index.ok_or(HostError::Other("Active configuration not found on device"))?;
        let dest = &mut cfg_desc_buf[0..cfg_len];
        retry_descriptor(async || {
            channel
                .request_descriptor_bytes(ConfigurationDescriptor::DESC_TYPE, index, &mut *dest)
                .await
        })
        .await?;

        let cfg =
            ConfigurationDescriptorChain::try_from_slice(cfg_desc_buf).map_err(|_| HostError::InvalidDescriptor)?;
        Ok(Some(cfg))
    }

    /// Retrieve a device configuration by index.
    pub async fn get_configuration<'a, D: pipe::IsIn, C: UsbPipe<pipe::Control, D>>(
        &self,
        index: u8,
        channel: &mut C,
        cfg_desc_buf: &'a mut [u8],
    ) -> Result<ConfigurationDescriptorChain<'a>, HostError> {
        if index >= self.device_desc.num_configurations {
            return Err(HostError::InvalidDescriptor);
        }

        // Both reads below are retried, for the same reason the device
        // descriptor above them already is: some devices STALL a
        // descriptor read once and answer the identical request
        // milliseconds later. Leaving the configuration descriptor as
        // the only unretried read in enumeration means one such device
        // never enumerates at all, having already got past every step
        // that does allow for it.
        //
        // Observed on a USB gamepad (0428:4001), which STALLs the first
        // configuration-descriptor read issued after it is addressed and
        // then answers the same request on the next attempt. Linux's
        // usbcore makes the same allowance for every descriptor read in
        // `usb_get_descriptor`, commented "some devices are flakey".
        //
        // Retrying is safe here in a way it would not be for a
        // state-changing request: a descriptor read is idempotent, and a
        // control transfer restarts from its SETUP, which clears a
        // control endpoint's protocol stall (USB 2.0 §8.5.3.4) — so
        // there is no leftover state from the failed attempt to undo
        // first.
        let cfg_desc_short = retry_descriptor(async || {
            channel
                .request_descriptor::<ConfigurationDescriptor, { ConfigurationDescriptor::BUF_SIZE }>(index, false)
                .await
        })
        .await?;

        let total_len = cfg_desc_short.total_len as usize;
        if total_len > cfg_desc_buf.len() {
            return Err(HostError::InsufficientMemory);
        }
        let dest = &mut cfg_desc_buf[0..total_len];
        retry_descriptor(async || {
            channel
                .request_descriptor_bytes(ConfigurationDescriptor::DESC_TYPE, index, &mut *dest)
                .await
        })
        .await?;

        trace!(
            "Full Configuration Descriptor [{}]: {:?}",
            cfg_desc_short.total_len, dest
        );

        ConfigurationDescriptorChain::try_from_slice(dest).map_err(|_| HostError::InvalidDescriptor)
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum HandlerEvent<T> {
    NoChange,
    HandlerDisconnected,
    HandlerEvent(T),
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum RegisterError {
    NoSupportedInterface,
    InvalidDescriptor,
    HostError(HostError),
}

impl From<HostError> for RegisterError {
    fn from(value: HostError) -> Self {
        RegisterError::HostError(value)
    }
}

#[cfg(test)]
mod tests {
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};

    use embassy_time::{Duration, MockDriver};
    use embassy_usb_driver::host::{HostError, PipeError, SplitInfo, TimeoutConfig, UsbHostAllocator, UsbPipe, pipe};
    use embassy_usb_driver::{EndpointInfo, Speed};

    use super::{BusRoute, decode_max_packet_size0, retry_descriptor};
    use crate::host::{BusHandle, BusState, EnumerationError};

    /// Polls `fut` to completion, advancing the mock clock while it waits.
    fn run<F: Future>(fut: F) -> F::Output {
        let mut fut = pin!(fut);
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
                return v;
            }
            MockDriver::get().advance(Duration::from_millis(1));
        }
    }

    #[test]
    fn retry_descriptor_does_not_retry_disconnect() {
        // `PipeError`: callers that read with `control_in`.
        let mut calls = 0;
        let res: Result<(), PipeError> = run(retry_descriptor(async || {
            calls += 1;
            Err(PipeError::Disconnected)
        }));
        assert_eq!(res, Err(PipeError::Disconnected));
        assert_eq!(calls, 1);

        // `HostError`: callers that read with `request_descriptor`.
        let mut calls = 0;
        let res: Result<(), HostError> = run(retry_descriptor(async || {
            calls += 1;
            Err(HostError::PipeError(PipeError::Disconnected))
        }));
        assert_eq!(res, Err(HostError::PipeError(PipeError::Disconnected)));
        assert_eq!(calls, 1);
    }

    #[test]
    fn retry_descriptor_retries_stall() {
        let mut calls = 0;
        let res: Result<u8, PipeError> = run(retry_descriptor(async || {
            calls += 1;
            if calls == 1 { Err(PipeError::Stall) } else { Ok(7) }
        }));
        assert_eq!(res, Ok(7));
        assert_eq!(calls, 2);
    }

    #[test]
    fn max_packet_size0_follows_speed() {
        let superspeed = cfg!(feature = "superspeed").then_some(512);
        assert_eq!(decode_max_packet_size0(Speed::Super, 9), superspeed);
        assert_eq!(decode_max_packet_size0(Speed::SuperPlus, 9), superspeed);
        assert_eq!(decode_max_packet_size0(Speed::Super, 64), None);
        assert_eq!(decode_max_packet_size0(Speed::High, 64), Some(64));
        assert_eq!(decode_max_packet_size0(Speed::Full, 8), Some(8));
        assert_eq!(decode_max_packet_size0(Speed::High, 9), None);
    }

    /// A device whose `bMaxPacketSize0` is `first` in the 8-byte read of its
    /// device descriptor, and `full` in the full read.
    #[derive(Clone, Copy)]
    struct Device {
        first: u8,
        full: u8,
    }

    impl<'d> UsbHostAllocator<'d> for Device {
        type Pipe<T: pipe::Type, D: pipe::Direction> = Device;

        fn alloc_pipe<T: pipe::Type, D: pipe::Direction>(
            &self,
            _addr: u8,
            _endpoint: &EndpointInfo,
            _split: Option<SplitInfo>,
        ) -> Result<Self::Pipe<T, D>, HostError> {
            Ok(*self)
        }
    }

    impl<T: pipe::Type, D: pipe::Direction> UsbPipe<T, D> for Device {
        async fn control_in(&mut self, setup: &[u8; 8], buf: &mut [u8]) -> Result<usize, PipeError> {
            let max_packet_size0 = if buf.len() == 8 { self.first } else { self.full };
            let device = [18, 1, 0, 2, 0, 0, 0, max_packet_size0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
            let configuration = [9, 2, 9, 0, 0, 1, 0, 0x80, 50];
            let descriptor = if setup[3] == 1 { &device[..] } else { &configuration[..] };
            buf.copy_from_slice(&descriptor[..buf.len()]);
            Ok(buf.len())
        }

        async fn control_out(&mut self, _setup: &[u8; 8], _buf: &[u8]) -> Result<(), PipeError> {
            Ok(())
        }

        async fn request_in(&mut self, _buf: &mut [u8]) -> Result<usize, PipeError> {
            unreachable!()
        }

        async fn request_out(&mut self, _buf: &[u8], _ensure_transaction_end: bool) -> Result<(), PipeError> {
            unreachable!()
        }

        fn set_timeout(&mut self, _timeout: TimeoutConfig) {}

        fn reset_data_toggle(&mut self) {}
    }

    #[test]
    fn enumeration_rejects_illegal_max_packet_size0() {
        let enumerate = |speed, first, full| {
            let state = BusState::new();
            let alloc = Device { first, full };
            let bus = BusHandle { alloc, state: &state };
            run(bus.enumerate(BusRoute::Direct(speed), &mut [0; 64])).map(|(info, _)| info)
        };

        let mut info = enumerate(Speed::High, 64, 64).expect("legal device");
        assert_eq!(info.max_packet_size0(), 64);
        for (first, full) in [(9, 64), (64, 9), (64, 0)] {
            let res = enumerate(Speed::High, first, full);
            assert!(matches!(res, Err(EnumerationError::InvalidDescriptor)));
        }

        #[cfg(feature = "superspeed")]
        {
            let info = enumerate(Speed::Super, 9, 9).expect("legal device");
            assert_eq!(info.max_packet_size0(), 512);
            let res = enumerate(Speed::Super, 9, 64);
            assert!(matches!(res, Err(EnumerationError::InvalidDescriptor)));
        }

        // `EnumerationInfo` can also be made by hand.
        info.device_desc.max_packet_size0 = 0;
        assert_eq!(info.max_packet_size0(), 0);
    }
}
