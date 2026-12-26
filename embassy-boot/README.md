# embassy-boot

An [Embassy](https://embassy.dev) project.

A lightweight bootloader supporting firmware updates in a power-fail-safe way, with trial boots and rollbacks.

The bootloader can be used either as a library or be flashed directly with the default configuration derived from linker scripts.

By design, the bootloader does not provide any network capabilities. Networking capabilities for fetching new firmware can be provided by the user application, using the bootloader as a library for updating the firmware, or by using the bootloader as a library and adding this capability yourself.

## Overview

The bootloader supports two ways of updating the firmware:

* Swap - The application always runs from the ACTIVE partition. The bootloader swaps the ACTIVE and DFU partitions page by page when an update is requested, and swaps them back if the new firmware fails to boot.
* Direct-XIP - The application runs from either of two slots. The bootloader does not copy anything, it only selects which slot to boot.

In both cases, the application writes the new firmware to the partition it is not running from and marks it as updated. The bootloader will boot the new firmware once. If the application does not mark the boot as successful before the next reset, the bootloader will go back to the previous firmware.

## Swap

The bootloader divides the storage into 4 main partitions, configurable when creating the bootloader instance or via linker scripts:

* BOOTLOADER - Where the bootloader is placed. The bootloader itself consumes about 8kB of flash, but if you need to debug it and have space available, increasing this to 24kB will allow you to run the bootloader with probe-rs.
* ACTIVE - Where the main application is placed. The bootloader will attempt to load the application at the start of this partition. The minimum size required for this partition is the size of your application.
* DFU - Where the application-to-be-swapped is placed. This partition is written to by the application. This partition must be at least 1 page bigger than the ACTIVE partition.
* BOOTLOADER STATE - Where the bootloader stores the current state describing if the active and dfu partitions need to be swapped.

For any partition, the following preconditions are required:

* Partitions must be aligned on the page size.
* Partitions must be a multiple of the page size.

The linker scripts for the application and bootloader look similar, but the FLASH region must point to the BOOTLOADER partition for the bootloader, and the ACTIVE partition for the application.

## Direct-XIP

When using direct-XIP, the bootloader divides the storage into 4 main partitions:

* BOOTLOADER - Where the bootloader is placed.
* SLOT A - Where the first application is placed. This is the slot that is booted when the state partition contains no valid record.
* SLOT B - Where the second application is placed.
* BOOTLOADER STATE - Where the bootloader stores which slot is confirmed and whether an update is pending or on trial. This partition must be at least 2 pages and must be separate from the swap state partition.

Each application must be linked for the address of the slot it is placed in, unless the chip remaps flash.

The state partition is accessed using `DirectXipState` for async flash or `BlockingDirectXipState` for blocking flash. Both use the same record format. Each record needs 16 bytes, padded to the read and write sizes of the flash driver. The `BUFFER_SIZE` constant of the state type gives the required length of the scratch buffer.

The bootloader does not check the contents of the slots. You must check both slots before booting (for example the vector table, the bounds and any signatures), and pass the results to `BootLoader::try_prepare_direct_xip` in the platform crates together with a `BlockingDirectXipState`. The start address of the selected slot is then passed to `BootLoader::load`.

The slot is selected as follows:

* If an update is pending and its slot is valid, the bootloader will boot it on trial.
* If the update is not valid, or the trial was not marked as successful, the bootloader will boot the confirmed slot.
* If the confirmed slot is not valid, no slot is selected and `DirectXipError::NoValidImage` is returned. The bootloader should stay in recovery in this case. A slot that was never confirmed is not booted instead.

To write updates, use `FirmwareUpdater::new_direct_xip` or `BlockingFirmwareUpdater::new_direct_xip` with the flash partition of the inactive slot, a direct-XIP state object, and the slot the application is running from. `update_slot()` returns the slot to write to. It returns an error if an update is pending or on trial, or if the running slot is incorrect.

For more details on the bootloader, see [the documentation](https://embassy.dev/book/#_bootloader).

## Hardware support

The bootloader supports different hardware in separate crates:

* `embassy-boot-nrf` - for the nRF microcontrollers.
* `embassy-boot-rp` - for the RP2040, RP235x microcontrollers.
* `embassy-boot-stm32` - for the STM32 microcontrollers.
