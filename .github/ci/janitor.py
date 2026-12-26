#!/usr/bin/env python3
## on push branch~=gh-readonly-queue/main/.*
## on pull_request

import os
import subprocess
import sys
import tomllib
from pathlib import Path

EDITION = "2024"
LICENSE = "MIT OR Apache-2.0"
REPOSITORY = "https://github.com/embassy-rs/embassy"

# All features must be opt-in, except these.
ALLOWED_DEFAULT_FEATURES = {"rt"}

# External dependencies that any crate in the repo can use: our own crates, and crates that are widely used
# and well maintained in the Rust ecosystem.
ALLOWED_DEPS = {
    # Embassy
    "bt-hci",
    "bt-hci-transport",
    "ppproto",
    "sdio",
    "static_cell",
    "teleprobe-meta",
    "unitrait",
    "xarxa",
    "xarxa-driver",

    # Rust Embedded Working Group (rust-embedded)
    "aarch32-cpu",
    "aarch32-rt",
    "arm-targets",
    "cortex-m",
    "cortex-m-rt",
    "critical-section",
    "embedded-can",
    "embedded-hal",
    "embedded-hal-async",
    "embedded-hal-bus",
    "embedded-io",
    "embedded-io-adapters",
    "embedded-io-async",
    "heapless",
    "riscv",
    "riscv-rt",

    # Rust Embedded Community (rust-embedded-community)
    "aligned",
    "embedded-nal-async",
    "embedded-sdmmc",
    "embedded-storage",
    "embedded-storage-async",

    # Knurling (knurling-rs)
    "defmt",
    "defmt-rtt",
    "defmt-semihosting",
    "panic-probe",

    # RTIC (rtic-rs)
    "rtic",
    "rtic-monotonics",

    # Embedded, other maintainers
    "embedded-graphics",
    "embedded-graphics-core",
    "micromath",
    "panic-halt",
    "portable-atomic",
    "semihosting",
    "smart-leds",
    "smart-leds-trait",
    "tinybmp",

    # RustCrypto
    "aead",
    "aes",
    "aes-gcm",
    "cbc",
    "chacha20",
    "chacha20poly1305",
    "cipher",
    "cmac",
    "crypto-bigint",
    "ctr",
    "digest",
    "ecdsa",
    "elliptic-curve",
    "hex-literal",
    "hmac",
    "md-5",
    "ml-kem",
    "p256",
    "p384",
    "sha1",
    "sha2",
    "sha3",

    # Dalek (dalek-cryptography)
    "ed25519-dalek",
    "x25519-dalek",

    # Rust project (rust-lang)
    "futures-core",
    "futures-sink",
    "libc",
    "libm",
    "log",

    # Rust Random (rust-random)
    "getrandom",
    "rand",
    "rand_chacha",
    "rand_core",

    # Proc macros and codegen
    "convert_case",
    "proc-macro2",
    "quote",
    "syn",

    # WebAssembly
    "js-sys",
    "wasm-bindgen",
    "web-sys",
    "web-time",

    # Host-side: std examples, test servers, build scripts
    "async-io",
    "env_logger",
    "futures-lite",
    "nix",
    "serde_json",

    # General purpose
    "bitflags",
    "crc",
    "document-features",
    "indexmap",
    "jiff",
    "num-integer",
    "rustversion",
    "trybuild",
}

# External dependencies that only the listed crates can use, so that their usage doesn't grow. These are either
# dependencies we want to eventually remove, or really narrow ones that most crates have no reason to use.
#
# Crates are identified by their directory. Entries that are no longer used must be removed.
QUARANTINED_DEPS = {
    # ========== Dependencies we want to eventually remove ==========

    # Write the identifiers out in full instead, like the other HALs do. paste is unmaintained, pastey is a fork.
    "paste": {"embassy-ambiq", "embassy-imxrt"},
    "pastey": {"embassy-mcxa"},

    # Unmaintained, use termios directly.
    "serial": {"tests/utils"},

    # Use embassy-sync.
    "maitake-sync": {"embassy-mcxa"},

    # Use the ring buffers in embassy-hal-internal.
    "bbqueue": {"embassy-mcxa"},

    # Use an UnsafeCell or static_cell.
    "grounded": {"embassy-mcxa"},

    # Use embassy-futures.
    "futures-executor": {"embassy-sync"},
    "futures-test": {"embassy-embedded-hal", "embassy-net-adin1110", "embassy-sync"},
    "futures-timer": {"embassy-sync"},
    "futures-util": {"embassy-sync"},

    # We don't want to support the `nb` traits, see API-GUIDELINES.md.
    "embedded-hal-nb": {"embassy-imxrt", "embassy-mcxa", "embassy-msp"},
    "nb": {"embassy-imxrt", "embassy-mcxa", "embassy-stm32"},

    # Use plain cfgs.
    "cfg_aliases": {"embassy-nxp"},

    # Use bitflags, or plain shifts and masks.
    "arbitrary-int": {"embassy-time"},
    "bitbybit": {"embassy-time"},
    "bitfield": {"embassy-net-adin1110"},
    "derive-mmio": {"embassy-time"},

    # Third-party git dependencies, or only useful together with one.
    "assign-resources": {"examples/rp", "examples/rp235x"},
    "block-device-adapters": {"examples/stm32n6"},
    "defmt-serial": {
        "examples/stm32wl55cm0p",
        "examples/stm32wl55cm0p-lp",
        "examples/stm32wl55cm4-lp",
        "examples/stm32wle5-lp",
    },
    "embedded-fatfs": {"examples/stm32n6"},

    # ========== Narrow dependencies ==========

    # PACs. Only the HAL for that chip should use them, everything else should go through the HAL.
    "apollo3-pac": {"embassy-ambiq"},
    "mec17xx-pac": {"embassy-microchip"},
    "mimxrt633s-pac": {"embassy-imxrt"},
    "mimxrt685s-pac": {"embassy-imxrt"},
    "msp-metapac": {"embassy-msp"},
    "nrf-pac": {"embassy-net-nrf91", "embassy-nrf", "examples/nrf54l15-flpr"},
    "nxp-pac": {"embassy-mcxa", "embassy-nxp"},
    "rp-pac": {"embassy-rp"},
    "stm32-metapac": {"docs/examples/layer-by-layer/blinky-pac", "embassy-stm32"},

    # Support for specific chips.
    "arm-gic": {"examples/mps3-an536"},
    "imxrt-boot-gen": {"examples/mimxrt1011", "examples/mimxrt1062-evk"},
    "imxrt-rt": {"embassy-nxp", "examples/mimxrt1011", "examples/mimxrt1062-evk"},
    "mimxrt600-fcb": {"examples/mimxrt6"},
    "nrf-softdevice-mbr": {"embassy-boot-nrf"},
    "pio": {"embassy-rp"},
    "rp-binary-info": {"embassy-rp"},
    "rp2040-boot2": {"embassy-rp"},
    "stm32-bindings": {"embassy-stm32-wpan"},
    "stm32-fmc": {"embassy-stm32", "examples/stm32h7", "examples/stm32h747cm7"},
    "stm32wb-hci": {
        "embassy-stm32-wpan",
        "examples/stm32wb",
        "examples/stm32wba",
        "examples/stm32wba6",
        "examples/stm32wba6-lp",
        "tests/stm32",
    },

    # Drivers for specific devices.
    "is31fl3743b-driver": {"examples/mimxrt6"},
    "mipidsi": {"examples/rp", "examples/rp235x"},
    "tb6612fng": {"examples/rp235x"},

    # Protocols and traits for specific use cases.
    "at-commands": {"embassy-net-nrf91"},
    "block-device-driver": {
        "embassy-usb",
        "examples/rp",
        "examples/stm32f4",
        "examples/stm32n6",
        "tests/stm32",
    },
    "dfu-core": {"embassy-usb-dfu"},
    "embedded-mcu-hal": {"embassy-mcxa", "examples/mcxa266", "examples/mcxa577"},
    "micropb": {"embassy-net-esp-hosted"},
    "mutex-traits": {"embassy-sync"},

    # Math and data structures.
    "cordyceps": {"embassy-executor"},
    "dsp-fixedpoint": {"embassy-stm32", "examples/stm32h5", "examples/stm32h5f5", "tests/stm32"},
    "microfft": {"examples/nrf52840"},
    "vcell": {"embassy-stm32"},

    # Testing and host tools.
    "embedded-hal-mock": {"embassy-net-adin1110"},
    "libfuzzer-sys": {"embassy-boot/fuzz"},
    "nusb": {"tests/usb-server"},
    "wasm-logger": {"examples/wasm"},
}


def load_manifests():
    """Returns all the Cargo.toml files tracked by git, as a dict of crate directory -> parsed manifest."""
    files = subprocess.check_output(["git", "ls-files", "-z", "Cargo.toml", "**/Cargo.toml"], text=True)
    manifests = {}
    for file in files.split("\0"):
        if file and os.path.exists(file):
            with open(file, "rb") as f:
                manifests[os.path.dirname(file) or "."] = tomllib.load(f)
    return manifests


def iter_deps(manifest):
    """Yields (kind, name, dependency spec) for all the dependencies in a manifest, of all kinds and targets."""
    tables = [manifest, manifest.get("workspace", {}), *manifest.get("target", {}).values()]
    for table in tables:
        for kind in ("dependencies", "dev-dependencies", "build-dependencies"):
            for name, spec in table.get(kind, {}).items():
                yield kind, name, {"version": spec} if isinstance(spec, str) else spec


def in_repo_dep(manifests, crate, spec):
    """If the dependency is a path dependency on another crate of this repo, returns that crate."""
    if "path" in spec:
        path = os.path.normpath(os.path.join(crate, spec["path"]))
        if path in manifests:
            return path
    return None


def is_publishable(manifest):
    # `publish` can be either a bool or a list of registries.
    return bool(manifest["package"].get("publish", True))


def check_crlf(manifests):
    errors = []
    # Each entry is "i/<eol in index> w/<eol in worktree> attr/<attributes>\t<path>"
    for entry in subprocess.check_output(["git", "ls-files", "-z", "--eol"], text=True).split("\0"):
        if entry:
            info, path = entry.split("\t", 1)
            _, worktree, attr = info.split(maxsplit=2)
            if worktree in ("w/crlf", "w/mixed") and not attr.startswith("attr/-text"):
                errors.append(f"{path}: has CRLF line endings")
    return errors


def check_metadata(manifests):
    errors = []
    for crate, manifest in manifests.items():
        package = manifest.get("package")
        if package is None or package.get("metadata", {}).get("embassy", {}).get("skip"):
            continue

        expected = {"edition": EDITION, "license": LICENSE}
        if is_publishable(manifest):
            expected["repository"] = REPOSITORY
            expected["documentation"] = f"https://docs.embassy.dev/{package['name']}"
        for key, value in expected.items():
            if package.get(key) != value:
                errors.append(f"{crate}: {key} should be {value!r}, found {package.get(key)!r}")

        if is_publishable(manifest):
            enabled = {item for feature in manifest.get("features", {}).values() for item in feature}
            for kind, name, spec in iter_deps(manifest):
                if spec.get("optional") and f"dep:{name}" not in enabled:
                    errors.append(f"{crate}: optional dependency '{name}' is not enabled by any feature with 'dep:'")
                dep = in_repo_dep(manifests, crate, spec)
                if kind != "dev-dependencies" and dep and not is_publishable(manifests[dep]):
                    errors.append(f"{crate}: is publishable, but depends on non-publishable crate '{dep}'")
    return errors


def check_default_features(manifests):
    errors = []
    for crate, manifest in manifests.items():
        default = manifest.get("features", {}).get("default", [])
        not_allowed = [feature for feature in default if feature not in ALLOWED_DEFAULT_FEATURES]
        if not_allowed:
            errors.append(f"{crate}: has default features {not_allowed}. All features must be opt-in.")
    return errors


def check_deps(manifests):
    errors = [f"{dep}: is in both ALLOWED_DEPS and QUARANTINED_DEPS" for dep in ALLOWED_DEPS & QUARANTINED_DEPS.keys()]

    users = {}
    for crate, manifest in manifests.items():
        for _, name, spec in iter_deps(manifest):
            # Path dependencies on other crates of this repo are always fine.
            if in_repo_dep(manifests, crate, spec) is None:
                users.setdefault(spec.get("package", name), set()).add(crate)

    for dep, crates in users.items():
        if dep in ALLOWED_DEPS:
            continue
        for crate in crates - QUARANTINED_DEPS.get(dep, set()):
            if dep in QUARANTINED_DEPS:
                errors.append(f"{crate}: dependency '{dep}' is quarantined, this crate is not allowed to use it")
            else:
                errors.append(f"{crate}: dependency '{dep}' is not in ALLOWED_DEPS or QUARANTINED_DEPS")

    # Don't let the lists go stale.
    for dep in ALLOWED_DEPS - users.keys():
        errors.append(f"{dep}: no longer used by any crate, remove it from ALLOWED_DEPS")
    for dep, crates in QUARANTINED_DEPS.items():
        for crate in crates - users.get(dep, set()):
            errors.append(f"{crate}: no longer depends on '{dep}', remove it from QUARANTINED_DEPS")

    return errors


CHECKS = {
    "line endings": check_crlf,
    "package metadata": check_metadata,
    "default features": check_default_features,
    "dependencies": check_deps,
}


def main():
    os.chdir(Path(__file__).resolve().parents[2])
    manifests = load_manifests()

    # Run all checks even if some fail, to report all the errors at once.
    ok = True
    for name, check in CHECKS.items():
        errors = sorted(check(manifests))
        for error in errors:
            print(f"❌ {error}")
        if errors:
            print(f"Found {len(errors)} errors checking {name}, see .github/ci/janitor.py")
            ok = False
        else:
            print(f"✅ {name} OK")

    if not ok:
        sys.exit(1)


if __name__ == "__main__":
    main()
