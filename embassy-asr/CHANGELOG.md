# Changelog for embassy-asr

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/).

## Unreleased

- Initial minimal HAL bring-up for the ASR6601 (RC1).
- Peripheral ownership and type-level interrupt infrastructure.
- `embassy-time` driver using LPTIM0 at 32,768 Hz.
- defmt/RTT logging example for the Ai-Thinker Ra-08H (ASR6601CB).

The full peripheral driver set remains on the `asr` branch.
