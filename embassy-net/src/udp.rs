//! UDP sockets.
//!
//! How to use:
//!
//! - Create a UDP socket with [`UdpSocket::new`]
//! - [`bind`](UdpSocket::bind) it to a local address and optionally also a remote address.
//! - Send and receive packets.

use core::future::{Future, poll_fn};
use core::task::{Context, Poll};

use xarxa::Buf;
use xarxa::error::InvalidHopLimit;
#[cfg(feature = "iface-bind")]
use xarxa::iface::IfaceHandle;
pub use xarxa::udp::UdpMetadata;
use xarxa::udp::{self, RecvPacket, UdpHandle};
use xarxa::wire::ListenSocketAddr;

use crate::error::Full;
use crate::wire::SocketAddr;
use crate::{NoWake, Stack, TryError, Wake, WakeRunner, wake_if, wake_if_ok};

/// Error returned by [`UdpSocket::bind`].
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum BindError {
    /// The socket is already bound.
    InvalidState,
    /// Another UDP socket holds an identical 4-tuple.
    InUse,
    /// No free port in the ephemeral range (only possible with tens of thousands
    /// of bound sockets).
    NoFreePorts,
    /// The local and remote addresses belong to different address families, or no
    /// local address is available for the given remote.
    Unaddressable,
}

/// Error returned by [`UdpSocket::send`] and the other send methods.
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SendError {
    /// The socket is not bound.
    InvalidState,
    /// The destination address or port is unspecified, or no matching source
    /// address is available.
    Unaddressable,
    /// The payload and the headers in front of it do not fit in a packet buffer.
    BufferFull,
}

/// Error returned by [`UdpSocket::recv`] and the other receive methods.
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum RecvError {
    /// The socket is not bound.
    InvalidState,
    /// An ICMP error message quoting a packet this socket sent has arrived
    /// (reported once, taking it clears it).
    #[cfg(feature = "icmp-errors")]
    IcmpError {
        /// The kind of error.
        error: crate::error::IcmpError,
        /// The remote address the erring packet was sent to.
        remote: SocketAddr,
    },
}

/// An UDP socket.
pub struct UdpSocket<'d> {
    stack: Stack<'d>,
    handle: UdpHandle,
}

impl<'d> UdpSocket<'d> {
    /// Create a new UDP socket using the provided stack.
    ///
    /// Errors:
    /// - `Full` if the stack has no room for another UDP socket. The limit is set
    ///   by the `udp-socket-count-N` feature of `xarxa`.
    pub fn new(stack: Stack<'d>) -> Result<Self, Full> {
        let handle = stack.with(|i| (i.stack.add_udp_socket(), NoWake))?;

        Ok(Self { stack, handle })
    }

    /// Bind the socket.
    ///
    /// This method opens the socket and configures which packets it will
    /// send and receive. It is equivalent to `bind()` and/or `connect()` in the
    /// BSD / Linux socket API.
    ///
    /// # Local address
    ///
    /// - `None`: the socket sends/receives packets with any local address. It receives packets destined to unicast, multicast and broadcast addresses.
    /// - `Some(V4(UNSPECIFIED))`: same as `None`, but IPv4 packets only.
    /// - `Some(V6(UNSPECIFIED))`: same as `None`, but IPv6 packets only.
    /// - `Some(_)`: the socket sends/receives packets from/to the given local address only.
    ///   - If unicast, the stack checks the address is ours, else returns `Unaddressable`.
    ///   - Multicast and broadcast addresses are allowed, but then the socket can receive only, not send.
    ///
    /// # Local port
    ///
    /// - `0`: the stack allocates an unused ephemeral port. You can retrieve it with [`local_addr`](Self::local_addr).
    /// - non-zero: the given port is used.
    ///
    /// The socket only receives packets to that port and sends from that port. A UDP socket *must* be bound to at least a port, there's no way to make a UDP socket listen on all ports.
    ///
    /// # Remote address
    ///
    /// - `None`: the socket sends/receives packets with any remote address.
    /// - `Some(V4(UNSPECIFIED))`: same as `None`, but IPv4 packets only.
    /// - `Some(V6(UNSPECIFIED))`: same as `None`, but IPv6 packets only.
    /// - `Some(_)`: the socket sends/receives packets to/from the given remote address only. Multicast and broadcast addresses are allowed, but then the socket can send only, not receive.
    ///
    /// # Remote port
    ///
    /// - `0`: the socket sends/receives packets to/from any remote port.
    /// - non-zero: the socket sends/receives packets to/from the given port only.
    ///
    /// Overlapping bindings between sockets are allowed as long as they're
    /// not identical. For example you can bind a socket to `*:53` and another to
    /// `1.2.3.4:53`, but you can't bind two sockets to `*:53`. If a packet
    /// matches multiple sockets, the one with the most specific binding wins.
    /// Packets are not duplicated, only the winning socket will receive it.
    ///
    /// Multicast groups are not joined automatically, you must call [`Iface::join_multicast_group`](crate::iface::Iface::join_multicast_group) yourself.
    ///
    /// # Errors
    /// - `InvalidState`: if the socket is already bound (see
    ///   [is_open](#method.is_open)).
    /// - `InUse`: on an identical bind.
    /// - `NoFreePorts`: if the ephemeral range is exhausted.
    /// - `Unaddressable`: if:
    ///   - the local and remote addresses are of different IP versions.
    ///   - the local address is not ours.
    ///   - no local address is available for the given remote.
    pub fn bind(
        &mut self,
        local: impl Into<ListenSocketAddr>,
        remote: impl Into<ListenSocketAddr>,
    ) -> Result<(), BindError> {
        match self.with(|s| (s.bind(local, remote), NoWake)) {
            Ok(()) => Ok(()),
            Err(udp::BindError::InvalidState) => Err(BindError::InvalidState),
            Err(udp::BindError::InUse) => Err(BindError::InUse),
            Err(udp::BindError::NoFreePorts) => Err(BindError::NoFreePorts),
            Err(udp::BindError::Unaddressable) => Err(BindError::Unaddressable),
        }
    }

    /// Bind the socket to an interface, or unbind it with `None`.
    ///
    /// A socket bound to an interface only sends and receives packets on it:
    /// - Destinations must be on-link on that iface, or have a route through it.
    /// - Broadcast and multicast destinations go out on that iface only
    /// - Local addresses will be picked from that iface only.
    ///
    /// The socket must be closed. The binding is kept across
    /// [`close`](Self::close), so a socket stays bound to its interface when
    /// it is bound again.
    ///
    /// Two sockets with otherwise identical tuples may coexist if they are
    /// bound to different interfaces. On ingress, a socket bound to the
    /// arrival interface wins over an unbound one with an equal tuple.
    ///
    /// # Errors
    /// - `InvalidState`: if the socket is open.
    #[cfg(feature = "iface-bind")]
    pub fn bind_to_iface(&mut self, iface: Option<IfaceHandle>) -> Result<(), BindError> {
        match self.with(|s| (s.bind_to_iface(iface), NoWake)) {
            Ok(()) => Ok(()),
            Err(udp::BindError::InvalidState) => Err(BindError::InvalidState),
            Err(_) => unreachable!(),
        }
    }

    /// Return the interface the socket is bound to, or `None`.
    ///
    /// See [`bind_to_iface`](Self::bind_to_iface).
    #[cfg(feature = "iface-bind")]
    pub fn bound_iface(&self) -> Option<IfaceHandle> {
        self.with(|s| (s.bound_iface(), NoWake))
    }

    fn with<R>(&self, f: impl FnOnce(&mut udp::UdpSocket<'_, 'd>) -> (R, WakeRunner)) -> R {
        self.stack.with(|i| f(&mut i.stack.udp_socket(self.handle)))
    }

    /// Wait until the socket becomes readable.
    ///
    /// A socket is readable when a packet has been received, or when there are queued packets in
    /// the buffer.
    pub fn wait_recv_ready(&self) -> impl Future<Output = ()> + '_ {
        poll_fn(move |cx| self.poll_recv_ready(cx))
    }

    /// Wait until a datagram can be read.
    ///
    /// When no datagram is readable, this method will return `Poll::Pending` and
    /// register the current task to be notified when a datagram is received.
    ///
    /// When a datagram is received, this method will return `Poll::Ready`.
    pub fn poll_recv_ready(&self, cx: &mut Context<'_>) -> Poll<()> {
        self.with(|s| {
            (
                if s.can_recv() {
                    Poll::Ready(())
                } else {
                    // socket buffer is empty wait until at least one byte has arrived
                    s.register_recv_waker(cx.waker());
                    Poll::Pending
                },
                NoWake,
            )
        })
    }

    /// Dequeue a received datagram.
    ///
    /// Returns the buffer the datagram arrived in, holding its payload, and its
    /// metadata: the addresses it was sent from and to, and the packet metadata the
    /// driver attached to it. Dropping the buffer frees it.
    ///
    /// This method will wait until a datagram is received.
    ///
    /// # Errors
    /// - `InvalidState`: if the socket is not bound.
    /// - `IcmpError`: with the `icmp-errors` feature, if an ICMP error is
    ///   pending. It is reported before any queued datagram, once, and taking
    ///   it clears it.
    pub async fn recv(&self) -> Result<(Buf, UdpMetadata), RecvError> {
        poll_fn(|cx| self.poll_recv(cx)).await
    }

    /// Dequeue a received datagram.
    ///
    /// See [`recv`](Self::recv) for what it returns.
    ///
    /// This method will not wait for a datagram to be received.
    ///
    /// # Errors
    /// - `WouldBlock`: if no datagram is available.
    /// - `Other(InvalidState)`: if the socket is not bound.
    /// - `Other(IcmpError)`: with the `icmp-errors` feature, if an ICMP error is
    ///   pending. See [`recv`](Self::recv).
    pub fn try_recv(&self) -> Result<(Buf, UdpMetadata), TryError<RecvError>> {
        match self.recv_inner(None) {
            Poll::Ready(r) => r.map_err(TryError::Other),
            Poll::Pending => Err(TryError::WouldBlock),
        }
    }

    /// Dequeue a received datagram.
    ///
    /// See [`recv`](Self::recv) for what it returns.
    ///
    /// When no datagram is available, this method will return `Poll::Pending` and
    /// register the current task to be notified when a datagram is received.
    ///
    /// # Errors
    /// - `InvalidState`: if the socket is not bound.
    /// - `IcmpError`: with the `icmp-errors` feature, if an ICMP error is
    ///   pending. It is reported before any queued datagram, once, and taking
    ///   it clears it.
    pub fn poll_recv(&self, cx: &mut Context<'_>) -> Poll<Result<(Buf, UdpMetadata), RecvError>> {
        self.recv_inner(Some(cx))
    }

    /// Make one receive attempt. With `cx`, register its waker if there is nothing
    /// to receive.
    fn recv_inner(&self, cx: Option<&mut Context<'_>>) -> Poll<Result<(Buf, UdpMetadata), RecvError>> {
        self.with(|s| match s.recv() {
            Ok(RecvPacket { buf, meta }) => (Poll::Ready(Ok((buf, meta))), Wake),
            Err(udp::RecvError::InvalidState) => (Poll::Ready(Err(RecvError::InvalidState)), NoWake),
            #[cfg(feature = "icmp-errors")]
            Err(udp::RecvError::IcmpError { error, remote }) => {
                (Poll::Ready(Err(RecvError::IcmpError { error, remote })), NoWake)
            }
            Err(udp::RecvError::Truncated) => unreachable!(),
            Err(udp::RecvError::Exhausted) => {
                if let Some(cx) = cx {
                    s.register_recv_waker(cx.waker());
                }
                (Poll::Pending, NoWake)
            }
        })
    }

    /// Make one send attempt with `f`, and arrange to be polled again if it has to
    /// be retried.
    ///
    /// A datagram that went out wakes the runner: it may be parked on a neighbor
    /// resolution, or have left fragments behind. A refused one changes nothing the
    /// runner acts on, so it doesn't.
    fn poll_send_inner<R>(
        &self,
        cx: &mut Context<'_>,
        f: impl FnOnce(&mut udp::UdpSocket<'_, 'd>) -> Result<R, udp::SendError>,
    ) -> Poll<Result<R, SendError>> {
        self.with(|s| match f(s) {
            Ok(r) => (Poll::Ready(Ok(r)), Wake),
            // xarxa wakes us when the device has room.
            Err(udp::SendError::DeviceBusy) => {
                s.register_send_waker(cx.waker());
                (Poll::Pending, NoWake)
            }
            // Nothing signals a freed buffer. Yield, and try again.
            Err(udp::SendError::NoBuffer) => {
                cx.waker().wake_by_ref();
                (Poll::Pending, NoWake)
            }
            Err(udp::SendError::BufferFull) => (Poll::Ready(Err(SendError::BufferFull)), NoWake),
            Err(udp::SendError::InvalidState) => (Poll::Ready(Err(SendError::InvalidState)), NoWake),
            Err(udp::SendError::Unaddressable) => (Poll::Ready(Err(SendError::Unaddressable)), NoWake),
        })
    }

    /// Send a datagram, taking ownership of the buffer holding its payload.
    ///
    /// The buffer holds only the payload. Allocate it with
    /// [`try_alloc`](Self::try_alloc), which leaves headroom for the headers.
    ///
    /// The destination is `remote.remote_addr`, with unspecified parts defaulted from
    /// the socket's bound remote address. On a connected socket, sending to
    /// `SocketAddr::UNSPECIFIED` sends to the connected remote. An explicitly
    /// specified destination is honored even on a connected socket.
    ///
    /// `remote.meta` replaces the buffer's packet metadata, and is handed to the
    /// driver with the packet: an id to tag the packet with, or a request to
    /// timestamp its transmission (see
    /// [`Stack::poll_tx_timestamp`](crate::Stack::poll_tx_timestamp)).
    ///
    /// This method will wait until the datagram has been sent. If the destination's
    /// neighbor is unresolved, the packet is queued inside the stack and sent when
    /// resolution completes. This still counts as a successful send.
    ///
    /// Errors hand the buffer back unchanged.
    ///
    /// # Errors
    /// - `InvalidState`: if the socket is not bound.
    /// - `Unaddressable`: if:
    ///   - the destination address or port is still unspecified after defaulting.
    ///   - the destination's IP version does not match the source address.
    ///   - no source address is available.
    ///   - the source address is not assigned to any interface.
    /// - `BufferFull`: if the headers don't fit in front of the data: the buffer has
    ///   less headroom than they need, and too little tailroom to move the data
    ///   back. This can't happen with the headroom [`try_alloc`](Self::try_alloc)
    ///   leaves.
    pub async fn send(&self, buf: Buf, remote: impl Into<UdpMetadata>) -> Result<(), (SendError, Buf)> {
        let remote = remote.into();
        let mut buf = Some(buf);
        poll_fn(|cx| self.poll_send(&mut buf, remote, cx))
            .await
            .map_err(|err| (err, unwrap!(buf)))
    }

    /// Send a datagram, taking ownership of the buffer holding its payload.
    ///
    /// See [`send`](Self::send).
    ///
    /// This method will not wait for device room to become free. Errors hand the
    /// buffer back unchanged.
    ///
    /// # Errors
    /// - `WouldBlock`: if every packet buffer is in use, or the interface the
    ///   datagram would go out of has no room for it right now.
    /// - `Other(InvalidState)`: if the socket is not bound.
    /// - `Other(Unaddressable)`: if:
    ///   - the destination address or port is still unspecified after defaulting.
    ///   - the destination's IP version does not match the source address.
    ///   - no source address is available.
    ///   - the source address is not assigned to any interface.
    /// - `Other(BufferFull)`: if the headers don't fit in front of the data: the buffer has
    ///   less headroom than they need, and too little tailroom to move the data
    ///   back. This can't happen with the headroom [`try_alloc`](Self::try_alloc)
    ///   leaves.
    pub fn try_send(&self, buf: Buf, remote: impl Into<UdpMetadata>) -> Result<(), (TryError<SendError>, Buf)> {
        let remote = remote.into();
        self.with(|s| wake_if_ok(s.send_buf(buf, remote).map_err(|(err, buf)| (err.into(), buf))))
    }

    /// Send a datagram, taking ownership of the buffer holding its payload.
    ///
    /// See [`send`](Self::send).
    ///
    /// The buffer is taken out of `buf` once the datagram has been sent. When it
    /// cannot be sent right now, this method will return `Poll::Pending` and
    /// register the current task to be notified when it can. While pending and on
    /// error, the buffer stays in `buf`.
    ///
    /// # Errors
    /// - `InvalidState`: if the socket is not bound.
    /// - `Unaddressable`: if:
    ///   - the destination address or port is still unspecified after defaulting.
    ///   - the destination's IP version does not match the source address.
    ///   - no source address is available.
    ///   - the source address is not assigned to any interface.
    /// - `BufferFull`: if the headers don't fit in front of the data: the buffer has
    ///   less headroom than they need, and too little tailroom to move the data
    ///   back. This can't happen with the headroom [`try_alloc`](Self::try_alloc)
    ///   leaves.
    ///
    /// # Panics
    /// Panics if `buf` is `None`.
    pub fn poll_send(
        &self,
        buf: &mut Option<Buf>,
        remote: impl Into<UdpMetadata>,
        cx: &mut Context<'_>,
    ) -> Poll<Result<(), SendError>> {
        let remote = remote.into();
        self.poll_send_inner(cx, |s| {
            s.send_buf(unwrap!(buf.take()), remote).map_err(|(err, packet)| {
                *buf = Some(packet);
                err
            })
        })
    }

    /// Send a datagram, copying the payload from a slice.
    ///
    /// See [`send`](Self::send) for the destination and `remote.meta`. To build the
    /// payload in place instead of copying it, allocate a buffer with
    /// [`try_alloc`](Self::try_alloc) and send it with [`send`](Self::send).
    ///
    /// This method will wait until the datagram has been sent.
    ///
    /// # Errors
    /// - `InvalidState`: if the socket is not bound.
    /// - `Unaddressable`: if:
    ///   - the destination address or port is still unspecified after defaulting.
    ///   - the destination's IP version does not match the source address.
    ///   - no source address is available.
    ///   - the source address is not assigned to any interface.
    /// - `BufferFull`: if the payload cannot fit in a packet buffer.
    pub async fn send_slice(&self, buf: &[u8], remote: impl Into<UdpMetadata>) -> Result<(), SendError> {
        let remote: UdpMetadata = remote.into();
        poll_fn(move |cx| self.poll_send_slice(buf, remote, cx)).await
    }

    /// Send a datagram, copying the payload from a slice.
    ///
    /// See [`send`](Self::send) for the destination and `remote.meta`.
    ///
    /// This method will not wait for a packet buffer or device room to become free.
    ///
    /// # Errors
    /// - `WouldBlock`: if every packet buffer is in use, or the interface the
    ///   datagram would go out of has no room for it right now.
    /// - `Other(InvalidState)`: if the socket is not bound.
    /// - `Other(Unaddressable)`: if:
    ///   - the destination address or port is still unspecified after defaulting.
    ///   - the destination's IP version does not match the source address.
    ///   - no source address is available.
    ///   - the source address is not assigned to any interface.
    /// - `Other(BufferFull)`: if the payload cannot fit in a packet buffer.
    pub fn try_send_slice(&self, buf: &[u8], remote: impl Into<UdpMetadata>) -> Result<(), TryError<SendError>> {
        let remote: UdpMetadata = remote.into();
        self.with(|s| wake_if_ok(s.send_slice(buf, remote).map_err(Into::into)))
    }

    /// Send a datagram, copying the payload from a slice.
    ///
    /// See [`send`](Self::send) for the destination and `remote.meta`.
    ///
    /// When the datagram has been sent, this method will return `Poll::Ready(Ok(()))`.
    /// When it cannot be sent right now, this method will return `Poll::Pending`
    /// and register the current task to be notified when it can.
    ///
    /// # Errors
    /// - `InvalidState`: if the socket is not bound.
    /// - `Unaddressable`: if:
    ///   - the destination address or port is still unspecified after defaulting.
    ///   - the destination's IP version does not match the source address.
    ///   - no source address is available.
    ///   - the source address is not assigned to any interface.
    /// - `BufferFull`: if the payload cannot fit in a packet buffer.
    pub fn poll_send_slice(
        &self,
        buf: &[u8],
        remote: impl Into<UdpMetadata>,
        cx: &mut Context<'_>,
    ) -> Poll<Result<(), SendError>> {
        let remote: UdpMetadata = remote.into();
        self.poll_send_inner(cx, |s| s.send_slice(buf, remote))
    }

    /// Return the bound local address.
    ///
    /// See [`bind`](Self::bind) for details on how UDP socket binding works.
    ///
    /// Returns `ListenSocketAddr::UNSPECIFIED` if not bound.
    pub fn local_addr(&self) -> ListenSocketAddr {
        self.with(|s| (s.local_addr(), NoWake))
    }

    /// Return the bound remote address.
    ///
    /// See [`bind`](Self::bind) for details on how UDP socket binding works.
    ///
    /// Returns `ListenSocketAddr::UNSPECIFIED` if not bound.
    pub fn remote_addr(&self) -> ListenSocketAddr {
        self.with(|s| (s.remote_addr(), NoWake))
    }

    /// Check whether the socket is open (bound to a port).
    pub fn is_open(&self) -> bool {
        self.with(|s| (s.is_open(), NoWake))
    }

    /// Close the socket, unbinding it and dropping any queued packets.
    pub fn close(&mut self) {
        self.with(|s| {
            let freed = s.can_recv();
            s.close();
            ((), wake_if(freed))
        })
    }

    /// Check whether the RX queue is not empty.
    pub fn can_recv(&self) -> bool {
        self.with(|s| (s.can_recv(), NoWake))
    }

    /// Return the time-to-live (IPv4) or hop limit (IPv6) value used in outgoing packets.
    ///
    /// See also the [set_hop_limit](#method.set_hop_limit) method.
    pub fn hop_limit(&self) -> Option<u8> {
        self.with(|s| (s.hop_limit(), NoWake))
    }

    /// Set the time-to-live (IPv4) or hop limit (IPv6) value used in outgoing packets.
    ///
    /// A socket without an explicitly set hop limit value uses the default [IANA
    /// recommended] value (64).
    ///
    /// # Errors
    /// - `InvalidHopLimit`: if the hop limit is `Some(0)`. A host must not send a
    ///   packet with a hop limit of zero ([RFC 1122 § 3.2.1.7]). The socket is
    ///   left unchanged.
    ///
    /// [IANA recommended]: https://www.iana.org/assignments/ip-parameters/ip-parameters.xhtml
    /// [RFC 1122 § 3.2.1.7]: https://tools.ietf.org/html/rfc1122#section-3.2.1.7
    pub fn set_hop_limit(&mut self, hop_limit: Option<u8>) -> Result<(), InvalidHopLimit> {
        self.with(|s| (s.set_hop_limit(hop_limit), NoWake))
    }

    /// Allocate an empty UDP payload buffer with headroom for the headers.
    ///
    /// Allocation works before binding. Returns `None` if every packet buffer
    /// is in use. Set the payload length with [`DriverBuf::set_len`](crate::driver::DriverBuf::set_len) before writing.
    pub fn try_alloc(&self) -> Option<Buf> {
        self.with(|s| (s.alloc_buf(), NoWake))
    }
}

impl Drop for UdpSocket<'_> {
    fn drop(&mut self) {
        self.stack.with(|i| {
            let freed = i.stack.udp_socket(self.handle).can_recv();
            i.stack.remove_udp_socket(self.handle);
            ((), wake_if(freed))
        });
    }
}

impl From<udp::SendError> for TryError<SendError> {
    fn from(err: udp::SendError) -> TryError<SendError> {
        match err {
            udp::SendError::DeviceBusy | udp::SendError::NoBuffer => TryError::WouldBlock,
            udp::SendError::BufferFull => TryError::Other(SendError::BufferFull),
            udp::SendError::InvalidState => TryError::Other(SendError::InvalidState),
            udp::SendError::Unaddressable => TryError::Other(SendError::Unaddressable),
        }
    }
}

impl core::fmt::Display for SendError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidState => f.write_str("InvalidState"),
            Self::Unaddressable => f.write_str("Unaddressable"),
            Self::BufferFull => f.write_str("BufferFull"),
        }
    }
}
impl core::error::Error for SendError {}

impl core::fmt::Display for RecvError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidState => f.write_str("InvalidState"),
            #[cfg(feature = "icmp-errors")]
            Self::IcmpError { .. } => f.write_str("IcmpError"),
        }
    }
}
impl core::error::Error for RecvError {}

impl core::fmt::Display for BindError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidState => f.write_str("InvalidState"),
            Self::InUse => f.write_str("InUse"),
            Self::NoFreePorts => f.write_str("NoFreePorts"),
            Self::Unaddressable => f.write_str("Unaddressable"),
        }
    }
}
impl core::error::Error for BindError {}

// Keep `SocketAddr` in scope for the `UdpMetadata: From<SocketAddr>` docs links.
#[allow(unused_imports)]
use SocketAddr as _SocketAddr;
