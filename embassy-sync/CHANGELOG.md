# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

<!-- next-header -->
## Unreleased - ReleaseDate

- Fix `PubSubChannel` leaking message counts when a lagged subscriber is dropped.
- Fix `zerocopy_channel::Receiver::clear` losing the value in a held send slot.
- Breaking: `zerocopy_channel::Channel`, `Sender` and `Receiver` are `Send` and `Sync` only if `T: Send`, instead of `T: Sync`. `Send` but not `Sync` payloads such as `Cell<u32>` now work.
- Fix `RpcService` handing a call's result slot to the next call when a waker panics while the call completes and the panic is caught.
- Breaking: `pubsub::SendDynSubscriber`, `SendDynPublisher` and `SendDynImmediatePublisher` deref to a `Sub`, `Pub` or `ImmediatePub` over `dyn PubSubBehavior<T> + Send + Sync`, so they can no longer be swapped with the non-`Send` `Dyn*` handles, and creating them requires `T: Send`.
- `RwLock` panics if its reader count overflows, which needs `usize::MAX` leaked read guards, instead of letting a writer in while a reader is alive.
- Breaking: `MutexGuard<M, T>` is `Sync` only if `T: Sync`.
- Breaking: `RwLock<M, T>` is `Sync` only if `T: Send + Sync`.
- Breaking: `LazyLock<T, F>` is `Sync` only if `T: Send + Sync` and `F: Send`, and `OnceLock<T>` only if `T: Send + Sync`.
- `OnceLock::get_or_init()` panics if the initialization function initializes the same `OnceLock`, instead of overwriting the value it set.
- Fix `LazyLock` running its initialization function again when that function accesses the same `LazyLock`, and dropping it twice when it panics. Accessing the `LazyLock` from its initialization function, or after it panicked, now panics.
- Breaking: implement `Clone` for `RwLockReadGuard`. (`guard.clone()` no longer clones the value, but the guard itself)
- Fix `zerocopy_channel::Channel`: `Sender::send()` and `Receiver::receive()` now panic when polled after completion, instead of handing out a second mutable reference to the same slot value.

## 0.9.0 - 2026-12-07

New mutex trait, `AtomicWaker` is lock-free, and there is a new `RpcService` primitive.

- Breaking: the raw mutexes implement `ScopedRawMutex` and `ConstInit` from `mutex-traits` 1.x, re-exported in `blocking_mutex::raw`. `RawMutex` is now a marker trait implemented for every type that implements both, so `M: RawMutex` bounds keep working; implement `ScopedRawMutex` and `ConstInit` for your own raw mutexes instead of `RawMutex`. ([#7634](https://github.com/embassy-rs/embassy/pull/7634))
- Breaking: the blocking `Mutex` is not reentrant. `Mutex::lock()` gives `&mut T`, and locking the mutex again from inside `lock()` panics with the raw mutexes of this crate, as does calling a method of a `Watch` from the predicate of its `*_and` methods (`Receiver::changed_and()`, `Watch::try_get_and()`, ...). `Mutex::lock_mut()` and the `borrow()` methods are removed: use `lock()`, or `critical_section::Mutex` inside a critical section. ([#7634](https://github.com/embassy-rs/embassy/pull/7634))
- Breaking: remove `ThreadModeMutex`, `ThreadModeRawMutex` and the `std` feature; the crate is always `no_std`. Use `ThreadModeRawMutex` from the [`mutex`](https://docs.rs/mutex/1.0.2/mutex/raw_impls/single_core_thread_mode/struct.ThreadModeRawMutex.html) crate, or another raw mutex. ([#7634](https://github.com/embassy-rs/embassy/pull/7634))
- Breaking: `zerocopy_channel` `send()`/`try_send()`/`poll_send()` return a `SendSlot` and `receive()`/`try_receive()`/`poll_receive()` return a `ReceiveSlot`. Call `send_done()` or `receive_done()` on the slot instead of on the `Sender` or `Receiver`. ([#5777](https://github.com/embassy-rs/embassy/pull/5777))
- Breaking: remove `zerocopy_channel::Sender::clear()`, which allowed two mutable references to the same slot. ([#6004](https://github.com/embassy-rs/embassy/pull/6004))
- Breaking: remove `GenericAtomicWaker`. Use `AtomicWaker` or `CriticalSectionWaker`. ([#7635](https://github.com/embassy-rs/embassy/pull/7635))
- Change `AtomicWaker` to not take a critical section in `register()` and `wake()`, which lowers interrupt latency. A task must register its waker again on every poll, as the `Future::poll` contract requires. The old behavior is available as `CriticalSectionWaker`. ([#6111](https://github.com/embassy-rs/embassy/pull/6111), [#6319](https://github.com/embassy-rs/embassy/pull/6319), [#7123](https://github.com/embassy-rs/embassy/pull/7123), [#7635](https://github.com/embassy-rs/embassy/pull/7635))
- Add `rpc_service::RpcService`, which sends closures from async tasks to a runner task that owns the state they operate on, for example to run a blocking driver in a lower-priority task. ([#5719](https://github.com/embassy-rs/embassy/pull/5719))
- Add `blocking_mutex::raw::PanicRawMutex` and `blocking_mutex::PanicMutex`, a mutex that panics instead of waiting when it is already locked. ([#6973](https://github.com/embassy-rs/embassy/pull/6973))
- Add `blocking_mutex::Mutex::try_lock()` and `blocking_mutex::Mutex::is_locked()`. ([#7634](https://github.com/embassy-rs/embassy/pull/7634))
- Add the `portable-atomic` feature, which uses `portable-atomic` for targets without native atomics. ([#7054](https://github.com/embassy-rs/embassy/pull/7054))
- Add `SendDynPublisher`, `SendDynImmediatePublisher` and `SendDynSubscriber` to `pubsub`, which are `Send` and `Sync` when the mutex is. ([#5938](https://github.com/embassy-rs/embassy/pull/5938))
- Add `channel::DynamicSender::is_full()`. ([#6860](https://github.com/embassy-rs/embassy/pull/6860))
- Add `Pipe::try_write_all()`, which calls `try_write()` until all bytes are written, and `Pipe::wait_full()`. ([#5806](https://github.com/embassy-rs/embassy/pull/5806), [#6076](https://github.com/embassy-rs/embassy/pull/6076))
- Add `pipe::Writer::write_all()` as an inherent method, so it works without importing the `embedded-io-async` trait. ([#6139](https://github.com/embassy-rs/embassy/pull/6139))
- Add `Signal::poll_wait()`, `pubsub::Subscriber::poll_next_message()` and `watch::Receiver::poll_changed()`. ([#6363](https://github.com/embassy-rs/embassy/pull/6363), [#6390](https://github.com/embassy-rs/embassy/pull/6390))
- Implement `futures_core::Stream` and `futures_sink::Sink` for `Signal` and `&Signal`. ([#5491](https://github.com/embassy-rs/embassy/pull/5491))
- Implement `core::error::Error` for `channel::TryReceiveError` and `channel::TrySendError`. ([#5968](https://github.com/embassy-rs/embassy/pull/5968))
- Implement `Debug` and `defmt::Format` for the `priority_channel`, `watch`, `zerocopy_channel` and `waitqueue` types. ([#7597](https://github.com/embassy-rs/embassy/pull/7597))
- Make `Channel::sender()`, `Channel::receiver()`, `PriorityChannel::sender()`, `PriorityChannel::receiver()`, `Pipe::capacity()`, `Mutex::get_mut()`, `RwLock::get_mut()` and `zerocopy_channel::Channel::new()` `const`. ([#5957](https://github.com/embassy-rs/embassy/pull/5957), [#6669](https://github.com/embassy-rs/embassy/pull/6669))
- Fix `OnceLock::try_get()` possibly returning a value that another core had not finished writing. ([#6000](https://github.com/embassy-rs/embassy/pull/6000))
- Fix `PriorityChannel::poll_ready_to_send()` always returning `Pending`. ([#5996](https://github.com/embassy-rs/embassy/pull/5996))
- Fix `FairSemaphore` not waking the next waiter when a queued `acquire()` or `acquire_all()` future is dropped. The tasks behind it stayed pending until an unrelated `release()`, even with enough permits available. ([#6964](https://github.com/embassy-rs/embassy/pull/6964))

## 0.8.0 - 2026-03-10
- Fix wakers getting dropped by `Signal::reset`
- Remove `Sized` trait bound from `MutexGuard::map`
- Update to `embedded-io-async` 0.7.0
- Fix `Pipe::try_write` docs
- Implement `futures_sink::Sink` for `Channel` and `channel::Sender`

## 0.7.2 - 2025-08-26

- Add `get_mut` to `LazyLock`
- Add more `Debug` impls to `embassy-sync`, particularly on `OnceLock`

## 0.7.0 - 2025-05-28

- Add `remove_if` to `priority_channel::{Receiver, PriorityChannel}`.
- impl `Stream` for `channel::{Receiver, Channel}`.
- Fix channels to wake senders on `clear()`.
  For `Channel`, `PriorityChannel`, `PubSub`, `zerocopy_channel::Channel`.
- Allow `zerocopy_channel::Channel` to auto-implement `Sync`/`Send`.
- Add `must_use` to `MutexGuard`.
- Add a `RwLock`.
- Add `lock_mut` to `blocking_mutex::Mutex`.
- Don't select a critical-section implementation when `std` feature is enabled.
- Improve waker documentation.
- Improve `Signal` and `Watch` documentation.
- Update to defmt 1.0. This remains compatible with latest defmt 0.3.
- Add `peek` method on `channel` and `priority_channel`.
- Add dynamic sender and receiver that are Send + Sync for `channel`.

## 0.6.2 - 2025-01-15

- Add dynamic dispatch variant of `Pipe`.

## 0.6.1 - 2024-11-22

- Add `LazyLock` sync primitive.
- Add `Watch` sync primitive.
- Add `clear`, `len`, `is_empty` and `is_full` functions to `zerocopy_channel`.
- Add `capacity`, `free_capacity`, `clear`, `len`, `is_empty` and `is_full` functions to `channel::{Sender, Receiver}`.
- Add `capacity`, `free_capacity`, `clear`, `len`, `is_empty` and `is_full` functions to `priority_channel::{Sender, Receiver}`.
- Add `GenericAtomicWaker` utility.

## 0.6.0 - 2024-05-29

- Add `capacity`, `free_capacity`, `clear`, `len`, `is_empty` and `is_full` functions to `Channel`.
- Add `capacity`, `free_capacity`, `clear`, `len`, `is_empty` and `is_full` functions to `PriorityChannel`.
- Add `capacity`, `free_capacity`, `clear`, `len`, `is_empty` and `is_full` functions to `PubSubChannel`.
- Made `PubSubBehavior` sealed
  - If you called `.publish_immediate(...)` on the queue directly before, then now call `.immediate_publisher().publish_immediate(...)`
- Add `OnceLock` sync primitive.
- Add constructor for `DynamicChannel`
- Add ready_to_receive functions to `Channel` and `Receiver`.

## 0.5.0 - 2023-12-04

- Add a `PriorityChannel`.
- Remove `nightly` and `unstable-traits` features in preparation for 1.75.
- Upgrade `heapless` to 0.8.
- Upgrade `static-cell` to 2.0.

## 0.4.0 - 2023-10-31

- Re-add `impl_trait_projections`
- switch to `embedded-io 0.6`

## 0.3.0 - 2023-09-14

- switch to `embedded-io 0.5`
- add api for polling channels with context
- standardise fn names on channels
- add zero-copy channel

## 0.2.0 - 2023-04-13

- pubsub: Fix messages not getting popped when the last subscriber that needed them gets dropped.
- pubsub: Move instead of clone messages when the last subscriber pops them.
- pubsub: Pop messages which count is 0 after unsubscribe.
- Update `embedded-io` from `0.3` to `0.4` (uses `async fn` in traits).
- impl `Default` for `WakerRegistration`
- impl `Default` for `Signal`
- Remove unnecessary uses of `atomic-polyfill`
- Add `#[must_use]` to all futures.

## 0.1.0 - 2022-08-26

- First release
