# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

<!-- next-header -->
## Unreleased - ReleaseDate
- Add the `tick-counter` feature, which provides the counter of the new `embassy-tick-counter` crate: the cycle counter of the CPU.
- Add `pac-defmt` Cargo feature, which implements `defmt::Format` for PAC types.
- LPC55: blocking version of SPI
- Codegen using `nxp-pac` metadata
- LPC55: PWM simple
- LPC55: Move ALT definitions for USART to TX/RX pin impls. 
- LPC55: Remove internal match_iocon macro
- LPC55: DMA Controller and asynchronous version of USART
- Moved NXP LPC55S69 from `lpc55-pac` to `nxp-pac`
- First release with changelog.
