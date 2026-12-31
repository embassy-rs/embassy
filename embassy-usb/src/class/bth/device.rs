//! Bluetooth Host Controller Interface (HCI) over USB device implementation.
//!
//! Conforms to Bluetooth Core Specification (v5.4, Vol 4, Part B: USB Transport Layer).
//!
//! A Bluetooth USB dongle or controller exposes:
//! - **Control Endpoint (EP0):** Receives HCI Commands from host via Class-Specific setup requests (`bRequest = 0x00`).
//! - **Interrupt IN Endpoint:** Sends HCI Events from controller to host.
//! - **Bulk OUT Endpoint:** Receives ACL Data packets from host.
//! - **Bulk IN Endpoint:** Sends ACL Data packets from controller to host.

use core::cell::RefCell;
use core::mem::MaybeUninit;

use embassy_sync::blocking_mutex::CriticalSectionMutex;
use embassy_sync::waitqueue::WakerRegistration;

use crate::class::read_packet;
use crate::control::{OutResponse, Recipient, Request, RequestType};
use crate::descriptor::{SynchronizationType, UsageType};
use crate::driver::{Driver, Endpoint, EndpointError, EndpointIn, EndpointInterval, EndpointType};
use crate::types::{InterfaceNumber, StringIndex};
use crate::{Builder, EndpointOptions, Handler};

/// USB Class code for Wireless Controller.
pub const USB_CLASS_WIRELESS_CONTROLLER: u8 = 0xE0;

/// USB Subclass code for RF Controller.
pub const USB_SUBCLASS_RF_CONTROLLER: u8 = 0x01;

/// USB Protocol code for Bluetooth Primary Controller (HCI).
pub const USB_PROTOCOL_BLUETOOTH_PRIMARY: u8 = 0x01;

/// CCID/HCI command setup request code (`bRequest = 0x00`).
pub const HCI_REQ_SEND_COMMAND: u8 = 0x00;

/// Maximum standard HCI command length (2 bytes opcode + 1 byte param length + up to 255 params).
pub const MAX_HCI_COMMAND_LEN: usize = 258;

/// Configuration for the Bluetooth HCI device class.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Config<'d> {
    /// Maximum packet size for HCI event interrupt endpoint (typically 16 or 64).
    pub max_packet_size_event: u16,
    /// Polling interval for HCI event interrupt endpoint in milliseconds (typically 1 ms).
    pub poll_interval_ms: u8,
    /// Optional interface string description.
    pub interface_name: Option<&'d str>,
    /// Options for the ACL data bulk OUT endpoint, which receives the data the host sends.
    pub acl_out_endpoint_options: EndpointOptions,
    /// Options for the ACL data bulk IN endpoint, which sends data to the host.
    pub acl_in_endpoint_options: EndpointOptions,
    /// Whether to add the interface for synchronous (SCO) voice data.
    ///
    /// Windows does not start an adapter without it. It takes an isochronous IN and an isochronous
    /// OUT endpoint. The class does not transfer voice data, so the controller must not report
    /// support for SCO links.
    pub sco_interface: bool,
}

impl<'d> Default for Config<'d> {
    fn default() -> Self {
        Self {
            max_packet_size_event: 64,
            poll_interval_ms: 1,
            interface_name: Some("Bluetooth HCI"),
            acl_out_endpoint_options: EndpointOptions::new(),
            acl_in_endpoint_options: EndpointOptions::new(),
            sco_interface: true,
        }
    }
}

struct SharedCmd {
    buf: [u8; MAX_HCI_COMMAND_LEN],
    len: usize,
    ready: bool,
    waker: WakerRegistration,
}

impl SharedCmd {
    const fn new() -> Self {
        Self {
            buf: [0u8; MAX_HCI_COMMAND_LEN],
            len: 0,
            ready: false,
            waker: WakerRegistration::new(),
        }
    }
}

/// State for the Bluetooth HCI device class.
pub struct State<'d> {
    control: MaybeUninit<Control<'d>>,
    shared: CriticalSectionMutex<RefCell<SharedCmd>>,
}

impl<'d> Default for State<'d> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'d> State<'d> {
    /// Create a new `State`.
    pub const fn new() -> Self {
        Self {
            control: MaybeUninit::uninit(),
            shared: CriticalSectionMutex::new(RefCell::new(SharedCmd::new())),
        }
    }
}

struct Control<'d> {
    iface_number: InterfaceNumber,
    iface_string: Option<StringIndex>,
    shared: &'d CriticalSectionMutex<RefCell<SharedCmd>>,
}

impl<'d> Handler for Control<'d> {
    fn get_string(&mut self, index: StringIndex, _lang_id: u16) -> Option<&str> {
        if self.iface_string == Some(index) {
            Some("Bluetooth HCI")
        } else {
            None
        }
    }

    fn control_out(&mut self, req: Request, buf: &[u8]) -> Option<OutResponse> {
        // Hosts address the commands to the device, or to the interface in a composite device.
        let is_recipient = match req.recipient {
            Recipient::Device => true,
            Recipient::Interface => req.index == self.iface_number.0 as u16,
            _ => false,
        };
        if req.request_type == RequestType::Class && is_recipient && req.request == HCI_REQ_SEND_COMMAND {
            self.shared.lock(|s| {
                let mut s = s.borrow_mut();
                let copy_len = core::cmp::min(buf.len(), s.buf.len());
                s.buf[..copy_len].copy_from_slice(&buf[..copy_len]);
                s.len = copy_len;
                s.ready = true;
                s.waker.wake();
            });
            Some(OutResponse::Accepted)
        } else {
            None
        }
    }
}

/// USB Bluetooth HCI class device.
pub struct BluetoothHci<'d, D: Driver<'d>> {
    cmd_reader: HciCommandReader<'d>,
    event_writer: HciEventWriter<'d, D>,
    acl_reader: AclReader<'d, D>,
    acl_writer: AclWriter<'d, D>,
}

impl<'d, D: Driver<'d>> BluetoothHci<'d, D> {
    /// Create a new Bluetooth HCI device class instance on the USB builder.
    ///
    /// The control buffer of the builder must hold [`MAX_HCI_COMMAND_LEN`] bytes.
    pub fn new(builder: &mut Builder<'d, D>, state: &'d mut State<'d>, config: Config<'d>) -> Self {
        assert!(builder.control_buf_len() >= MAX_HCI_COMMAND_LEN);

        let iface_string = if config.interface_name.is_some() {
            Some(builder.string())
        } else {
            None
        };

        let mut func = builder.function(
            USB_CLASS_WIRELESS_CONTROLLER,
            USB_SUBCLASS_RF_CONTROLLER,
            USB_PROTOCOL_BLUETOOTH_PRIMARY,
        );

        let mut iface = func.interface();
        let iface_number = iface.interface_number();
        let mut alt = iface.alt_setting(
            USB_CLASS_WIRELESS_CONTROLLER,
            USB_SUBCLASS_RF_CONTROLLER,
            USB_PROTOCOL_BLUETOOTH_PRIMARY,
            iface_string,
        );

        // Endpoint 1: Interrupt IN for HCI Events
        let event_ep = alt.endpoint_interrupt_in(None, config.max_packet_size_event, config.poll_interval_ms);
        // Endpoint 2: Bulk OUT for Host-to-Controller ACL Data
        let acl_out_ep = alt.endpoint_bulk_out(None, config.acl_out_endpoint_options);
        // Endpoint 3: Bulk IN for Controller-to-Host ACL Data
        let acl_in_ep = alt.endpoint_bulk_in(None, config.acl_in_endpoint_options);

        if config.sco_interface {
            // `wMaxPacketSize` of the first two alternate settings in Vol 4, Part B. Windows needs both.
            const PACKET_SIZES: [u16; 2] = [0, 9];

            let mut iface = func.interface();
            let mut endpoints = None;
            for packet_size in PACKET_SIZES {
                let mut alt = iface.alt_setting(
                    USB_CLASS_WIRELESS_CONTROLLER,
                    USB_SUBCLASS_RF_CONTROLLER,
                    USB_PROTOCOL_BLUETOOTH_PRIMARY,
                    None,
                );
                let infos = *endpoints.get_or_insert_with(|| {
                    let ep_type = EndpointType::Isochronous;
                    let max_packet_size = PACKET_SIZES[PACKET_SIZES.len() - 1];
                    let interval = EndpointInterval::from_ms(1);
                    let options = EndpointOptions::new();
                    let ep_out = alt.alloc_endpoint_out(ep_type, None, max_packet_size, interval, options);
                    let ep_in = alt.alloc_endpoint_in(ep_type, None, max_packet_size, interval, options);
                    [ep_out.info(), ep_in.info()]
                });
                for mut info in infos {
                    info.max_packet_size = packet_size;
                    info.full_speed_max_packet_size = packet_size;
                    let sync = SynchronizationType::NoSynchronization;
                    alt.endpoint_descriptor(&info, sync, UsageType::DataEndpoint, &[]);
                }
            }
        }

        drop(func);

        let control = state.control.write(Control {
            iface_number,
            iface_string,
            shared: &state.shared,
        });
        builder.handler(control);

        Self {
            cmd_reader: HciCommandReader { shared: &state.shared },
            event_writer: HciEventWriter { event_ep },
            acl_reader: AclReader { acl_out_ep },
            acl_writer: AclWriter { acl_in_ep },
        }
    }

    /// Split this driver into separate command, event, and ACL reader/writer handles.
    pub fn split(
        self,
    ) -> (
        HciCommandReader<'d>,
        HciEventWriter<'d, D>,
        AclReader<'d, D>,
        AclWriter<'d, D>,
    ) {
        (self.cmd_reader, self.event_writer, self.acl_reader, self.acl_writer)
    }

    /// Waits for the USB host to enable this interface.
    pub async fn wait_connection(&mut self) {
        self.acl_reader.wait_connection().await;
    }

    /// Asynchronously await and read the next HCI Command from the host (received on EP0).
    /// Returns the number of bytes copied into `buf`.
    pub async fn read_command(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        self.cmd_reader.read_command(buf).await
    }

    /// Asynchronously send an HCI Event packet to the host on the Interrupt IN endpoint.
    pub async fn send_event(&mut self, event: &[u8]) -> Result<(), EndpointError> {
        self.event_writer.send_event(event).await
    }

    /// Asynchronously read an ACL Data packet from the host on the Bulk OUT endpoint.
    /// Returns the number of bytes copied into `buf`.
    pub async fn read_acl(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        self.acl_reader.read_acl(buf).await
    }

    /// Asynchronously send an ACL Data packet to the host on the Bulk IN endpoint.
    pub async fn send_acl(&mut self, data: &[u8]) -> Result<(), EndpointError> {
        self.acl_writer.send_acl(data).await
    }
}

/// Receiver handle for HCI commands sent by the host over the control endpoint.
pub struct HciCommandReader<'d> {
    shared: &'d CriticalSectionMutex<RefCell<SharedCmd>>,
}

impl<'d> HciCommandReader<'d> {
    /// Await the next HCI command packet from the host.
    pub async fn read_command(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        core::future::poll_fn(|cx| {
            self.shared.lock(|s| {
                let mut s = s.borrow_mut();
                if s.ready {
                    let len = core::cmp::min(buf.len(), s.len);
                    buf[..len].copy_from_slice(&s.buf[..len]);
                    s.ready = false;
                    core::task::Poll::Ready(Ok(len))
                } else {
                    s.waker.register(cx.waker());
                    core::task::Poll::Pending
                }
            })
        })
        .await
    }
}

/// Sender handle for HCI events sent to the host over the Interrupt IN endpoint.
pub struct HciEventWriter<'d, D: Driver<'d>> {
    event_ep: D::EndpointIn,
}

impl<'d, D: Driver<'d>> HciEventWriter<'d, D> {
    /// Waits for the USB host to enable the Interrupt IN endpoint.
    pub async fn wait_connection(&mut self) {
        self.event_ep.wait_enabled().await;
    }

    /// Send an HCI Event packet to the host.
    pub async fn send_event(&mut self, event: &[u8]) -> Result<(), EndpointError> {
        Ok(self.event_ep.write_transfer(event, true).await?)
    }
}

/// Receiver handle for ACL data packets sent by the host over the Bulk OUT endpoint.
pub struct AclReader<'d, D: Driver<'d>> {
    acl_out_ep: D::EndpointOut,
}

impl<'d, D: Driver<'d>> AclReader<'d, D> {
    /// Waits for the USB host to enable the Bulk OUT endpoint.
    pub async fn wait_connection(&mut self) {
        self.acl_out_ep.wait_enabled().await;
    }

    /// Read an ACL data packet from the host.
    ///
    /// Returns [`EndpointError::BufferOverflow`] if the packet doesn't fit in `buf`.
    pub async fn read_acl(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        let mut len = 0;
        while len < buf.len() {
            let received = read_packet(&mut self.acl_out_ep, &mut buf[len..]).await?;
            len += received;
            if len == 0 {
                // The end of the previous packet, from a host that sends a zero-length packet.
                continue;
            }

            // Not all hosts send a zero-length packet after an ACL packet that ends with a full USB
            // packet, so the length in the header has to end it.
            let is_complete = match buf[..len] {
                [_, _, low, high, ..] => len >= 4 + usize::from(u16::from_le_bytes([low, high])),
                _ => false,
            };
            if is_complete || received < usize::from(self.acl_out_ep.info().max_packet_size) {
                return Ok(len);
            }
        }
        Err(EndpointError::BufferOverflow)
    }
}

/// Sender handle for ACL data packets sent to the host over the Bulk IN endpoint.
pub struct AclWriter<'d, D: Driver<'d>> {
    acl_in_ep: D::EndpointIn,
}

impl<'d, D: Driver<'d>> AclWriter<'d, D> {
    /// Waits for the USB host to enable the Bulk IN endpoint.
    pub async fn wait_connection(&mut self) {
        self.acl_in_ep.wait_enabled().await;
    }

    /// Send an ACL data packet to the host.
    pub async fn send_acl(&mut self, data: &[u8]) -> Result<(), EndpointError> {
        Ok(self.acl_in_ep.write_transfer(data, true).await?)
    }
}

#[cfg(test)]
mod tests {
    use embassy_futures::block_on;

    use super::*;
    use crate::device::test_utils::{TestDriver, TestEndpoint, TestIo};
    use crate::driver::Direction;

    /// Reads ACL packets of `lens` bytes, header included, from a host that sends a zero-length
    /// packet after a full USB packet if `zlp` is set.
    fn check_acl_packets(lens: &[usize], zlp: bool) {
        let io = TestIo::default();
        let mut reader = AclReader::<TestDriver> {
            acl_out_ep: TestEndpoint::new(&io, 0x02, EndpointType::Bulk, 64),
        };
        let mut packet = [0xaa; 256];
        for &len in lens {
            packet[2..4].copy_from_slice(&(len as u16 - 4).to_le_bytes());
            for chunk in packet[..len].chunks(64) {
                io.push_read(0x02, chunk);
            }
            if zlp && len % 64 == 0 {
                io.push_read(0x02, &[]);
            }
        }
        for &len in lens {
            let mut buf = [0; 256];
            assert_eq!(block_on(reader.read_acl(&mut buf)), Ok(len));
            assert_eq!(usize::from(u16::from_le_bytes([buf[2], buf[3]])), len - 4);
        }
    }

    #[test]
    fn acl_packets_end_without_a_zero_length_packet() {
        check_acl_packets(&[4, 63, 64, 65, 128, 256, 10], false);
    }

    #[test]
    fn acl_packets_end_with_a_zero_length_packet() {
        check_acl_packets(&[4, 63, 64, 65, 128, 256, 10], true);
    }

    #[test]
    fn acl_packet_larger_than_the_buffer_is_an_error() {
        let io = TestIo::default();
        let mut reader = AclReader::<TestDriver> {
            acl_out_ep: TestEndpoint::new(&io, 0x02, EndpointType::Bulk, 64),
        };
        let mut packet = [0; 64];
        packet[2] = 100;
        io.push_read(0x02, &packet);
        assert_eq!(
            block_on(reader.read_acl(&mut [0; 64])),
            Err(EndpointError::BufferOverflow)
        );
    }

    #[test]
    fn test_constants() {
        assert_eq!(USB_CLASS_WIRELESS_CONTROLLER, 0xE0);
        assert_eq!(USB_SUBCLASS_RF_CONTROLLER, 0x01);
        assert_eq!(USB_PROTOCOL_BLUETOOTH_PRIMARY, 0x01);
        assert_eq!(HCI_REQ_SEND_COMMAND, 0x00);
        assert_eq!(MAX_HCI_COMMAND_LEN, 258);
    }

    #[test]
    fn test_config_default() {
        let config = Config::default();
        assert_eq!(config.max_packet_size_event, 64);
        assert_eq!(config.poll_interval_ms, 1);
        assert_eq!(config.interface_name, Some("Bluetooth HCI"));
    }

    #[test]
    fn test_control_handler_and_reader() {
        let state = State::new();
        let mut control = Control {
            iface_number: InterfaceNumber(0),
            iface_string: Some(StringIndex::new(1)),
            shared: &state.shared,
        };

        // Interface string query
        assert_eq!(control.get_string(StringIndex::new(1), 0x0409), Some("Bluetooth HCI"));
        assert_eq!(control.get_string(StringIndex::new(2), 0x0409), None);

        // Irrelevant request (wrong request type / recipient)
        let standard_req = Request {
            direction: Direction::Out,
            request_type: RequestType::Standard,
            recipient: Recipient::Device,
            request: 0x01,
            value: 0,
            index: 0,
            length: 0,
        };
        assert!(control.control_out(standard_req, &[]).is_none());

        // Irrelevant interface index
        let wrong_iface_req = Request {
            direction: Direction::Out,
            request_type: RequestType::Class,
            recipient: Recipient::Interface,
            request: HCI_REQ_SEND_COMMAND,
            value: 0,
            index: 1, // Interface 1 instead of 0
            length: 3,
        };
        assert!(control.control_out(wrong_iface_req, &[0x03, 0x0C, 0x00]).is_none());

        // Valid HCI command setup request (HCI_Reset = 0x0C03, length 0)
        let hci_reset_req = Request {
            direction: Direction::Out,
            request_type: RequestType::Class,
            recipient: Recipient::Interface,
            request: HCI_REQ_SEND_COMMAND,
            value: 0,
            index: 0,
            length: 3,
        };
        let cmd_payload = [0x03, 0x0C, 0x00];
        let res = control.control_out(hci_reset_req, &cmd_payload);
        assert_eq!(res, Some(OutResponse::Accepted));

        // Now test reading it via HciCommandReader
        let mut reader = HciCommandReader { shared: &state.shared };
        let mut read_buf = [0u8; 16];
        let n = embassy_futures::block_on(reader.read_command(&mut read_buf)).unwrap();
        assert_eq!(n, 3);
        assert_eq!(&read_buf[..3], &cmd_payload);
    }
}
