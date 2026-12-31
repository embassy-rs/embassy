# ASR6601 examples

Minimal Embassy support example for the ASR6601, targeting the Ai-Thinker
Ra-08H board.

- `logging` — logs a counter once per second over defmt/RTT and exercises the
  LPTIM0 time driver.

Build and run from this directory:

```sh
cargo run --release
```

The runner uses `probe-rs run --chip ASR6601CB`; use `ASR6601SE` or the matching
part name for other variants. The `memory.x` file targets the ASR6601CB
(128 KiB flash / 16 KiB RAM) used on the Ra-08H.
