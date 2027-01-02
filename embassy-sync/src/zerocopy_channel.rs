//! A zero-copy queue for sending values between asynchronous tasks.
//!
//! It can be used concurrently by a producer (sender) and a
//! consumer (receiver), i.e. it is an  "SPSC channel".
//!
//! This queue takes a Mutex type so that various
//! targets can be attained. For example, a CriticalSectionMutex
//! can be used for single-core targets where messages are to be
//! passed from exception mode e.g. out of an interrupt handler.
//!
//! This module provides a bounded channel that has a limit on the number of
//! messages that it can store. If this limit is reached, trying to send
//! another message either waits or returns an error depending on the function.

use core::future::poll_fn;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};
use core::task::{Context, Poll};

use crate::blocking_mutex::Mutex;
use crate::blocking_mutex::raw::RawMutex;
use crate::waitqueue::WakerRegistration;

/// A bounded zero-copy channel for communicating between asynchronous tasks
/// with backpressure.
///
/// The channel will buffer up to the provided number of messages.  Once the
/// buffer is full, attempts to `send` new messages will wait until a message is
/// received from the channel.
///
/// All data sent will become available in the same order as it was sent.
///
/// The channel requires a buffer of recyclable elements.  Writing to the channel is done through
/// an `&mut T`.
#[derive(Debug)]
pub struct Channel<'a, M: RawMutex, T> {
    buf: BufferPtr<T>,
    phantom: PhantomData<&'a ()>,
    state: Mutex<M, State>,
}

impl<'a, M: RawMutex, T> Channel<'a, M, T> {
    /// Initialize a new [`Channel`].
    ///
    /// The provided buffer will be used and reused by the channel's logic, and thus dictates the
    /// channel's capacity.
    pub const fn new(buf: &'a mut [T]) -> Self {
        let len = buf.len();
        core::assert!(len != 0);

        Self {
            buf: BufferPtr(buf.as_mut_ptr()),
            phantom: PhantomData,
            state: Mutex::new(State {
                capacity: len,
                front: 0,
                back: 0,
                full: false,
                send_waker: WakerRegistration::new(),
                receive_waker: WakerRegistration::new(),
            }),
        }
    }

    /// Creates a [`Sender`] and [`Receiver`] from an existing channel.
    ///
    /// Further Senders and Receivers can be created through [`Sender::borrow`] and
    /// [`Receiver::borrow`] respectively.
    pub fn split(&mut self) -> (Sender<'_, M, T>, Receiver<'_, M, T>) {
        (Sender { channel: self }, Receiver { channel: self })
    }

    /// Clears all elements in the channel.
    pub fn clear(&mut self) {
        self.state.lock(|s| {
            s.clear();
        });
    }

    /// Returns the number of elements currently in the channel.
    pub fn len(&self) -> usize {
        self.state.lock(|s| s.len())
    }

    /// Returns whether the channel is empty.
    pub fn is_empty(&self) -> bool {
        self.state.lock(|s| s.is_empty())
    }

    /// Returns whether the channel is full.
    pub fn is_full(&self) -> bool {
        self.state.lock(|s| s.is_full())
    }
}

#[repr(transparent)]
#[derive(Debug)]
struct BufferPtr<T>(*mut T);

impl<T> BufferPtr<T> {
    unsafe fn add(&self, count: usize) -> *mut T {
        self.0.add(count)
    }
}

// The channel moves exclusive access to the slots between the sender and the receiver, which can
// be on different threads. It never shares a `&T`.
unsafe impl<T: Send> Send for BufferPtr<T> {}
unsafe impl<T: Send> Sync for BufferPtr<T> {}

/// Send-only access to a [`Channel`].
#[derive(Debug)]
pub struct Sender<'a, M: RawMutex, T> {
    channel: &'a Channel<'a, M, T>,
}

impl<'a, M: RawMutex, T> Sender<'a, M, T> {
    /// Creates one further [`Sender`] over the same channel.
    pub fn borrow(&mut self) -> Sender<'_, M, T> {
        Sender { channel: self.channel }
    }

    /// Attempts to send a value over the channel.
    pub fn try_send(&mut self) -> Option<SendSlot<'_, M, T>> {
        self.channel.state.lock(|s| match s.push_index() {
            Some(i) => Some(SendSlot {
                value: unsafe { &mut *self.channel.buf.add(i) },
                state: &self.channel.state,
            }),
            None => None,
        })
    }

    /// Attempts to send a value over the channel.
    pub fn poll_send(&mut self, cx: &mut Context) -> Poll<SendSlot<'_, M, T>> {
        self.channel.state.lock(move |s| match s.push_index() {
            Some(i) => Poll::Ready(SendSlot {
                value: unsafe { &mut *self.channel.buf.add(i) },
                state: &self.channel.state,
            }),
            None => {
                s.receive_waker.register(cx.waker());
                Poll::Pending
            }
        })
    }

    /// Asynchronously send a value over the channel.
    pub fn send(&mut self) -> impl Future<Output = SendSlot<'_, M, T>> {
        let mut done = false;
        poll_fn(move |cx| {
            assert!(!done, "`send()` future polled after completion");
            self.channel.state.lock(|s| match s.push_index() {
                Some(i) => {
                    done = true;
                    Poll::Ready(SendSlot {
                        value: unsafe { &mut *self.channel.buf.add(i) },
                        state: &self.channel.state,
                    })
                }
                None => {
                    s.receive_waker.register(cx.waker());
                    Poll::Pending
                }
            })
        })
    }

    /// Returns the number of elements currently in the channel.
    pub fn len(&self) -> usize {
        self.channel.state.lock(|s| s.len())
    }

    /// Returns whether the channel is empty.
    pub fn is_empty(&self) -> bool {
        self.channel.state.lock(|s| s.is_empty())
    }

    /// Returns whether the channel is full.
    pub fn is_full(&self) -> bool {
        self.channel.state.lock(|s| s.is_full())
    }
}

/// A slot for sending in the channel
///
/// The slot is only marked as sent when [`SendSlot::send_done`] is called.
#[derive(Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SendSlot<'a, M: RawMutex, T> {
    state: &'a Mutex<M, State>,
    value: &'a mut T,
}

impl<M: RawMutex, T> Deref for SendSlot<'_, M, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        self.value
    }
}

impl<M: RawMutex, T> DerefMut for SendSlot<'_, M, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.value
    }
}

impl<M: RawMutex, T> SendSlot<'_, M, T> {
    /// Notify the channel that the sending of the value has been finalized.
    pub fn send_done(self) {
        self.state.lock(|s| s.push_done());
    }
}

/// Receive-only access to a [`Channel`].
#[derive(Debug)]
pub struct Receiver<'a, M: RawMutex, T> {
    channel: &'a Channel<'a, M, T>,
}

impl<'a, M: RawMutex, T> Receiver<'a, M, T> {
    /// Creates one further [`Receiver`] over the same channel.
    pub fn borrow(&mut self) -> Receiver<'_, M, T> {
        Receiver { channel: self.channel }
    }

    /// Attempts to receive a value over the channel.
    pub fn try_receive(&mut self) -> Option<ReceiveSlot<'_, M, T>> {
        self.channel.state.lock(|s| match s.pop_index() {
            Some(i) => Some(ReceiveSlot {
                value: unsafe { &mut *self.channel.buf.add(i) },
                state: &self.channel.state,
            }),
            None => None,
        })
    }

    /// Attempts to asynchronously receive a value over the channel.
    pub fn poll_receive(&mut self, cx: &mut Context) -> Poll<ReceiveSlot<'_, M, T>> {
        self.channel.state.lock(|s| match s.pop_index() {
            Some(i) => Poll::Ready(ReceiveSlot {
                value: unsafe { &mut *self.channel.buf.add(i) },
                state: &self.channel.state,
            }),
            None => {
                s.send_waker.register(cx.waker());
                Poll::Pending
            }
        })
    }

    /// Asynchronously receive a value over the channel.
    pub fn receive(&mut self) -> impl Future<Output = ReceiveSlot<'_, M, T>> {
        let mut done = false;
        poll_fn(move |cx| {
            assert!(!done, "`receive()` future polled after completion");
            self.channel.state.lock(|s| match s.pop_index() {
                Some(i) => {
                    done = true;
                    Poll::Ready(ReceiveSlot {
                        value: unsafe { &mut *self.channel.buf.add(i) },
                        state: &self.channel.state,
                    })
                }
                None => {
                    s.send_waker.register(cx.waker());
                    Poll::Pending
                }
            })
        })
    }

    /// Clears all elements in the channel.
    pub fn clear(&mut self) {
        self.channel.state.lock(|s| {
            s.clear();
        });
    }

    /// Returns the number of elements currently in the channel.
    pub fn len(&self) -> usize {
        self.channel.state.lock(|s| s.len())
    }

    /// Returns whether the channel is empty.
    pub fn is_empty(&self) -> bool {
        self.channel.state.lock(|s| s.is_empty())
    }

    /// Returns whether the channel is full.
    pub fn is_full(&self) -> bool {
        self.channel.state.lock(|s| s.is_full())
    }
}

/// A slot for receiving in the channel.
///
/// The slot is only marked as received when [`ReceiveSlot::receive_done`] is called.
#[derive(Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ReceiveSlot<'a, M: RawMutex, T> {
    state: &'a Mutex<M, State>,
    value: &'a mut T,
}

impl<M: RawMutex, T> Deref for ReceiveSlot<'_, M, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        self.value
    }
}

impl<M: RawMutex, T> DerefMut for ReceiveSlot<'_, M, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.value
    }
}

impl<M: RawMutex, T> ReceiveSlot<'_, M, T> {
    /// Notify the channel that the receiving of the value has been finalized.
    pub fn receive_done(self) {
        self.state.lock(|s| s.pop_done());
    }
}

#[derive(Debug)]
struct State {
    /// Maximum number of elements the channel can hold.
    capacity: usize,

    /// Front index. Always 0..=(N-1)
    front: usize,
    /// Back index. Always 0..=(N-1).
    back: usize,

    /// Used to distinguish "empty" and "full" cases when `front == back`.
    /// May only be `true` if `front == back`, always `false` otherwise.
    full: bool,

    send_waker: WakerRegistration,
    receive_waker: WakerRegistration,
}

impl State {
    fn increment(&self, i: usize) -> usize {
        if i + 1 == self.capacity { 0 } else { i + 1 }
    }

    fn clear(&mut self) {
        if self.full {
            self.receive_waker.wake();
        }
        self.front = self.back;
        self.full = false;
    }

    fn len(&self) -> usize {
        if !self.full {
            if self.back >= self.front {
                self.back - self.front
            } else {
                self.capacity + self.back - self.front
            }
        } else {
            self.capacity
        }
    }

    fn is_full(&self) -> bool {
        self.full
    }

    fn is_empty(&self) -> bool {
        self.front == self.back && !self.full
    }

    fn push_index(&mut self) -> Option<usize> {
        match self.is_full() {
            true => None,
            false => Some(self.back),
        }
    }

    fn push_done(&mut self) {
        self.back = self.increment(self.back);
        if self.back == self.front {
            self.full = true;
        }
        self.send_waker.wake();
    }

    fn pop_index(&mut self) -> Option<usize> {
        match self.is_empty() {
            true => None,
            false => Some(self.front),
        }
    }

    fn pop_done(&mut self) {
        self.front = self.increment(self.front);
        self.full = false;
        self.receive_waker.wake();
    }
}

#[cfg(test)]
mod tests {
    use core::future::Future;
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};

    use super::*;
    use crate::blocking_mutex::raw::NoopRawMutex;

    #[test]
    #[should_panic(expected = "polled after completion")]
    fn send_poll_after_ready() {
        let mut buf = [0u32; 1];
        let mut channel = Channel::<NoopRawMutex, u32>::new(&mut buf);
        let (mut tx, _rx) = channel.split();
        let mut fut = pin!(tx.send());
        let mut cx = Context::from_waker(Waker::noop());
        let Poll::Ready(_a) = fut.as_mut().poll(&mut cx) else {
            panic!("send() should be ready");
        };
        let _ = fut.as_mut().poll(&mut cx);
    }

    #[test]
    #[should_panic(expected = "polled after completion")]
    fn receive_poll_after_ready() {
        let mut buf = [0u32; 1];
        let mut channel = Channel::<NoopRawMutex, u32>::new(&mut buf);
        let (mut tx, mut rx) = channel.split();
        tx.try_send().unwrap().send_done();
        let mut fut = pin!(rx.receive());
        let mut cx = Context::from_waker(Waker::noop());
        let Poll::Ready(_a) = fut.as_mut().poll(&mut cx) else {
            panic!("receive() should be ready");
        };
        let _ = fut.as_mut().poll(&mut cx);
    }

    #[test]
    fn clear_keeps_value_of_held_send_slot() {
        let mut buf = [0u32; 3];
        let mut channel = Channel::<NoopRawMutex, u32>::new(&mut buf);
        let (mut sender, mut receiver) = channel.split();

        for v in [1, 2] {
            let mut slot = sender.try_send().unwrap();
            *slot = v;
            slot.send_done();
            let slot = receiver.try_receive().unwrap();
            assert_eq!(*slot, v);
            slot.receive_done();
        }

        let mut slot = sender.try_send().unwrap();
        *slot = 3;
        receiver.clear();
        slot.send_done();

        assert_eq!(receiver.len(), 1);
        assert_eq!(*receiver.try_receive().unwrap(), 3);
    }
}
