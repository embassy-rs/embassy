# usb-host-peer

USB device side of the USB host HIL tests. The tests, and all pass/fail decisions, are in the
host firmware: see `tests/usb-host-client`, and the `usb_host` test of each HAL's test crate.

It runs on an nRF52840-DK whose nRF USB connector (J3, on the long side) is plugged into the USB
host port of the board under test. It does whatever the host firmware tells it to over vendor
requests, and runs forever, so flash it once:

```
cargo run --release
```

It's linked to flash, so it keeps running without the debugger, and after a power cycle.

The host firmware checks the protocol version (`VERSION` in `tests/usb-host-client/src/proto.rs`),
so after a change to the protocol, flash the peer again.
