import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile


FIXTURE = ".github/ci/footprint"
PROJECTS = [
    ("examples/rp", "thumbv6m-none-eabi", [("RP2040 CDC-ACM", "usb_serial", "")]),
    ("examples/stm32g4", "thumbv7em-none-eabi", [("STM32G4 CDC-ACM", "usb_serial", "")]),
    ("examples/nrf52840", "thumbv7em-none-eabi", [("nRF52840 CDC-ACM", "usb_serial", "")]),
    (FIXTURE, "thumbv8m.main-none-eabihf", [
        ("RP2350 CDC-NCM", "usb", "ncm"),
        ("RP2350 CDC-NCM + ACM", "usb", "acm"),
        ("RP2350 minimal executor", "executor", ""),
        ("RP2350 TCP only (W5500)", "tcp", "w5500"),
    ]),
]
SECTIONS = (".text", ".rodata", ".data", ".bss", ".uninit")
POOL = re.compile(r"^[0-9a-f]+ ([0-9a-f]+) [bBdD] \w+::([\w:]+)::POOL$", re.MULTILINE)


def llvm_tools():
    sysroot = subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()
    version = subprocess.check_output(["rustc", "-vV"], text=True)
    host = next(line.split()[1] for line in version.splitlines() if line.startswith("host:"))
    return Path(sysroot) / "lib" / "rustlib" / host / "bin"


def measure(tools, elf):
    sizes = subprocess.check_output([tools / "llvm-size", "-A", elf], text=True)
    sections = {name: int(size) for name, size in re.findall(r"^(\.\w+)\s+(\d+)\s+\d+$", sizes, re.MULTILINE)}
    missing = set(SECTIONS) - sections.keys()
    if missing:
        raise ValueError(f"Missing ELF sections: {sorted(missing)}")
    with tempfile.TemporaryFile() as image:
        subprocess.run([tools / "llvm-objcopy", "-O", "binary", elf, "-"], stdout=image, check=True)
        flash = image.tell()
    ram = sections[".data"] + sections[".bss"] + sections[".uninit"]
    symbols = subprocess.check_output([tools / "llvm-nm", "-S", "-C", "--defined-only", elf], text=True)
    pools = {name: int(size, 16) for size, name in POOL.findall(symbols)}
    if "__embassy_main" not in pools:
        raise ValueError("Missing Embassy main task pool")
    return [flash, ram, *(sections[s] for s in SECTIONS)], pools


def build(tools, env, root, project, target, binary, feature):
    directory = root / project
    cmd = ["cargo", "build", "--locked", "--release", "--target", target, "--target-dir", "target", "--bin", binary]
    if feature:
        cmd.extend(["--features", feature])
    subprocess.run(cmd, cwd=directory, env=env, check=True)
    return measure(tools, directory / "target" / target / "release" / binary)


def report(results, notes, out):
    version = subprocess.check_output(["rustc", "--version"], text=True).strip()
    print("## Firmware footprint\n", file=out)
    print(f"Base `{os.environ['BASE_SHA'][:12]}` vs merge `{os.environ['GITHUB_SHA'][:12]}`. "
          f"`{version}`, release, opt-level `s`, fat LTO, one codegen unit, DEFMT_LOG=info.\n", file=out)
    for note in notes:
        print(f"- **{note}**", file=out)
    if not results:
        return
    print("\nBytes. Flash is the flat image including headers, padding and `.data`. "
          "Static RAM is `.data` + `.bss` + `.uninit`, excluding stack and heap.\n", file=out)
    print("| Firmware | Base flash | Merge flash | Change | Base RAM | Merge RAM | Change |", file=out)
    print("|---|---:|---:|---:|---:|---:|---:|", file=out)
    for label, (before, _), (after, _) in results:
        a, b = before[:2]
        x, y = after[:2]
        print(f"| {label} | {a:,} | {x:,} | {x-a:+,} | {b:,} | {y:,} | {y-b:+,} |", file=out)

    print("\n### ELF sections (merge and change from base)\n", file=out)
    print("| Firmware | " + " | ".join(SECTIONS) + " |", file=out)
    print("|---|" + "---:|" * len(SECTIONS), file=out)
    for label, (before, _), (after, _) in results:
        cells = [f"{b:,} ({b-a:+,})" for a, b in zip(before[2:], after[2:], strict=True)]
        print(f"| {label} | " + " | ".join(cells) + " |", file=out)

    print("\n### Static task pools (included in RAM)\n", file=out)
    print("| Firmware | Task | Base | Merge | Change |\n|---|---|---:|---:|---:|", file=out)
    for label, (_, old), (_, new) in results:
        for task in sorted(old.keys() | new.keys()):
            a, b = old.get(task, 0), new.get(task, 0)
            print(f"| {label} | `{task}` | {a:,} | {b:,} | {b-a:+,} |", file=out)


def compare(base, merge, work):
    tools = llvm_tools()
    env = dict(os.environ, DEFMT_LOG="info", RUSTFLAGS=f"--remap-path-prefix={work}=/embassy",
               CARGO_PROFILE_RELEASE_OPT_LEVEL="s", CARGO_PROFILE_RELEASE_LTO="fat",
               CARGO_PROFILE_RELEASE_CODEGEN_UNITS="1", CARGO_PROFILE_RELEASE_DEBUG="2",
               CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_DEBUG="false")
    locks, baseline = {}, {}
    results, notes = [], []
    errors = (OSError, subprocess.CalledProcessError, ValueError)
    for source in (base, merge):
        shutil.copytree(source, work, symlinks=True, ignore=shutil.ignore_patterns(".git", ".github", "target"))
        for project, target, rows in PROJECTS:
            if source == merge and project not in locks:
                continue
            try:
                stage = "fixture copy"
                if project == FIXTURE:
                    shutil.copytree(merge / FIXTURE, work / FIXTURE,
                                    ignore=shutil.ignore_patterns("target", "Cargo.lock"))
                stage = f"dependency setup on {source.name}"
                lock = work / project / "Cargo.lock"
                if source == merge:
                    lock.write_bytes(locks[project])
                subprocess.run(["cargo", "fetch", "--target", target], cwd=work / project, check=True)
                if source == base:
                    locks[project] = lock.read_bytes()
                elif locks[project] != lock.read_bytes():
                    notes.append(f"{project}: dependency resolution changed from base.")
            except errors as error:
                print(error, file=sys.stderr)
                labels = ", ".join(label for label, _, _ in rows)
                notes.append(f"{labels}: {stage} failed. No comparison.")
                continue
            for label, binary, feature in rows:
                if source == merge and label not in baseline:
                    continue
                try:
                    print(f"Measuring {label} ({source.name})", flush=True)
                    value = build(tools, env, work, project, target, binary, feature)
                    if source == base:
                        baseline[label] = value
                    else:
                        results.append((label, baseline[label], value))
                except errors as error:
                    print(error, file=sys.stderr)
                    notes.append(f"{label}: build or measurement failed on {source.name}. No comparison.")
        shutil.rmtree(work)
    return results, notes


def main(base, merge):
    with tempfile.TemporaryDirectory() as temp:
        results, notes = compare(base, merge, Path(temp) / "embassy")
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as out:
        report(results, notes, out)
    return len(results) != sum(len(rows) for _, _, rows in PROJECTS)


if __name__ == "__main__":
    sys.exit(main(*(Path(arg).resolve() for arg in sys.argv[1:])))
