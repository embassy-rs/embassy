#!/bin/bash

set -eo pipefail

if ! command -v cargo-batch &> /dev/null; then
    echo "cargo-batch could not be found. Install it with the following command:"
    echo ""
    echo "    cargo install --git https://github.com/embassy-rs/cargo-batch cargo --bin cargo-batch --locked"
    echo ""
    exit 1
fi

if ! command -v cargo-embassy-devtool &> /dev/null; then
    echo "cargo-embassy-devtool could not be found. Install it with the following command:"
    echo ""
    echo "    cargo install --git https://github.com/embassy-rs/cargo-embassy-devtool --locked"
    echo ""
    exit 1
fi

export RUSTFLAGS=-Dwarnings
export DEFMT_LOG=trace,embassy_hal_internal=debug,embassy_net_esp_hosted=debug,cyw43=info,cyw43_pio=info,xarxa=info
# use same profile settings for all crates, so cargo-batch can share more units.
# for this to work, this has to match the profile set in examples.
export CARGO_PROFILE_RELEASE_DEBUG=2
export CARGO_PROFILE_RELEASE_OPT_LEVEL=s
export CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_DEBUG=false
if [[ -z "${CARGO_TARGET_DIR}" ]]; then
    export CARGO_TARGET_DIR=target_ci
fi

cargo embassy-devtool build

# The pinned devtool's build metadata cannot disable default features. Check
# MCXN without its default time driver across the distinct N23/N24/N5/N9 paths.
for chip in mcxn235 mcxn247 mcxn556 mcxn947; do
    cargo check --release --manifest-path embassy-mcxa/Cargo.toml \
        --target thumbv8m.main-none-eabihf --no-default-features --features "$chip"
done

# embassy-usb without its default `device` and `host` roles.
for features in "" device host device-base device-base,bos device-base,msos device-base,webusb \
    device-base,high-speed device-base,superspeed; do
    cargo check --release --manifest-path embassy-usb/Cargo.toml \
        --target thumbv6m-none-eabi --no-default-features --features "$features"
done

if [[ -z "${TELEPROBE_TOKEN-}" ]]; then
    echo No teleprobe token found, skipping running HIL tests
    exit
fi

# temporarily disabled, these boards are dead.
rm -rf out/tests/stm32f103c8
rm -rf out/tests/stm32l152re
rm -rf out/tests/stm32f207zg
rm -rf out/tests/nrf52840-dk
rm -rf out/tests/nrf52833-dk
rm -rf out/tests/nrf5340-dk
rm -rf out/tests/nrf51422-dk

# temporarily disabled
rm -f out/tests/stm32f429zi/i2s_dma

# the HIL test farm boards' USB ports aren't plugged into a host running usb-server, yet
rm -f out/tests/rpi-pico/usb
rm -f out/tests/nrf52840-dk/usb

# temporarily disabled, flaky.
rm -f out/tests/stm32wba65ri/adc
rm -f out/tests/stm32u083rc/flash

# tests are implemented but the HIL test farm doesn't actually have these boards, yet
rm -rf out/tests/stm32c071rb
rm -rf out/tests/stm32f100rd
rm -rf out/tests/stm32f107vc
rm -rf out/tests/mspm0g3507
rm -rf out/tests/stm32f429i-disc1
rm -rf out/tests/stm32h5f5j-dk

teleprobe client run -r out/tests
