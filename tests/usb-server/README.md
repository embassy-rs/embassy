# usb-server

USB host side of the embassy-usb HIL tests. The tests, and all pass/fail decisions, are in the
firmware: see `tests/usb-client`, and the `usb` test of each HAL's test crate.

It runs on the Linux machine the test boards' USB device ports are plugged into, and serves every
test device (`c0de:7e57`) that shows up, any number at once. It needs access to the device nodes,
so it runs as root (`usb-server.service`).

Deploy it with `./deploy.sh root@host`. To try it on your own machine, run
`sudo RUST_LOG=info,usb_server=debug target/release/usb-server` and run a `usb` test with
`teleprobe local run`.

The test firmware runs as code from pull requests, and becomes whatever USB device it wants to
be on that machine. Use a machine where that's acceptable.
