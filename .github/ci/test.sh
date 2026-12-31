#!/bin/bash
## on push branch~=gh-readonly-queue/main/.*
## on pull_request

set -euo pipefail

export RUSTUP_HOME=/ci/cache/rustup
export CARGO_HOME=/ci/cache/cargo
export CARGO_TARGET_DIR=/ci/cache/target

# needed for "dumb HTTP" transport support
# used when pointing stm32-metapac to a CI-built one.
export CARGO_NET_GIT_FETCH_WITH_CLI=true

cargo test --manifest-path ./embassy-executor/Cargo.toml --features metadata-name
cargo test --manifest-path ./embassy-futures/Cargo.toml
cargo test --manifest-path ./embassy-sync/Cargo.toml
cargo test --manifest-path ./embassy-embedded-hal/Cargo.toml
cargo test --manifest-path ./embassy-hal-internal/Cargo.toml
cargo test --manifest-path ./embassy-time/Cargo.toml --features mock-driver,embassy-time-queue-utils/generic-queue-8
cargo test --manifest-path ./embassy-time-driver/Cargo.toml
cargo test --manifest-path ./embassy-ptp-driver/Cargo.toml --all-features
cargo test --manifest-path ./embassy-cores/Cargo.toml
cargo test --manifest-path ./embassy-cores/Cargo.toml --features chip-cores-2 --tests
cargo test --manifest-path ./embassy-cores/Cargo.toml --features program-cores-2 --tests
cargo test --manifest-path ./embassy-cores/Cargo.toml --features chip-cores-5,program-cores-4 --tests
cargo test --manifest-path ./embassy-cores/Cargo.toml --features program-cores-8 --tests

cargo test --manifest-path ./embassy-boot/Cargo.toml

cargo test --manifest-path ./embassy-nrf/Cargo.toml --no-default-features --features nrf52840,time-driver-rtc1

cargo test --manifest-path ./embassy-rp/Cargo.toml --no-default-features --features time-driver,rp2040,jiff,_test
cargo test --manifest-path ./embassy-rp/Cargo.toml --no-default-features --features time-driver,rp235xa,_test

cargo test --manifest-path ./embassy-stm32/Cargo.toml --no-default-features --features stm32f429vg,time-driver-any,single-bank,low-power,jiff,test
cargo test --manifest-path ./embassy-stm32/Cargo.toml --no-default-features --features stm32f429vg,time-driver-any,dual-bank,test
cargo test --manifest-path ./embassy-stm32/Cargo.toml --no-default-features --features stm32f732ze,time-driver-any,test
cargo test --manifest-path ./embassy-stm32/Cargo.toml --no-default-features --features stm32f769ni,time-driver-any,single-bank,test
cargo test --manifest-path ./embassy-stm32/Cargo.toml --no-default-features --features stm32f769ni,time-driver-any,dual-bank,test
cargo test --manifest-path ./embassy-stm32/Cargo.toml --no-default-features --features stm32l476rg,time-driver-any,test --lib lcd::

cargo test --manifest-path ./cyw43/Cargo.toml --features log,host-auth

cargo test --manifest-path ./embassy-net-adin1110/Cargo.toml --features generic-spi
cargo test --manifest-path ./embassy-net-adin1110/Cargo.toml --features tc6,packetmeta-id
cargo test --manifest-path ./embassy-crypto-rustcrypto/Cargo.toml --features all
cargo test --manifest-path ./embassy-crypto-rand/Cargo.toml
cargo test --manifest-path ./embassy-usb-dfu/Cargo.toml --features dfu
cargo test --manifest-path ./embassy-usb/Cargo.toml
cargo test --manifest-path ./embassy-usb/Cargo.toml --features superspeed
cargo test --manifest-path ./embassy-usb-synopsys-otg/Cargo.toml
cargo test --manifest-path ./embassy-net/Cargo.toml --features tcp,dhcpv4,medium-ethernet,ipv6
