use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};
use stm32_metapac::metadata::ir::{BitOffset, BlockItemInner};
use stm32_metapac::metadata::{
    ALL_CHIPS, ALL_PERIPHERAL_VERSIONS, METADATA, MemoryRegion, MemoryRegionKind, Peripheral, PeripheralRccKernelClock,
    PeripheralRccMux, PeripheralRccRegister, PeripheralRegisters, PowerModeKind, TempCalibration,
};

fn single_digit(s: &str, prefix: &str) -> bool {
    s.strip_prefix(prefix)
        .is_some_and(|rest| rest.len() == 1 && rest.as_bytes()[0].is_ascii_digit())
}

/// Preserve legacy `crate::rcc::StopMode` assignments on `main` until the
/// capability-driven low-power engine (`#7647` / `#7213`) lands.
fn legacy_stop_mode(chip_name: &str, peri_name: &str) -> Ident {
    let variant = if peri_name == "RTC" {
        "Standby"
    } else if chip_name.starts_with("stm32wb55") {
        match peri_name {
            "LPTIM1" | "LPUART1" | "I2C3" => "Standby",
            "USART1" | "I2C1" => "Stop2",
            _ if peri_name.starts_with("LP") => "Stop2",
            _ => "Stop1",
        }
    } else if chip_name.starts_with("stm32wle5") {
        match peri_name {
            "LPUART1" | "I2C3" | "LPTIM1" => "Standby",
            "I2C1" | "I2C2" | "SUBGHZSPI" | "ADC1" => "Stop2",
            _ if peri_name.starts_with("LP") => "Stop2",
            _ => "Stop1",
        }
    } else if chip_name.starts_with("stm32wl55") {
        match peri_name {
            "LPUART1" | "I2C3" | "LPTIM1" | "IPCC" => "Standby",
            "I2C1" | "I2C2" | "SUBGHZSPI" | "ADC1" | "HSEM" => "Stop2",
            _ if peri_name.starts_with("LP") => "Stop2",
            _ => "Stop1",
        }
    } else if chip_name.starts_with("stm32wba") {
        if matches!(peri_name, "LPUART1" | "LPTIM1" | "I2C3" | "SPI3") {
            "Standby"
        } else if peri_name == "ADC4"
            || single_digit(peri_name, "USART")
            || single_digit(peri_name, "I2C")
            || single_digit(peri_name, "SPI")
            || single_digit(peri_name, "COMP")
            || peri_name.starts_with("LP")
        {
            "Stop2"
        } else {
            "Stop1"
        }
    } else if chip_name.starts_with("stm32u3") || chip_name.starts_with("stm32u5") {
        if peri_name.starts_with("LPDMA") {
            "Standby"
        } else if peri_name.starts_with("GPDMA") || peri_name.starts_with("LP") {
            "Stop2"
        } else {
            "Stop1"
        }
    } else if chip_name.starts_with("stm32u0") && single_digit(peri_name, "LPTIM") {
        "Standby"
    } else if peri_name.starts_with("LP") {
        "Stop2"
    } else {
        "Stop1"
    };
    format_ident!("{variant}")
}

#[path = "./build_common.rs"]
mod common;

#[path = "./src/dfsdm/codegen.rs"]
mod dfsdm_codegen;

/// Helper function to handle peripheral versions with underscores.
/// For a version like "v1_foo_bar", this generates all prefix combinations:
/// - "kind_v1"
/// - "kind_v1_foo"
/// - "kind_v1_foo_bar"
fn foreach_version_cfg(
    cfgs: &mut common::CfgSet,
    kind: &str,
    version: &str,
    mut cfg_fn: impl FnMut(&mut common::CfgSet, &str),
) {
    let parts: Vec<&str> = version.split('_').collect();

    // Generate all possible prefix combinations
    for i in 1..=parts.len() {
        let partial_version = parts[0..i].join("_");
        let cfg_name = format!("{}_{}", kind, partial_version);
        cfg_fn(cfgs, &cfg_name);
    }
}

fn main() {
    let mut cfgs = common::CfgSet::new();
    common::set_target_cfgs(&mut cfgs);

    if std::env::var("CARGO_FEATURE_RT").is_err()
        && std::env::var("CARGO_CFG_TARGET_OS") == Ok("none".to_string())
        && std::env::var("CARGO_CFG_TARGET_ARCH") == Ok("arm".to_string())
    {
        println!("cargo::warning=Building for bare-metal ARM without `rt` feature: interrupts will loop forever.");
    }

    let chip_name = match env::vars()
        .map(|(a, _)| a)
        .filter(|x| x.starts_with("CARGO_FEATURE_STM32") && x != "CARGO_FEATURE_STM32_HRTIM")
        .get_one()
    {
        Ok(x) => x,
        Err(GetOneError::None) => panic!("No stm32xx Cargo feature enabled"),
        Err(GetOneError::Multiple) => panic!("Multiple stm32xx Cargo features enabled"),
    }
    .strip_prefix("CARGO_FEATURE_")
    .unwrap()
    .to_ascii_lowercase();

    eprintln!("chip: {chip_name}");

    for p in METADATA.peripherals {
        if let Some(r) = &p.registers {
            // The AES driver enables the peripheral's clock, which the metadata does not
            // know for the AES of some chips (STM32L0, L1, F423): no driver there.
            if r.kind == "aes" && p.rcc.is_none() {
                continue;
            }
            cfgs.enable(r.kind);
            foreach_version_cfg(&mut cfgs, r.kind, r.version, |cfgs, cfg_name| {
                cfgs.enable(cfg_name);
            });
        }
    }

    for &(kind, versions) in ALL_PERIPHERAL_VERSIONS.iter() {
        cfgs.declare(kind);
        for &version in versions.iter() {
            foreach_version_cfg(&mut cfgs, kind, version, |cfgs, cfg_name| {
                cfgs.declare(cfg_name);
            });
        }
    }

    // ========
    // Select the memory variant to use
    let dual_bank_selected = env::var("CARGO_FEATURE_DUAL_BANK").is_ok();
    let memory = {
        let single_bank_selected = env::var("CARGO_FEATURE_SINGLE_BANK").is_ok();

        let single_bank_memory = METADATA.memory.iter().find(|mem| {
            mem.iter().any(|region| region.name.contains("BANK_1"))
                && !mem.iter().any(|region| region.name.contains("BANK_2"))
        });

        let dual_bank_memory = METADATA.memory.iter().find(|mem| {
            mem.iter().any(|region| region.name.contains("BANK_1"))
                && mem.iter().any(|region| region.name.contains("BANK_2"))
        });

        cfgs.set(
            "bank_setup_configurable",
            single_bank_memory.is_some() && dual_bank_memory.is_some(),
        );

        match (single_bank_selected, dual_bank_selected) {
            (true, true) => panic!("Both 'single-bank' and 'dual-bank' features enabled"),
            (true, false) => {
                single_bank_memory.expect("The 'single-bank' feature is not supported on this dual bank chip")
            }
            (false, true) => {
                dual_bank_memory.expect("The 'dual-bank' feature is not supported on this single bank chip")
            }
            (false, false) => {
                if METADATA.memory.len() != 1 {
                    panic!(
                        "Chip supports single and dual bank configuration. No Cargo feature to select one is enabled. Use the 'single-bank' or 'dual-bank' feature to make your selection"
                    )
                }
                METADATA.memory[0]
            }
        }
    };

    let has_bkpsram = memory.iter().any(|m| m.name == "BKPSRAM");

    // ========
    // Generate singletons

    let mut singletons: Vec<String> = Vec::new();

    // Generate one singleton per pin
    for p in METADATA.pins {
        singletons.push(p.name.to_string());
    }

    // Whether the RTC has a bus clock enable bit in RCC. Many older families (F0/F2/F3/F4/L0/L1)
    // only gate the RTC through BDCR.RTCEN.
    cfgs.declare("rtc_rcc_enable");
    if METADATA.peripherals.iter().any(|p| p.name == "RTC" && p.rcc.is_some()) {
        cfgs.enable("rtc_rcc_enable");
    }

    cfgs.declare("backup_sram");

    if has_bkpsram {
        singletons.push("BKPSRAM".to_string());
        cfgs.enable("backup_sram")
    }

    // SDMMC v3 + `time` feature: enables UHS-I 1.8V signalling support.
    // Used in lieu of `cfg(all(sdmmc_v3, feature = "time"))` to keep the
    // SDMMC driver readable.
    cfgs.declare("sdmmc_uhs");
    let has_sdmmc_v3 = METADATA
        .peripherals
        .iter()
        .filter_map(|p| p.registers.as_ref())
        .any(|r| r.kind == "sdmmc" && r.version == "v3");
    if has_sdmmc_v3 && env::var("CARGO_FEATURE_TIME").is_ok() {
        cfgs.enable("sdmmc_uhs");
    }

    // SDMMC DLYB tuning available: chip exposes a `dlybsd` block AND
    // we have UHS support to actually drive SDR50/SDR104 through it.
    cfgs.declare("sdmmc_dlyb");
    let has_dlybsd = METADATA
        .peripherals
        .iter()
        .filter_map(|p| p.registers.as_ref())
        .any(|r| r.kind == "dlybsd");
    if has_dlybsd && has_sdmmc_v3 && env::var("CARGO_FEATURE_TIME").is_ok() {
        cfgs.enable("sdmmc_dlyb");
    }

    // GPDMA 2D support: enabled when at least one GPDMA channel supports 2D addressing.
    cfgs.declare("gpdma2d");

    // compile a map of peripherals with registers
    let peripheral_map: HashMap<&str, (&Peripheral, &PeripheralRegisters)> = METADATA
        .peripherals
        .iter()
        .filter_map(|p| Some((p.name, (p, p.registers.as_ref()?))))
        .collect();

    // compile a map of I2S peripherals: extension blocks and clock-only carriers
    // alike. The latter carry no registers - only the I2S kernel clock - so they
    // are looked up separately from the registers-only peripheral_map.
    let i2s_map: HashMap<&str, &Peripheral> = METADATA
        .peripherals
        .iter()
        .filter(|p| p.name.starts_with("I2S"))
        .map(|p| (p.name, p))
        .collect();

    // compile a list of peripherals with registers
    let peripheral_list: Vec<(&Peripheral, &PeripheralRegisters)> = METADATA
        .peripherals
        .iter()
        .filter(|p| !p.name.starts_with("I2S"))
        .filter_map(|p| Some((p, p.registers.as_ref()?)))
        .collect();

    // generate one singleton per peripheral (with many exceptions...)
    for (p, r) in &peripheral_list {
        if r.kind == "adccommon"
            || r.kind == "adc"
            || r.kind == "sai"
            || r.kind == "ucpd"
            || r.kind == "otg"
            || r.kind == "octospi"
            || r.kind == "xspi"
        {
            // TODO: should we emit this for all peripherals? if so, we will need a list of all
            // possible peripherals across all chips, so that we can declare the configs
            // (replacing the hard-coded list of `peri_*` cfgs below)
            cfgs.enable(format!("peri_{}", p.name.to_ascii_lowercase()));
        }

        match r.kind {
            // handled above
            "gpio" => {}

            // No singleton for these, the HAL handles them specially.
            "exti" => {}

            // We *shouldn't* have singletons for these, but the HAL currently requires
            // singletons, for using with RccPeripheral to enable/disable clocks to them.
            "rcc" => {
                for pin in p.pins {
                    if pin.signal.starts_with("MCO") {
                        let name = pin.signal.replace('_', "").to_string();
                        if !singletons.contains(&name) {
                            cfgs.enable(name.to_ascii_lowercase());
                            singletons.push(name);
                        }
                    }
                }
                singletons.push(p.name.to_string());
            }

            "eth" => {
                singletons.push(p.name.to_string());
                singletons.push("ETH_SMA".to_string());
            }
            //"dbgmcu" => {}
            //"syscfg" => {}
            //"dma" => {}
            //"bdma" => {}
            //"dmamux" => {}

            // For other peripherals, one singleton per peri
            _ => singletons.push(p.name.to_string()),
        }
    }

    cfgs.declare_all(&[
        "adc_v2_u5",
        "adc_v3_h7_adc3",
        "adc_oversampler",
        "adc_oversampler_1024",
        "adc_sync_clock",
        "adc_sync_div1",
        "adc_presc_f4",
        "adc_presc_l1",
        "adc_presc_full",
        "adc_res6",
        "adc_res14",
        "adc_res16",
        "peri_adc1",
        "peri_adc2",
        "peri_adc3",
        "peri_adc4",
        "peri_adc5",
        "peri_adc1_common",
        "peri_adc3_common",
        "peri_adc12_common",
        "peri_adc34_common",
        "peri_sai1",
        "peri_sai2",
        "peri_sai3",
        "peri_sai4",
        "peri_ucpd1",
        "peri_ucpd2",
        "peri_usb_otg_fs",
        "peri_usb_otg_hs",
        "peri_usb1_otg_hs",
        "peri_usb2_otg_hs",
        "peri_octospi2",
        "peri_xspi2",
    ]);
    cfgs.declare_all(&["mco", "mco1", "mco2"]);

    // One singleton per EXTI line
    for pin_num in 0..16 {
        singletons.push(format!("EXTI{}", pin_num));
    }

    // One singleton per DMA channel
    for c in METADATA.dma_channels {
        singletons.push(c.name.to_string());
    }

    let mut pin_set = HashSet::new();
    for p in METADATA.peripherals {
        for pin in p.pins {
            pin_set.insert(pin.pin);
        }
    }

    struct SplitFeature {
        feature_name: String,
        pin_name_with_c: String,
        #[cfg(feature = "_split-pins-enabled")]
        pin_name_without_c: String,
    }

    // Extra analog switch pins available on most H7 chips
    let split_features: Vec<SplitFeature> = vec![
        #[cfg(feature = "split-pa0")]
        SplitFeature {
            feature_name: "split-pa0".to_string(),
            pin_name_with_c: "PA0_C".to_string(),
            pin_name_without_c: "PA0".to_string(),
        },
        #[cfg(feature = "split-pa1")]
        SplitFeature {
            feature_name: "split-pa1".to_string(),
            pin_name_with_c: "PA1_C".to_string(),
            pin_name_without_c: "PA1".to_string(),
        },
        #[cfg(feature = "split-pc2")]
        SplitFeature {
            feature_name: "split-pc2".to_string(),
            pin_name_with_c: "PC2_C".to_string(),
            pin_name_without_c: "PC2".to_string(),
        },
        #[cfg(feature = "split-pc3")]
        SplitFeature {
            feature_name: "split-pc3".to_string(),
            pin_name_with_c: "PC3_C".to_string(),
            pin_name_without_c: "PC3".to_string(),
        },
    ];

    for split_feature in &split_features {
        if pin_set.contains(split_feature.pin_name_with_c.as_str()) {
            singletons.push(split_feature.pin_name_with_c.clone());
        } else {
            panic!(
                "'{}' feature invalid for this chip! No pin '{}' found.\n
                Found pins: {:#?}",
                split_feature.feature_name, split_feature.pin_name_with_c, pin_set
            )
        }
    }

    // ========
    // Handle time-driver-XXXX features.

    let time_driver = match env::vars()
        .map(|(a, _)| a)
        .filter(|x| x.starts_with("CARGO_FEATURE_TIME_DRIVER_"))
        .get_one()
    {
        Ok(x) => Some(
            x.strip_prefix("CARGO_FEATURE_TIME_DRIVER_")
                .unwrap()
                .to_ascii_lowercase(),
        ),
        Err(GetOneError::None) => None,
        Err(GetOneError::Multiple) => panic!("Multiple time-driver-xxx Cargo features enabled"),
    };

    let time_driver_singleton: String = match time_driver.as_deref() {
        None => String::new(),
        Some("any") => {
            // The driver uses CC1 for the halfway-point interrupt and CC2 for the alarm,
            // so basic and 1-channel timers are out. Rank the rest:
            // 1. 32-bit timers first: the counter overflows far less often, so the driver
            //    takes far fewer interrupts. Then less-featured first, to leave the more
            //    capable timers to the user.
            // 2. Within a category, larger TIM number first.
            METADATA
                .peripherals
                .iter()
                .filter(|p| singletons.contains(&p.name.to_string()))
                .filter_map(|p| {
                    let regs = p.registers.as_ref()?;
                    if regs.kind != "timer" {
                        return None;
                    }
                    let category = match regs.block {
                        "TIM_GP32" => 0,
                        "TIM_2CH" => 1,
                        "TIM_2CH_CMP" => 2,
                        "TIM_GP16" => 3,
                        "TIM_ADV" => 4,
                        _ => return None,
                    };
                    let number: u32 = p.name.strip_prefix("TIM")?.parse().ok()?;
                    Some(((category, std::cmp::Reverse(number)), p.name))
                })
                .min_by_key(|(rank, _)| *rank)
                .map(|(_, name)| name.to_string())
                .expect("time-driver-any requested, but the chip doesn't have a TIM with at least 2 capture/compare channels.")
        }
        Some(x) => x.to_ascii_uppercase(),
    };

    let time_driver_irq_decl = if !time_driver_singleton.is_empty() {
        cfgs.set(format!("time_driver_{}", time_driver_singleton.to_lowercase()), true);

        let Some((p, regs)) = peripheral_map.get(time_driver_singleton.as_str()) else {
            panic!("Tried to select {time_driver_singleton}, which is not available on this device");
        };

        // Tell the time driver how wide the timer's counter is.
        if regs.kind == "timer" {
            cfgs.enable(if regs.block == "TIM_GP32" {
                "time_driver_32bit"
            } else {
                "time_driver_16bit"
            });
        }

        let irqs: BTreeSet<_> = p
            .interrupts
            .iter()
            .filter(|i| i.signal == "CC" || i.signal == "UP" || i.signal == "GLOBAL")
            .map(|i| i.interrupt.to_ascii_uppercase())
            .collect();

        irqs.iter()
            .map(|i| {
                let irq = format_ident!("{}", i);
                quote! {
                    #[cfg(feature = "rt")]
                    #[interrupt]
                    fn #irq() {
                        crate::time_driver::get_driver().on_interrupt();
                    }
                }
            })
            .collect()
    } else {
        TokenStream::new()
    };

    for tim in [
        "lptim1", "lptim2", "lptim3", "lptim4", "lptim5", "lptim6", "tim1", "tim2", "tim3", "tim4", "tim5", "tim8",
        "tim9", "tim12", "tim15", "tim19", "tim20", "tim21", "tim22", "tim23", "tim24",
    ] {
        cfgs.declare(format!("time_driver_{}", tim));
    }
    cfgs.declare_all(&["time_driver_16bit", "time_driver_32bit"]);

    // ========
    // Write singletons

    let mut g = TokenStream::new();

    let singleton_tokens: Vec<_> = singletons.iter().map(|s| format_ident!("{}", s)).collect();

    g.extend(quote! {
        embassy_hal_internal::peripherals_definition!(#(#singleton_tokens),*);
    });

    let singleton_tokens: Vec<_> = singletons
        .iter()
        .filter(|s| **s != time_driver_singleton)
        .map(|s| format_ident!("{}", s))
        .collect();

    g.extend(quote! {
        embassy_hal_internal::peripherals_struct!(#(#singleton_tokens),*);
    });

    // ========
    // Generate interrupt declarations

    let mut exti2_tsc_shared_int_present: Option<stm32_metapac::metadata::Interrupt> = None;
    let mut irqs = Vec::new();
    for irq in METADATA.interrupts {
        // The PAC doesn't ensure this is listed as the IRQ of EXTI2, so we must do so
        if irq.name == "EXTI2_TSC" {
            exti2_tsc_shared_int_present = Some(irq.clone())
        }
        irqs.push(format_ident!("{}", irq.name));
    }

    g.extend(quote! {
        embassy_hal_internal::interrupt_mod!(
            #(
                #irqs,
            )*
        );
    });

    g.extend(time_driver_irq_decl);

    if !time_driver_singleton.is_empty() {
        let ident = format_ident!("{}", time_driver_singleton);
        g.extend(quote! {
            /// The peripheral used by the time driver.
            pub(crate) type TimeDriverPeripheral = crate::peripherals::#ident;
        });
    }

    // ========
    // Generate FLASH regions
    cfgs.declare("flash");
    cfgs.declare("flash_dual_bank");
    // How an uncorrectable (double) ECC error on a flash read is reported: a bus error on the
    // read, or an NMI.
    cfgs.declare("flash_ecc_bus_error");
    cfgs.declare("flash_ecc_nmi");
    // The EDATA area: flash with 16-bit words, enabled in the option bytes.
    cfgs.declare("flash_edata");
    let mut has_flash = false;
    // Only chips with a flash controller supported by the driver get the `flash` module.
    let flash_version = METADATA.peripherals.iter().find_map(|p| {
        let r = p.registers.as_ref()?;
        (p.name == "FLASH" && r.kind == "flash" && r.version.starts_with('v')).then_some(r.version)
    });
    if let Some(flash_version) = flash_version {
        cfgs.enable("flash");
        has_flash = true;

        match flash_version {
            "v5_h7" | "v5_h7ab" | "v5_h7rs" => cfgs.enable("flash_ecc_bus_error"),
            // C0 has no ECC.
            "v4_c0" => {}
            v if v.starts_with("v4_") || matches!(v, "v5_h5" | "v5_h50" | "v5_c5") => cfgs.enable("flash_ecc_nmi"),
            // F0/F1/F3/F2/F4/F7 have no ECC. L0/L1 correct single errors, but don't report
            // double errors.
            _ => {}
        }

        if matches!(flash_version, "v5_h5" | "v5_c5") {
            cfgs.enable("flash_edata");
        }
        // On H5 the EDATA sectors of a bank are erased as the last 8 sectors of the bank, counting
        // the sectors of the largest part of the line: 24-31 on H52x/H53x, 120-127 on H56x/H57x
        // (RM0481 §7.3.10).
        if flash_version == "v5_h5" {
            let first_sector: u8 = if chip_name.starts_with("stm32h52") || chip_name.starts_with("stm32h53") {
                24
            } else if chip_name.starts_with("stm32h56") || chip_name.starts_with("stm32h57") {
                120
            } else {
                panic!("EDATA sectors of {chip_name} are unknown");
            };
            g.extend(quote! {
                pub(crate) const EDATA_FIRST_SECTOR: u8 = #first_sector;
            });
        }

        let mut flash_regions = TokenStream::new();
        let flash_memory_regions: Vec<_> = memory
            .iter()
            .filter(|x| x.kind == MemoryRegionKind::Flash && x.settings.is_some())
            .collect();

        let mut bank_1_base = None;
        let mut bank_2_base = None;
        let mut otp_base = None;
        for region in flash_memory_regions.iter() {
            if region.name == "BANK_1" || region.name == "BANK_1_REGION_1" {
                bank_1_base = Some(region.address);
            } else if region.name == "BANK_2" || region.name == "BANK_2_REGION_1" {
                bank_2_base = Some(region.address);
            } else if region.name == "OTP" {
                otp_base = Some(region.address);
            }
        }
        let bank_1 = bank_1_base.unwrap();
        let otp = match otp_base {
            Some(a) => quote!(Some(#a)),
            None => quote!(None),
        };

        g.extend(quote! {
            pub(crate) const FLASH_BANK1_BASE: u32 = #bank_1;
            pub(crate) const FLASH_OTP_BASE: Option<u32> = #otp;
        });

        // The selected memory layout has two banks: dual-bank chips, and chips with a
        // selectable bank mode built with the `dual-bank` feature.
        if let Some(bank_2) = bank_2_base {
            cfgs.enable("flash_dual_bank");
            g.extend(quote! {
                pub(crate) const FLASH_BANK2_BASE: u32 = #bank_2;
            });
        }

        for region in flash_memory_regions.iter() {
            let region_name = format_ident!("{}", get_flash_region_name(region.name));
            let (bank_variant, base) = if region.name.starts_with("BANK_1") {
                ("Bank1", bank_1_base.unwrap())
            } else if region.name.starts_with("BANK_2") {
                ("Bank2", bank_2_base.unwrap())
            } else if region.name == "OTP" {
                ("Otp", otp_base.unwrap())
            } else {
                continue;
            };
            let bank_variant = format_ident!("{bank_variant}");
            let offset = region.address - base;
            let size = region.size;
            let settings = region.settings.as_ref().unwrap();
            let erase_size = settings.erase_size;
            let write_size = settings.write_size;
            let erase_value = settings.erase_value;

            flash_regions.extend(quote! {
                #[cfg(not(stm32h5ef))]
                pub const #region_name: crate::flash::FlashRegion = crate::flash::FlashRegion {
                    bank: crate::flash::FlashBank::#bank_variant,
                    offset: #offset,
                    size: #size,
                    erase_size: #erase_size,
                    write_size: #write_size,
                    erase_value: #erase_value,
                    _ensure_internal: (),
                };
            });

            let region_type = format_ident!("{}", get_flash_region_type_name(region.name));
            flash_regions.extend(quote! {
                #[cfg(not(stm32h5ef))]
                #[cfg(flash)]
                pub struct #region_type<'d, M: crate::mode::Mode>(
                    pub &'static crate::flash::FlashRegion,
                    pub(crate) embassy_hal_internal::Peri<'d, crate::peripherals::FLASH>,
                    pub(crate) core::marker::PhantomData<M>,
                    pub(crate) crate::flash::Config,
                );
            });
        }

        let (fields, (inits, region_names)): (Vec<TokenStream>, (Vec<TokenStream>, Vec<Ident>)) = flash_memory_regions
            .iter()
            .map(|f| {
                let region_name = get_flash_region_name(f.name);
                let field_name = format_ident!("{}", region_name.to_lowercase());
                let field_type = format_ident!("{}", get_flash_region_type_name(f.name));
                let field = quote! {
                    pub #field_name: #field_type<'d, M>
                };
                let region_name = format_ident!("{}", region_name);
                let init = quote! {
                    #field_name: #field_type(
                        &#region_name,
                        unsafe { p.clone_unchecked()},
                        core::marker::PhantomData,
                        config,
                    )
                };

                (field, (init, region_name))
            })
            .unzip();

        // Drivers for the memories controlled by the flash controller that are not flash regions.
        let mut extra_fields = Vec::new();
        let mut extra_inits = Vec::new();
        if memory.iter().any(|x| x.kind == MemoryRegionKind::Eeprom) {
            extra_fields.push(quote! {
                /// The data EEPROM.
                pub eeprom: crate::flash::Eeprom<'d, M>
            });
            extra_inits.push(quote! {
                eeprom: crate::flash::Eeprom::new(unsafe { p.clone_unchecked() })
            });
        }
        if matches!(flash_version, "v5_h5" | "v5_c5") {
            for (field, bank) in [("edata_bank1", "Bank1"), ("edata_bank2", "Bank2")] {
                let doc = format!("The EDATA area of flash bank {}.", &bank[4..]);
                let (field, bank) = (format_ident!("{}", field), format_ident!("{}", bank));
                extra_fields.push(quote! {
                    #[doc = #doc]
                    pub #field: crate::flash::Edata<'d, M>
                });
                extra_inits.push(quote! {
                    #field: crate::flash::Edata::new(unsafe { p.clone_unchecked() }, crate::flash::FlashBank::#bank)
                });
            }
        }

        let regions_len = flash_memory_regions.len();
        flash_regions.extend(quote! {
            #[cfg(not(stm32h5ef))]
            #[cfg(flash)]
            pub struct FlashLayout<'d, M: crate::mode::Mode> {
                #(#fields),*,
                #(#extra_fields,)*
                _mode: core::marker::PhantomData<M>,
            }

            #[cfg(not(stm32h5ef))]
            #[cfg(flash)]
            impl<'d, M: crate::mode::Mode> FlashLayout<'d, M> {
                pub(crate) fn new(
                    p: embassy_hal_internal::Peri<'d, crate::peripherals::FLASH>,
                    config: crate::flash::Config,
                ) -> Self {
                    Self {
                        #(#inits),*,
                        #(#extra_inits,)*
                        _mode: core::marker::PhantomData,
                    }
                }
            }

            #[cfg(not(stm32h5ef))]
            pub const FLASH_REGIONS: [&crate::flash::FlashRegion; #regions_len] = [
                #(&#region_names),*
            ];
        });

        let max_erase_size = flash_memory_regions
            .iter()
            .map(|region| region.settings.as_ref().unwrap().erase_size)
            .max()
            .unwrap();

        g.extend(quote! { pub const MAX_ERASE_SIZE: usize = #max_erase_size as usize; });

        g.extend(quote! {
            pub mod flash_regions { #flash_regions }
        });
    }

    // ========
    // Extract the rcc registers

    let rcc_registers = peripheral_list.iter().find(|(_, r)| r.kind == "rcc").unwrap().1;
    let rcc_block = rcc_registers.ir.blocks.iter().find(|b| b.name == "Rcc").unwrap();

    // ========
    // Generate RccPeripheral impls

    // count how many times each xxENR field is used, to enable refcounting if used more than once.
    let mut rcc_field_count: HashMap<_, usize> = HashMap::new();
    for p in METADATA.peripherals {
        if let Some(rcc) = &p.rcc {
            let en = rcc.enable.as_ref().unwrap();
            *rcc_field_count.entry((en.register, en.field)).or_insert(0) += 1;
        }
    }

    struct ClockGen<'a> {
        rcc_registers: &'a PeripheralRegisters,
        chained_muxes: HashMap<&'a str, &'a PeripheralRccRegister>,

        clock_names: BTreeSet<String>,
        muxes: BTreeSet<(Ident, Ident, Ident)>,
    }

    let mut clock_gen = ClockGen {
        rcc_registers,
        chained_muxes: HashMap::new(),

        clock_names: BTreeSet::new(),
        muxes: BTreeSet::new(),
    };
    if chip_name.starts_with("stm32h5") {
        clock_gen.chained_muxes.insert(
            "PER",
            &PeripheralRccRegister {
                register: "CCIPR5",
                field: "PERSEL",
            },
        );
    }

    if chip_name.starts_with("stm32h7r") || chip_name.starts_with("stm32h7s") {
        clock_gen.chained_muxes.insert(
            "PER",
            &PeripheralRccRegister {
                register: "CCIPR1",
                field: "PERSEL",
            },
        );
    } else if chip_name.starts_with("stm32h7") {
        clock_gen.chained_muxes.insert(
            "PER",
            &PeripheralRccRegister {
                register: "D1CCIPR",
                field: "PERSEL",
            },
        );
    }
    if chip_name.starts_with("stm32u5") || chip_name.starts_with("stm32U3") {
        clock_gen.chained_muxes.insert(
            "ICLK",
            &PeripheralRccRegister {
                register: "CCIPR1",
                field: "ICLKSEL",
            },
        );
    }
    if chip_name.starts_with("stm32wb") && !chip_name.starts_with("stm32wba") {
        clock_gen.chained_muxes.insert(
            "RFWKP",
            &PeripheralRccRegister {
                register: "CSR",
                field: "RFWKPSEL",
            },
        );
    }
    // The 48 MHz clock (CLK48) is itself a mux on many families. Find the register holding
    // CLK48SEL so that muxes with a CLK48 input (SDMMC, RNG, USB...) can follow it.
    if let Some(register) = rcc_block.items.iter().find_map(|item| {
        let BlockItemInner::Register(reg) = &item.inner else {
            return None;
        };
        let fieldset = reg.fieldset?;
        let fieldset = rcc_registers.ir.fieldsets.iter().find(|f| f.name == fieldset)?;
        fieldset
            .fields
            .iter()
            .any(|f| f.name == "clk48sel")
            .then_some(item.name)
    }) {
        clock_gen.chained_muxes.insert(
            "CLK48",
            Box::leak(Box::new(PeripheralRccRegister {
                register,
                field: "CLK48SEL",
            })),
        );
    }

    if chip_name.starts_with("stm32wba") {
        clock_gen.gen_mux(
            "RADIOST",
            &PeripheralRccRegister {
                register: "BDCR",
                field: "RADIOSTSEL",
            },
        );
    }

    fn pascal_to_upper_snake(s: &str) -> String {
        let mut out = String::new();
        let chars: Vec<char> = s.chars().collect();
        for (i, &c) in chars.iter().enumerate() {
            if i > 0 && c.is_ascii_uppercase() {
                out.push('_');
            }
            out.push(c.to_ascii_uppercase());
        }
        out
    }

    impl<'a> ClockGen<'a> {
        fn parse_mul_div(name: &str) -> (&str, Frac) {
            if let Some(i) = name.find("_div") {
                let n = &name[..i];
                if let Ok(val) = name[i + 4..].parse::<u32>() {
                    return (n, Frac { num: 1, denom: val });
                }
            }

            if let Some(i) = name.find("_mul") {
                let n = &name[..i];
                if let Ok(val) = name[i + 4..].parse::<u32>() {
                    return (n, Frac { num: val, denom: 1 });
                }
            }
            (name, Frac { num: 1, denom: 1 })
        }

        fn gen_clock(&mut self, peripheral: &str, name: &str) -> TokenStream {
            let name = name.to_ascii_lowercase();
            let (name, frac) = Self::parse_mul_div(&name);
            let clock_name = format_ident!("{}", name);
            self.clock_names.insert(name.to_string());

            let mut muldiv = quote!();
            if frac.num != 1 {
                let val = frac.num;
                muldiv.extend(quote!(* #val));
            }
            if frac.denom != 1 {
                let val = frac.denom;
                muldiv.extend(quote!(/ #val));
            }
            quote!(unsafe {
                unwrap!(
                    crate::rcc::get_freqs().#clock_name.to_hertz(),
                    "peripheral '{}' is configured to use the '{}' clock, which is not running. \
                    Either enable it in 'config.rcc' or change 'config.rcc.mux' to use another clock",
                    #peripheral,
                    #name
                )
                #muldiv
            })
        }

        fn resolve_mux(
            &self,
            mux: &PeripheralRccRegister,
        ) -> (proc_macro2::Ident, proc_macro2::Ident, proc_macro2::Ident, Vec<String>) {
            let ir = &self.rcc_registers.ir;
            let fieldset_name = mux.register.to_ascii_lowercase();
            let fieldset = ir
                .fieldsets
                .iter()
                .find(|i| i.name.eq_ignore_ascii_case(&fieldset_name))
                .unwrap();
            let field_name = mux.field.to_ascii_lowercase();
            let field = fieldset.fields.iter().find(|i| i.name == field_name).unwrap();
            let enum_name = field.enumm.unwrap();
            let enumm = ir.enums.iter().find(|i| i.name == enum_name).unwrap();
            let variants = enumm
                .variants
                .iter()
                .filter(|v| v.name != "Disable")
                .map(|v| v.name.to_string())
                .collect();

            (
                format_ident!("{}", fieldset_name),
                format_ident!("{}", field_name),
                format_ident!("{}", enum_name),
                variants,
            )
        }

        fn is_stop_clock(name: &str) -> bool {
            let lower = name.to_ascii_lowercase();
            let (base, _) = Self::parse_mul_div(&lower);
            matches!(base, "hsi" | "hsi16" | "hsi_ker" | "hsik" | "hsiker" | "lse" | "lsi")
        }

        fn gen_mux(&mut self, peripheral: &str, mux: &PeripheralRccRegister) -> TokenStream {
            let (fieldset_name, field_name, enum_name, variants) = self.resolve_mux(mux);

            self.muxes
                .insert((fieldset_name.clone(), field_name.clone(), enum_name.clone()));

            let mut match_arms = TokenStream::new();

            for v_name in variants {
                let variant_name = format_ident!("{}", v_name);
                let upper_snake = pascal_to_upper_snake(&v_name);
                let expr = if let Some(mux) = self.chained_muxes.get(upper_snake.as_str()).cloned() {
                    self.gen_mux(peripheral, &mux)
                } else {
                    self.gen_clock(peripheral, &upper_snake)
                };
                match_arms.extend(quote! {
                    crate::pac::rcc::vals::#enum_name::#variant_name => #expr,
                });
            }

            quote! {
                match crate::pac::RCC.#fieldset_name().read().#field_name() {
                    #match_arms
                    #[allow(unreachable_patterns)]
                    _ => panic!(
                        "attempted to use peripheral '{}' but its clock mux is not set to a valid \
                         clock. Change 'config.rcc.mux' to another clock.",
                        #peripheral
                    )
                }
            }
        }

        fn gen_mux_survives_stop(&self, mux: &PeripheralRccRegister) -> TokenStream {
            let (fieldset_name, field_name, enum_name, variants) = self.resolve_mux(mux);

            let mut match_arms = TokenStream::new();

            for v_name in variants {
                let variant_name = format_ident!("{}", v_name);
                let upper_snake = pascal_to_upper_snake(&v_name);
                let expr = if let Some(mux) = self.chained_muxes.get(upper_snake.as_str()) {
                    self.gen_mux_survives_stop(mux)
                } else {
                    let survives = Self::is_stop_clock(&upper_snake);
                    quote! { #survives }
                };
                match_arms.extend(quote! {
                    crate::pac::rcc::vals::#enum_name::#variant_name => #expr,
                });
            }

            quote! {
                match crate::pac::RCC.#fieldset_name().read().#field_name() {
                    #match_arms
                    #[allow(unreachable_patterns)]
                    _ => false,
                }
            }
        }

        fn gen_kernel_survives_stop(&self, kernel_clock: &PeripheralRccKernelClock) -> TokenStream {
            match kernel_clock {
                PeripheralRccKernelClock::Clock(clock) => {
                    let survives = Self::is_stop_clock(clock);
                    quote! { #survives }
                }
                PeripheralRccKernelClock::Mux(mux) => {
                    if let (Some(register), Some(field)) = (mux.register, mux.field) {
                        self.gen_mux_survives_stop(&PeripheralRccRegister { register, field })
                    } else if let Some(clock) = mux.clock {
                        let survives = Self::is_stop_clock(clock);
                        quote! { #survives }
                    } else {
                        quote! { false }
                    }
                }
            }
        }

        /// Wrap a kernel clock expression in a runtime read of its prescaler field,
        /// dividing/multiplying accordingly (e.g. F1 `CFGR/ADCPRE`, C5
        /// `CCIPR2/ADCDACPRE`).
        fn wrap_prescaler(
            &mut self,
            peripheral: &str,
            freq: TokenStream,
            prescaler: &PeripheralRccRegister,
        ) -> TokenStream {
            let ir = &self.rcc_registers.ir;
            let fieldset_name = prescaler.register.to_ascii_lowercase();
            let fieldset = ir
                .fieldsets
                .iter()
                .find(|i| i.name.eq_ignore_ascii_case(&fieldset_name))
                .unwrap();
            let field_name = prescaler.field.to_ascii_lowercase();
            let field = fieldset.fields.iter().find(|i| i.name == field_name).unwrap();
            let enum_name = field.enumm.unwrap();
            let enumm = ir.enums.iter().find(|i| i.name == enum_name).unwrap();

            let fieldset_name = format_ident!("{}", fieldset_name);
            let field_name = format_ident!("{}", field_name);
            let enum_name = format_ident!("{}", enum_name);

            let mut match_arms = TokenStream::new();
            for v in enumm.variants.iter() {
                let variant_name = format_ident!("{}", v.name);
                let (op, val): (_, u32) =
                    if let Some(n) = v.name.strip_prefix("Div").and_then(|x| x.parse::<u32>().ok()) {
                        (quote!(/), n)
                    } else if let Some(n) = v.name.strip_prefix("Mul").and_then(|x| x.parse::<u32>().ok()) {
                        (quote!(*), n)
                    } else {
                        panic!("unsupported clock prescaler variant {} in {}", v.name, enum_name)
                    };
                match_arms.extend(quote! {
                    crate::pac::rcc::vals::#enum_name::#variant_name => freq #op #val,
                });
            }

            quote! {
                {
                    let freq = #freq;
                    match crate::pac::RCC.#fieldset_name().read().#field_name() {
                        #match_arms
                        #[allow(unreachable_patterns)]
                        _ => panic!(
                            "attempted to use peripheral '{}' but its clock prescaler is not set to \
                             a valid value. Change 'config.rcc.mux' to another clock.",
                            #peripheral
                        )
                    }
                }
            }
        }

        /// Kernel clock from the consolidated metapac `PeripheralRccMux`: a mux, a
        /// parent clock (no mux), or either of those behind a prescaler.
        fn gen_kernel(&mut self, peripheral: &str, mux: &PeripheralRccMux) -> TokenStream {
            let base = if let (Some(register), Some(field)) = (mux.register, mux.field) {
                self.gen_mux(peripheral, &PeripheralRccRegister { register, field })
            } else if let Some(clock) = mux.clock {
                self.gen_clock(peripheral, clock)
            } else {
                panic!(
                    "peripheral '{}' has a kernel clock with neither a mux field nor a parent clock",
                    peripheral
                )
            };
            match &mux.prescaler {
                Some(prescaler) => self.wrap_prescaler(peripheral, base, prescaler),
                None => base,
            }
        }
    }

    let mut refcount_idxs = BTreeSet::new();

    for p in METADATA.peripherals {
        if !singletons.contains(&p.name.to_string()) {
            continue;
        }

        if let Some(rcc) = &p.rcc {
            let rst_reg = rcc.reset.as_ref();
            let en_reg = rcc.enable.as_ref().unwrap();
            let pname = format_ident!("{}", p.name);

            let get_offset_and_bit = |reg: &PeripheralRccRegister| -> TokenStream {
                let reg_offset = rcc_block
                    .items
                    .iter()
                    .find(|i| i.name.eq_ignore_ascii_case(reg.register))
                    .unwrap()
                    .byte_offset;
                let reg_offset: u8 = (reg_offset / 4).try_into().unwrap();

                let bit_offset = &rcc_registers
                    .ir
                    .fieldsets
                    .iter()
                    .find(|i| i.name.eq_ignore_ascii_case(reg.register))
                    .unwrap()
                    .fields
                    .iter()
                    .find(|i| i.name.eq_ignore_ascii_case(reg.field))
                    .unwrap()
                    .bit_offset;
                let BitOffset::Regular(bit_offset) = bit_offset else {
                    panic!("cursed bit offset")
                };
                let bit_offset: u8 = bit_offset.offset.try_into().unwrap();

                quote! { (#reg_offset, #bit_offset) }
            };

            let reset_offset_and_bit = match rst_reg {
                Some(rst_reg) => {
                    let reset_offset_and_bit = get_offset_and_bit(rst_reg);
                    quote! { Some(#reset_offset_and_bit) }
                }
                None => quote! { None },
            };
            let enable_offset_and_bit = get_offset_and_bit(en_reg);
            let stop_enable_offset_and_bit = match rcc.stop_enable.as_ref() {
                Some(stop_en) => {
                    let offset_and_bit = get_offset_and_bit(stop_en);
                    quote! { Some(#offset_and_bit) }
                }
                None => quote! { None },
            };

            let needs_refcount = *rcc_field_count.get(&(en_reg.register, en_reg.field)).unwrap() > 1;
            let refcount_idx = if needs_refcount {
                let refcount_idx = format_ident!("{}_{}", en_reg.register, en_reg.field);
                let quoted = quote! { Some(RefcountIndex::#refcount_idx) };
                refcount_idxs.insert(refcount_idx);
                quoted
            } else {
                quote! { None }
            };

            let clock_frequency = match &rcc.kernel_clock {
                PeripheralRccKernelClock::Clock(clock) => clock_gen.gen_clock(p.name, clock),
                PeripheralRccKernelClock::Mux(mux) => clock_gen.gen_kernel(p.name, mux),
            };

            let bus_clock_frequency = clock_gen.gen_clock(p.name, rcc.bus_clock);
            let kernel_survives_stop_impl = if p.name.contains("UART")
                || p.name.contains("USART")
                || p.name.contains("I2C")
                || p.name.starts_with("SPI")
            {
                let survives = clock_gen.gen_kernel_survives_stop(&rcc.kernel_clock);
                quote! {
                    #[cfg(feature = "low-power")]
                    fn kernel_clock_survives_stop() -> bool {
                        #survives
                    }
                }
            } else {
                quote!()
            };

            // A refcount leak can result if the same field is shared by peripherals with different stop modes
            // This condition should be checked in stm32-data
            let stop_mode = legacy_stop_mode(&chip_name, p.name);
            let stop_mode = quote! { crate::rcc::StopMode::#stop_mode };

            g.extend(quote! {
                impl crate::rcc::SealedRccPeripheral for peripherals::#pname {
                    fn frequency() -> crate::time::Hertz {
                        #clock_frequency
                    }
                    fn bus_frequency() -> crate::time::Hertz {
                        #bus_clock_frequency
                    }
                    #kernel_survives_stop_impl

                    const RCC_INFO: crate::rcc::RccInfo = unsafe {
                        crate::rcc::RccInfo::new(
                            #reset_offset_and_bit,
                            #enable_offset_and_bit,
                            #refcount_idx,
                            #[cfg(feature = "low-power")]
                            #stop_enable_offset_and_bit,
                            #[cfg(feature = "low-power")]
                            #stop_mode,
                        )
                    };
                }

                impl crate::rcc::RccPeripheral for peripherals::#pname {}
            });
        }
    }

    // Generate the I2S clock accessor for every I2S-capable SPI. The I2S clock
    // is usually just the SPI kernel clock, but when the metadata describes a
    // separate kernel clock for the I2S extension block (e.g. STM32F3, where it
    // is the RCC_CFGR.I2SSRC mux, resolved at runtime), the I2S driver uses that
    // instead. This must run before the clock/mux tables below are generated,
    // since it can register additional clocks and muxes.
    for (p, regs) in &peripheral_list {
        if regs.kind != "spi" || !regs.version.contains("i2s") {
            continue;
        }
        let Some(peri) = p.name.strip_prefix("SPI") else {
            continue;
        };
        let spi_peri = format_ident!("{}", p.name);

        let ext = i2s_map
            .get(format!("I2S{}", peri).as_str())
            .and_then(|ep| ep.rcc.as_ref().map(|r| (ep.name, r)));
        let (clk_peri, rcc) = match ext {
            Some(ext) => ext,
            None => (p.name, p.rcc.as_ref().expect("SPI peripheral without rcc")),
        };
        let i2s_clock = match &rcc.kernel_clock {
            PeripheralRccKernelClock::Clock(clock) => clock_gen.gen_clock(clk_peri, clock),
            PeripheralRccKernelClock::Mux(mux) => clock_gen.gen_kernel(clk_peri, mux),
        };

        g.extend(quote! {
            impl_i2s_clock!(#spi_peri, #i2s_clock);
        });
    }

    g.extend({
        let refcounts_len = refcount_idxs.len();
        let refcount_zeros: TokenStream = refcount_idxs.iter().map(|_| quote! { 0u8, }).collect();
        let repr = (!refcount_idxs.is_empty()).then(|| quote! { #[repr(u8)] });
        let refcount_idxs = refcount_idxs.iter();
        quote! {
            pub(crate) static mut REFCOUNTS: [u8; #refcounts_len] = [#refcount_zeros];

            #repr
            #[allow(non_camel_case_types)]
            #[derive(Clone, Copy)]
            pub(crate) enum RefcountIndex {
                #(#refcount_idxs),*
            }
        }
    });

    let struct_fields: Vec<_> = clock_gen
        .muxes
        .iter()
        .map(|(_fieldset, fieldname, enum_name)| {
            quote! {
                pub #fieldname: #enum_name
            }
        })
        .collect();

    let mut inits = TokenStream::new();
    for fieldset in clock_gen
        .muxes
        .iter()
        .map(|(f, _, _)| f)
        .collect::<BTreeSet<_>>()
        .into_iter()
    {
        let setters: Vec<_> = clock_gen
            .muxes
            .iter()
            .filter(|(f, _, _)| f == fieldset)
            .map(|(_, fieldname, _)| {
                let setter = format_ident!("set_{}", fieldname);
                quote! {
                    w.#setter(self.#fieldname);
                }
            })
            .collect();

        inits.extend(quote! {
            crate::pac::RCC.#fieldset().modify(|w| {
                #(#setters)*
            });
        })
    }

    let enum_names: BTreeSet<_> = clock_gen.muxes.iter().map(|(_, _, enum_name)| enum_name).collect();

    g.extend(quote! {
        pub mod mux {
            #(pub use crate::pac::rcc::vals::#enum_names as #enum_names; )*

            #[derive(Clone, Copy)]
            #[non_exhaustive]
            pub struct ClockMux {
                #( #struct_fields, )*
            }

            impl ClockMux {
                pub(crate) const fn default() -> Self {
                    // safety: zero value is valid for all PAC enums.
                    unsafe { ::core::mem::zeroed() }
                }
            }

            impl Default for ClockMux {
                fn default() -> Self {
                    Self::default()
                }
            }

            impl ClockMux {
                pub(crate) fn init(&self) {
                    #inits
                }
            }
        }
    });

    // The kernel clock selected for an LPTIM time driver, so the driver can check that it can run
    // and whether it keeps running in Stop mode.
    if let Some(p) = METADATA.peripherals.iter().find(|p| p.name == time_driver_singleton)
        && p.registers.as_ref().is_some_and(|r| r.kind == "lptim")
        && let Some(rcc) = &p.rcc
        && let PeripheralRccKernelClock::Mux(mux) = &rcc.kernel_clock
        && let (Some(register), Some(field)) = (mux.register, mux.field)
    {
        let ir = &clock_gen.rcc_registers.ir;
        let fieldset_name = register.to_ascii_lowercase();
        let fieldset = ir
            .fieldsets
            .iter()
            .find(|i| i.name.eq_ignore_ascii_case(&fieldset_name))
            .unwrap();
        let field_name = field.to_ascii_lowercase();
        let field = fieldset.fields.iter().find(|i| i.name == field_name).unwrap();
        let enum_name = field.enumm.unwrap();
        let enumm = ir.enums.iter().find(|i| i.name == enum_name).unwrap();

        let mut name_arms = TokenStream::new();
        for v in enumm.variants {
            let variant = format_ident!("{}", v.name);
            let name = pascal_to_upper_snake(v.name);
            name_arms.extend(quote!(Sel::#variant => #name,));
        }
        let has = |name: &str| enumm.variants.iter().any(|v| v.name == name);
        let is_lsi = if has("Lsi") {
            quote!(sel() == Sel::Lsi)
        } else {
            quote!(false)
        };
        let is_lse = if has("Lse") {
            quote!(sel() == Sel::Lse)
        } else {
            quote!(false)
        };
        let is_hsi = if has("Hsi") {
            quote!(sel() == Sel::Hsi)
        } else {
            quote!(false)
        };

        let fieldset_name = format_ident!("{}", fieldset_name);
        let field_name = format_ident!("{}", field_name);
        let enum_name = format_ident!("{}", enum_name);
        g.extend(quote! {
            pub(crate) mod time_driver_clock {
                use crate::pac::rcc::vals::#enum_name as Sel;

                fn sel() -> Sel {
                    crate::pac::RCC.#fieldset_name().read().#field_name()
                }

                /// Name of the selected clock.
                pub(crate) fn name() -> &'static str {
                    #[allow(unreachable_patterns)]
                    match sel() {
                        #name_arms
                        _ => "?",
                    }
                }

                pub(crate) fn is_lsi() -> bool {
                    #is_lsi
                }

                pub(crate) fn is_lse() -> bool {
                    #is_lse
                }

                pub(crate) fn is_hsi() -> bool {
                    #is_hsi
                }
            }
        });
    }

    // Generate RCC
    clock_gen.clock_names.insert("sys".to_string());
    clock_gen.clock_names.insert("rtc".to_string());

    // STM32F2/F4/F7 SPI in I2S mode receives a clock input from the dedicated I2S PLL.
    // For this, there is an additional clock MUX, which is not present in other
    // peripherals and does not fit the current RCC structure of stm32-data.
    if (chip_name.starts_with("stm32f4") && !chip_name.starts_with("stm32f410"))
        || chip_name.starts_with("stm32f2")
        || chip_name.starts_with("stm32f7")
    {
        clock_gen.clock_names.insert("plli2s1_p".to_string());
        clock_gen.clock_names.insert("plli2s1_q".to_string());
        clock_gen.clock_names.insert("plli2s1_r".to_string());
    }

    let clock_idents: Vec<_> = clock_gen.clock_names.iter().map(|n| format_ident!("{}", n)).collect();
    g.extend(quote! {
        #[derive(Clone, Copy, Debug)]
        #[cfg_attr(feature = "defmt", derive(defmt::Format))]
        #[repr(C)]
        pub struct Clocks {
            #(
                pub #clock_idents: crate::time::MaybeHertz,
            )*
        }
    });

    let clocks_macro = quote!(
        macro_rules! set_clocks {
            ($($(#[$m:meta])* $k:ident: $v:expr,)*) => {
                {
                    #[allow(unused)]
                    struct Temp {
                        $($(#[$m])* $k: Option<crate::time::Hertz>,)*
                    }
                    let all = Temp {
                        $($(#[$m])* $k: $v,)*
                    };
                    crate::rcc::set_freqs(crate::rcc::Clocks {
                        #( #clock_idents: all.#clock_idents.into(), )*
                    });
                }
            };
        }
    );

    // ========
    // Generate fns to enable GPIO, DMA in RCC

    for kind in ["mdma", "dma", "bdma", "dmamux", "gpdma", "lpdma", "gpio"] {
        let mut gg = TokenStream::new();

        for (p, r) in &peripheral_list {
            if r.kind == kind
                && let Some(rcc) = &p.rcc
            {
                let en = rcc.enable.as_ref().unwrap();
                let en_reg = format_ident!("{}", en.register.to_ascii_lowercase());
                let set_en_field = format_ident!("set_{}", en.field.to_ascii_lowercase());
                gg.extend(quote! {
                    crate::pac::RCC.#en_reg().modify(|w| w.#set_en_field(true));
                });
                // enable for both cores or if the primary core goes in stop mode devices become unavailable!
                // particularly problematic for GPIOs and DMA
                if chip_name.starts_with("stm32wl5") {
                    // second core clock enable registers start with "c2"
                    let en_reg = format_ident!("c2{}", en.register.to_ascii_lowercase());
                    gg.extend(quote! {
                        crate::pac::RCC.#en_reg().modify(|w| w.#set_en_field(true));
                    });
                }
            }
        }

        if cfg!(feature = "gpio-init-analog") && kind == "gpio" {
            gg.extend(quote! {init_gpio_analog();});
        }

        let fname = format_ident!("init_{}", kind);
        g.extend(quote! {
            pub unsafe fn #fname(){
                #gg
            }
        })
    }

    // ========
    // Generate pin_trait_impl!

    #[rustfmt::skip]
    let mut signals: HashMap<(&str, &str), Vec<TokenStream>> = HashMap::new();
    for (key, value) in [
        // (kind, signal) => trait
        (("ucpd", "CC1"), quote!(crate::ucpd::Cc1Pin)),
        (("ucpd", "CC2"), quote!(crate::ucpd::Cc2Pin)),
        (("usart", "TX"), quote!(crate::usart::TxPin)),
        (("usart", "RX"), quote!(crate::usart::RxPin)),
        (("usart", "CTS"), quote!(crate::usart::CtsPin)),
        (("usart", "RTS"), quote!(crate::usart::RtsPin)),
        (("usart", "CK"), quote!(crate::usart::CkPin)),
        (("usart", "DE"), quote!(crate::usart::DePin)),
        (("lpuart", "TX"), quote!(crate::usart::TxPin)),
        (("lpuart", "RX"), quote!(crate::usart::RxPin)),
        (("lpuart", "CTS"), quote!(crate::usart::CtsPin)),
        (("lpuart", "RTS"), quote!(crate::usart::RtsPin)),
        (("lpuart", "CK"), quote!(crate::usart::CkPin)),
        (("lpuart", "DE"), quote!(crate::usart::DePin)),
        (("sai", "SCK_A"), quote!(crate::sai::SckPin<A>)),
        (("sai", "SCK_B"), quote!(crate::sai::SckPin<B>)),
        (("sai", "FS_A"), quote!(crate::sai::FsPin<A>)),
        (("sai", "FS_B"), quote!(crate::sai::FsPin<B>)),
        (("sai", "SD_A"), quote!(crate::sai::SdPin<A>)),
        (("sai", "SD_B"), quote!(crate::sai::SdPin<B>)),
        (("sai", "MCLK_A"), quote!(crate::sai::MclkPin<A>)),
        (("sai", "MCLK_B"), quote!(crate::sai::MclkPin<B>)),
        (("sai", "WS"), quote!(crate::sai::WsPin)),
        (("spi", "SCK"), quote!(crate::spi::SckPin)),
        (("spi", "MOSI"), quote!(crate::spi::MosiPin)),
        (("spi", "MISO"), quote!(crate::spi::MisoPin)),
        (("spi", "NSS"), quote!(crate::spi::CsPin)),
        (("spi", "I2S_MCK"), quote!(crate::spi::MckPin)),
        (("spi", "I2S_CK"), quote!(crate::spi::CkPin)),
        (("spi", "I2S_WS"), quote!(crate::spi::WsPin)),
        (("spi", "I2S_SD"), quote!(crate::spi::I2sSdPin)),
        (("spi", "I2S_SDI"), quote!(crate::spi::I2sSdPin)),
        (("spi", "I2S_SDO"), quote!(crate::spi::I2sSdPin)),
        (("spi", "I2S_ext_SD"), quote!(crate::spi::SdExtPin)),
        (("i2c", "SDA"), quote!(crate::i2c::SdaPin)),
        (("i2c", "SCL"), quote!(crate::i2c::SclPin)),
        (("i3c", "SDA"), quote!(crate::i3c::SdaPin)),
        (("i3c", "SCL"), quote!(crate::i3c::SclPin)),
        (("rcc", "MCO_1"), quote!(crate::rcc::McoPin)),
        (("rcc", "MCO_2"), quote!(crate::rcc::McoPin)),
        (("rcc", "MCO"), quote!(crate::rcc::McoPin)),
        (("comp", "OUT"), quote!(crate::comp::OutputPin)),
        (("dcmi", "D0"), quote!(crate::dcmi::D0Pin)),
        (("dcmi", "D1"), quote!(crate::dcmi::D1Pin)),
        (("dcmi", "D2"), quote!(crate::dcmi::D2Pin)),
        (("dcmi", "D3"), quote!(crate::dcmi::D3Pin)),
        (("dcmi", "D4"), quote!(crate::dcmi::D4Pin)),
        (("dcmi", "D5"), quote!(crate::dcmi::D5Pin)),
        (("dcmi", "D6"), quote!(crate::dcmi::D6Pin)),
        (("dcmi", "D7"), quote!(crate::dcmi::D7Pin)),
        (("dcmi", "D8"), quote!(crate::dcmi::D8Pin)),
        (("dcmi", "D9"), quote!(crate::dcmi::D9Pin)),
        (("dcmi", "D10"), quote!(crate::dcmi::D10Pin)),
        (("dcmi", "D11"), quote!(crate::dcmi::D11Pin)),
        (("dcmi", "D12"), quote!(crate::dcmi::D12Pin)),
        (("dcmi", "D13"), quote!(crate::dcmi::D13Pin)),
        (("dcmi", "HSYNC"), quote!(crate::dcmi::HSyncPin)),
        (("dcmi", "VSYNC"), quote!(crate::dcmi::VSyncPin)),
        (("dcmi", "PIXCLK"), quote!(crate::dcmi::PixClkPin)),
        (("pssi", "D0"), quote!(crate::pssi::D0Pin)),
        (("pssi", "D1"), quote!(crate::pssi::D1Pin)),
        (("pssi", "D2"), quote!(crate::pssi::D2Pin)),
        (("pssi", "D3"), quote!(crate::pssi::D3Pin)),
        (("pssi", "D4"), quote!(crate::pssi::D4Pin)),
        (("pssi", "D5"), quote!(crate::pssi::D5Pin)),
        (("pssi", "D6"), quote!(crate::pssi::D6Pin)),
        (("pssi", "D7"), quote!(crate::pssi::D7Pin)),
        (("pssi", "D8"), quote!(crate::pssi::D8Pin)),
        (("pssi", "D9"), quote!(crate::pssi::D9Pin)),
        (("pssi", "D10"), quote!(crate::pssi::D10Pin)),
        (("pssi", "D11"), quote!(crate::pssi::D11Pin)),
        (("pssi", "D12"), quote!(crate::pssi::D12Pin)),
        (("pssi", "D13"), quote!(crate::pssi::D13Pin)),
        (("pssi", "D14"), quote!(crate::pssi::D14Pin)),
        (("pssi", "D15"), quote!(crate::pssi::D15Pin)),
        (("pssi", "PDCK"), quote!(crate::pssi::PdckPin)),
        (("pssi", "DE"), quote!(crate::pssi::DePin)),
        (("pssi", "RDY"), quote!(crate::pssi::RdyPin)),
        (("mdios", "MDC"), quote!(crate::mdios::MdcPin)),
        (("mdios", "MDIO"), quote!(crate::mdios::MdioPin)),
        (("dsihost", "TE"), quote!(crate::dsihost::TePin)),
        (("ltdc", "CLK"), quote!(crate::ltdc::ClkPin)),
        (("ltdc", "HSYNC"), quote!(crate::ltdc::HsyncPin)),
        (("ltdc", "VSYNC"), quote!(crate::ltdc::VsyncPin)),
        (("ltdc", "DE"), quote!(crate::ltdc::DePin)),
        (("ltdc", "R0"), quote!(crate::ltdc::R0Pin)),
        (("ltdc", "R1"), quote!(crate::ltdc::R1Pin)),
        (("ltdc", "R2"), quote!(crate::ltdc::R2Pin)),
        (("ltdc", "R3"), quote!(crate::ltdc::R3Pin)),
        (("ltdc", "R4"), quote!(crate::ltdc::R4Pin)),
        (("ltdc", "R5"), quote!(crate::ltdc::R5Pin)),
        (("ltdc", "R6"), quote!(crate::ltdc::R6Pin)),
        (("ltdc", "R7"), quote!(crate::ltdc::R7Pin)),
        (("ltdc", "G0"), quote!(crate::ltdc::G0Pin)),
        (("ltdc", "G1"), quote!(crate::ltdc::G1Pin)),
        (("ltdc", "G2"), quote!(crate::ltdc::G2Pin)),
        (("ltdc", "G3"), quote!(crate::ltdc::G3Pin)),
        (("ltdc", "G4"), quote!(crate::ltdc::G4Pin)),
        (("ltdc", "G5"), quote!(crate::ltdc::G5Pin)),
        (("ltdc", "G6"), quote!(crate::ltdc::G6Pin)),
        (("ltdc", "G7"), quote!(crate::ltdc::G7Pin)),
        (("ltdc", "B0"), quote!(crate::ltdc::B0Pin)),
        (("ltdc", "B1"), quote!(crate::ltdc::B1Pin)),
        (("ltdc", "B2"), quote!(crate::ltdc::B2Pin)),
        (("ltdc", "B3"), quote!(crate::ltdc::B3Pin)),
        (("ltdc", "B4"), quote!(crate::ltdc::B4Pin)),
        (("ltdc", "B5"), quote!(crate::ltdc::B5Pin)),
        (("ltdc", "B6"), quote!(crate::ltdc::B6Pin)),
        (("ltdc", "B7"), quote!(crate::ltdc::B7Pin)),
        (("usb", "DP"), quote!(crate::usb::DpPin)),
        (("usb", "DM"), quote!(crate::usb::DmPin)),
        (("usb", "SOF"), quote!(crate::usb::SofPin)),
        (("otg", "DP"), quote!(crate::usb::DpPin)),
        (("otg", "DM"), quote!(crate::usb::DmPin)),
        (("otg", "ULPI_CK"), quote!(crate::usb::UlpiClkPin)),
        (("otg", "ULPI_DIR"), quote!(crate::usb::UlpiDirPin)),
        (("otg", "ULPI_NXT"), quote!(crate::usb::UlpiNxtPin)),
        (("otg", "ULPI_STP"), quote!(crate::usb::UlpiStpPin)),
        (("otg", "ULPI_D0"), quote!(crate::usb::UlpiD0Pin)),
        (("otg", "ULPI_D1"), quote!(crate::usb::UlpiD1Pin)),
        (("otg", "ULPI_D2"), quote!(crate::usb::UlpiD2Pin)),
        (("otg", "ULPI_D3"), quote!(crate::usb::UlpiD3Pin)),
        (("otg", "ULPI_D4"), quote!(crate::usb::UlpiD4Pin)),
        (("otg", "ULPI_D5"), quote!(crate::usb::UlpiD5Pin)),
        (("otg", "ULPI_D6"), quote!(crate::usb::UlpiD6Pin)),
        (("otg", "ULPI_D7"), quote!(crate::usb::UlpiD7Pin)),
        (("can", "TX"), quote!(crate::can::TxPin)),
        (("can", "RX"), quote!(crate::can::RxPin)),
        (("eth", "REF_CLK"), quote!(crate::eth::RefClkPin)),
        (("eth", "RX_CLK"), quote!(crate::eth::RXClkPin)),
        (("eth", "TX_CLK"), quote!(crate::eth::TXClkPin)),
        (("eth", "MDIO"), quote!(crate::eth::MDIOPin)),
        (("eth", "MDC"), quote!(crate::eth::MDCPin)),
        (("eth", "CRS_DV"), quote!(crate::eth::CRSPin)),
        (("eth", "RX_DV"), quote!(crate::eth::RXDVPin)),
        (("eth", "RXD0"), quote!(crate::eth::RXD0Pin)),
        (("eth", "RXD1"), quote!(crate::eth::RXD1Pin)),
        (("eth", "RXD2"), quote!(crate::eth::RXD2Pin)),
        (("eth", "RXD3"), quote!(crate::eth::RXD3Pin)),
        (("eth", "TXD0"), quote!(crate::eth::TXD0Pin)),
        (("eth", "TXD1"), quote!(crate::eth::TXD1Pin)),
        (("eth", "TXD2"), quote!(crate::eth::TXD2Pin)),
        (("eth", "TXD3"), quote!(crate::eth::TXD3Pin)),
        (("eth", "TX_EN"), quote!(crate::eth::TXEnPin)),
        (("eth", "RGMII_GTX_CLK"), quote!(crate::eth::RGMIIGTXClkPin)),
        (("eth", "RGMII_RX_CLK"), quote!(crate::eth::RGMIIRXClkPin)),
        (("eth", "RGMII_RX_CTL"), quote!(crate::eth::RGMIIRXCtlPin)),
        (("eth", "RGMII_TX_CTL"), quote!(crate::eth::RGMIITXCtlPin)),
        (("eth", "RGMII_RXD0"), quote!(crate::eth::RGMIIRXD0Pin)),
        (("eth", "RGMII_RXD1"), quote!(crate::eth::RGMIIRXD1Pin)),
        (("eth", "RGMII_RXD2"), quote!(crate::eth::RGMIIRXD2Pin)),
        (("eth", "RGMII_RXD3"), quote!(crate::eth::RGMIIRXD3Pin)),
        (("eth", "RGMII_TXD0"), quote!(crate::eth::RGMIITXD0Pin)),
        (("eth", "RGMII_TXD1"), quote!(crate::eth::RGMIITXD1Pin)),
        (("eth", "RGMII_TXD2"), quote!(crate::eth::RGMIITXD2Pin)),
        (("eth", "RGMII_TXD3"), quote!(crate::eth::RGMIITXD3Pin)),
        (("eth", "RGMII_CLK125"), quote!(crate::eth::RGMIICLK125Pin)),
        (("fmc", "A0"), quote!(crate::fmc::A0Pin)),
        (("fmc", "A1"), quote!(crate::fmc::A1Pin)),
        (("fmc", "A2"), quote!(crate::fmc::A2Pin)),
        (("fmc", "A3"), quote!(crate::fmc::A3Pin)),
        (("fmc", "A4"), quote!(crate::fmc::A4Pin)),
        (("fmc", "A5"), quote!(crate::fmc::A5Pin)),
        (("fmc", "A6"), quote!(crate::fmc::A6Pin)),
        (("fmc", "A7"), quote!(crate::fmc::A7Pin)),
        (("fmc", "A8"), quote!(crate::fmc::A8Pin)),
        (("fmc", "A9"), quote!(crate::fmc::A9Pin)),
        (("fmc", "A10"), quote!(crate::fmc::A10Pin)),
        (("fmc", "A11"), quote!(crate::fmc::A11Pin)),
        (("fmc", "A12"), quote!(crate::fmc::A12Pin)),
        (("fmc", "A13"), quote!(crate::fmc::A13Pin)),
        (("fmc", "A14"), quote!(crate::fmc::A14Pin)),
        (("fmc", "A15"), quote!(crate::fmc::A15Pin)),
        (("fmc", "A16"), quote!(crate::fmc::A16Pin)),
        (("fmc", "A17"), quote!(crate::fmc::A17Pin)),
        (("fmc", "A18"), quote!(crate::fmc::A18Pin)),
        (("fmc", "A19"), quote!(crate::fmc::A19Pin)),
        (("fmc", "A20"), quote!(crate::fmc::A20Pin)),
        (("fmc", "A21"), quote!(crate::fmc::A21Pin)),
        (("fmc", "A22"), quote!(crate::fmc::A22Pin)),
        (("fmc", "A23"), quote!(crate::fmc::A23Pin)),
        (("fmc", "A24"), quote!(crate::fmc::A24Pin)),
        (("fmc", "A25"), quote!(crate::fmc::A25Pin)),
        (("fmc", "D0"), quote!(crate::fmc::D0Pin)),
        (("fmc", "D1"), quote!(crate::fmc::D1Pin)),
        (("fmc", "D2"), quote!(crate::fmc::D2Pin)),
        (("fmc", "D3"), quote!(crate::fmc::D3Pin)),
        (("fmc", "D4"), quote!(crate::fmc::D4Pin)),
        (("fmc", "D5"), quote!(crate::fmc::D5Pin)),
        (("fmc", "D6"), quote!(crate::fmc::D6Pin)),
        (("fmc", "D7"), quote!(crate::fmc::D7Pin)),
        (("fmc", "D8"), quote!(crate::fmc::D8Pin)),
        (("fmc", "D9"), quote!(crate::fmc::D9Pin)),
        (("fmc", "D10"), quote!(crate::fmc::D10Pin)),
        (("fmc", "D11"), quote!(crate::fmc::D11Pin)),
        (("fmc", "D12"), quote!(crate::fmc::D12Pin)),
        (("fmc", "D13"), quote!(crate::fmc::D13Pin)),
        (("fmc", "D14"), quote!(crate::fmc::D14Pin)),
        (("fmc", "D15"), quote!(crate::fmc::D15Pin)),
        (("fmc", "D16"), quote!(crate::fmc::D16Pin)),
        (("fmc", "D17"), quote!(crate::fmc::D17Pin)),
        (("fmc", "D18"), quote!(crate::fmc::D18Pin)),
        (("fmc", "D19"), quote!(crate::fmc::D19Pin)),
        (("fmc", "D20"), quote!(crate::fmc::D20Pin)),
        (("fmc", "D21"), quote!(crate::fmc::D21Pin)),
        (("fmc", "D22"), quote!(crate::fmc::D22Pin)),
        (("fmc", "D23"), quote!(crate::fmc::D23Pin)),
        (("fmc", "D24"), quote!(crate::fmc::D24Pin)),
        (("fmc", "D25"), quote!(crate::fmc::D25Pin)),
        (("fmc", "D26"), quote!(crate::fmc::D26Pin)),
        (("fmc", "D27"), quote!(crate::fmc::D27Pin)),
        (("fmc", "D28"), quote!(crate::fmc::D28Pin)),
        (("fmc", "D29"), quote!(crate::fmc::D29Pin)),
        (("fmc", "D30"), quote!(crate::fmc::D30Pin)),
        (("fmc", "D31"), quote!(crate::fmc::D31Pin)),
        (("fmc", "DA0"), quote!(crate::fmc::DA0Pin)),
        (("fmc", "DA1"), quote!(crate::fmc::DA1Pin)),
        (("fmc", "DA2"), quote!(crate::fmc::DA2Pin)),
        (("fmc", "DA3"), quote!(crate::fmc::DA3Pin)),
        (("fmc", "DA4"), quote!(crate::fmc::DA4Pin)),
        (("fmc", "DA5"), quote!(crate::fmc::DA5Pin)),
        (("fmc", "DA6"), quote!(crate::fmc::DA6Pin)),
        (("fmc", "DA7"), quote!(crate::fmc::DA7Pin)),
        (("fmc", "DA8"), quote!(crate::fmc::DA8Pin)),
        (("fmc", "DA9"), quote!(crate::fmc::DA9Pin)),
        (("fmc", "DA10"), quote!(crate::fmc::DA10Pin)),
        (("fmc", "DA11"), quote!(crate::fmc::DA11Pin)),
        (("fmc", "DA12"), quote!(crate::fmc::DA12Pin)),
        (("fmc", "DA13"), quote!(crate::fmc::DA13Pin)),
        (("fmc", "DA14"), quote!(crate::fmc::DA14Pin)),
        (("fmc", "DA15"), quote!(crate::fmc::DA15Pin)),
        (("fmc", "SDNWE"), quote!(crate::fmc::SDNWEPin)),
        (("fmc", "SDNCAS"), quote!(crate::fmc::SDNCASPin)),
        (("fmc", "SDNRAS"), quote!(crate::fmc::SDNRASPin)),
        (("fmc", "SDNE0"), quote!(crate::fmc::SDNE0Pin)),
        (("fmc", "SDNE1"), quote!(crate::fmc::SDNE1Pin)),
        (("fmc", "SDCKE0"), quote!(crate::fmc::SDCKE0Pin)),
        (("fmc", "SDCKE1"), quote!(crate::fmc::SDCKE1Pin)),
        (("fmc", "SDCLK"), quote!(crate::fmc::SDCLKPin)),
        (("fmc", "NBL0"), quote!(crate::fmc::NBL0Pin)),
        (("fmc", "NBL1"), quote!(crate::fmc::NBL1Pin)),
        (("fmc", "NBL2"), quote!(crate::fmc::NBL2Pin)),
        (("fmc", "NBL3"), quote!(crate::fmc::NBL3Pin)),
        (("fmc", "INT"), quote!(crate::fmc::INTPin)),
        (("fmc", "NL"), quote!(crate::fmc::NLPin)),
        (("fmc", "NWAIT"), quote!(crate::fmc::NWaitPin)),
        (("fmc", "NE1"), quote!(crate::fmc::NE1Pin)),
        (("fmc", "NE2"), quote!(crate::fmc::NE2Pin)),
        (("fmc", "NE3"), quote!(crate::fmc::NE3Pin)),
        (("fmc", "NE4"), quote!(crate::fmc::NE4Pin)),
        (("fmc", "NCE"), quote!(crate::fmc::NCEPin)),
        (("fmc", "NOE"), quote!(crate::fmc::NOEPin)),
        (("fmc", "NWE"), quote!(crate::fmc::NWEPin)),
        (("fmc", "CLK"), quote!(crate::fmc::ClkPin)),
        (("fmc", "BA0"), quote!(crate::fmc::BA0Pin)),
        (("fmc", "BA1"), quote!(crate::fmc::BA1Pin)),
        (("timer", "CH1"), quote!(crate::timer::TimerPin<Ch1>)),
        (("timer", "CH1N"), quote!(crate::timer::TimerComplementaryPin<Ch1>)),
        (("timer", "CH2"), quote!(crate::timer::TimerPin<Ch2>)),
        (("timer", "CH2N"), quote!(crate::timer::TimerComplementaryPin<Ch2>)),
        (("timer", "CH3"), quote!(crate::timer::TimerPin<Ch3>)),
        (("timer", "CH3N"), quote!(crate::timer::TimerComplementaryPin<Ch3>)),
        (("timer", "CH4"), quote!(crate::timer::TimerPin<Ch4>)),
        (("timer", "CH4N"), quote!(crate::timer::TimerComplementaryPin<Ch4>)),
        (("timer", "ETR"), quote!(crate::timer::ExternalTriggerPin)),
        (("timer", "BKIN"), quote!(crate::timer::BreakInputPin<BkIn1>)),
        (
            ("timer", "BKIN_COMP1"),
            quote!(crate::timer::BreakInputComparator1Pin<BkIn1>),
        ),
        (
            ("timer", "BKIN_COMP2"),
            quote!(crate::timer::BreakInputComparator2Pin<BkIn1>),
        ),
        (("timer", "BKIN2"), quote!(crate::timer::BreakInputPin<BkIn2>)),
        (
            ("timer", "BKIN2_COMP1"),
            quote!(crate::timer::BreakInputComparator1Pin<BkIn2>),
        ),
        (
            ("timer", "BKIN2_COMP2"),
            quote!(crate::timer::BreakInputComparator2Pin<BkIn2>),
        ),
        (("hrtim", "CHA1"), quote!(crate::hrtim::Out1Pin<TimA>)),
        (("hrtim", "CHA2"), quote!(crate::hrtim::Out2Pin<TimA>)),
        (("hrtim", "CHB1"), quote!(crate::hrtim::Out1Pin<TimB>)),
        (("hrtim", "CHB2"), quote!(crate::hrtim::Out2Pin<TimB>)),
        (("hrtim", "CHC1"), quote!(crate::hrtim::Out1Pin<TimC>)),
        (("hrtim", "CHC2"), quote!(crate::hrtim::Out2Pin<TimC>)),
        (("hrtim", "CHD1"), quote!(crate::hrtim::Out1Pin<TimD>)),
        (("hrtim", "CHD2"), quote!(crate::hrtim::Out2Pin<TimD>)),
        (("hrtim", "CHE1"), quote!(crate::hrtim::Out1Pin<TimE>)),
        (("hrtim", "CHE2"), quote!(crate::hrtim::Out2Pin<TimE>)),
        (("hrtim", "CHF1"), quote!(crate::hrtim::Out1Pin<TimF>)),
        (("hrtim", "CHF2"), quote!(crate::hrtim::Out2Pin<TimF>)),
        (("lptim", "CH1"), quote!(crate::lptim::Channel1Pin)),
        (("lptim", "CH2"), quote!(crate::lptim::Channel2Pin)),
        (("lptim", "OUT"), quote!(crate::lptim::OutputPin)),
        (("sdmmc", "CK"), quote!(crate::sdmmc::CkPin)),
        (("sdmmc", "CKIN"), quote!(crate::sdmmc::CkinPin)),
        (("sdmmc", "CMD"), quote!(crate::sdmmc::CmdPin)),
        (("sdmmc", "D0"), quote!(crate::sdmmc::D0Pin)),
        (("sdmmc", "D1"), quote!(crate::sdmmc::D1Pin)),
        (("sdmmc", "D2"), quote!(crate::sdmmc::D2Pin)),
        (("sdmmc", "D3"), quote!(crate::sdmmc::D3Pin)),
        (("sdmmc", "D4"), quote!(crate::sdmmc::D4Pin)),
        (("sdmmc", "D5"), quote!(crate::sdmmc::D5Pin)),
        (("sdmmc", "D6"), quote!(crate::sdmmc::D6Pin)),
        (("sdmmc", "D7"), quote!(crate::sdmmc::D7Pin)),
        (("sdmmc", "D8"), quote!(crate::sdmmc::D8Pin)),
        (("quadspi", "BK1_IO0"), quote!(crate::qspi::BK1D0Pin)),
        (("quadspi", "BK1_IO1"), quote!(crate::qspi::BK1D1Pin)),
        (("quadspi", "BK1_IO2"), quote!(crate::qspi::BK1D2Pin)),
        (("quadspi", "BK1_IO3"), quote!(crate::qspi::BK1D3Pin)),
        (("quadspi", "BK1_NCS"), quote!(crate::qspi::BK1NSSPin)),
        (("quadspi", "BK2_IO0"), quote!(crate::qspi::BK2D0Pin)),
        (("quadspi", "BK2_IO1"), quote!(crate::qspi::BK2D1Pin)),
        (("quadspi", "BK2_IO2"), quote!(crate::qspi::BK2D2Pin)),
        (("quadspi", "BK2_IO3"), quote!(crate::qspi::BK2D3Pin)),
        (("quadspi", "BK2_NCS"), quote!(crate::qspi::BK2NSSPin)),
        (("quadspi", "CLK"), quote!(crate::qspi::SckPin)),
        (("octospi", "IO0"), quote!(crate::ospi::D0Pin)),
        (("octospi", "IO1"), quote!(crate::ospi::D1Pin)),
        (("octospi", "IO2"), quote!(crate::ospi::D2Pin)),
        (("octospi", "IO3"), quote!(crate::ospi::D3Pin)),
        (("octospi", "IO4"), quote!(crate::ospi::D4Pin)),
        (("octospi", "IO5"), quote!(crate::ospi::D5Pin)),
        (("octospi", "IO6"), quote!(crate::ospi::D6Pin)),
        (("octospi", "IO7"), quote!(crate::ospi::D7Pin)),
        (("octospi", "DQS"), quote!(crate::ospi::DQSPin)),
        (("octospi", "NCS"), quote!(crate::ospi::NSSPin)),
        (("octospi", "CLK"), quote!(crate::ospi::SckPin)),
        (("octospi", "NCLK"), quote!(crate::ospi::NckPin)),
        // when using IOL_PGROUP = IO3-0 (unswapped)
        (
            ("octospim", "P1_IO0"),
            quote!(crate::ospi::D0Src<{ crate::ospi::OCTOSPIM_P1_LOW }>),
        ),
        (
            ("octospim", "P1_IO1"),
            quote!(crate::ospi::D1Src<{ crate::ospi::OCTOSPIM_P1_LOW }>),
        ),
        (
            ("octospim", "P1_IO2"),
            quote!(crate::ospi::D2Src<{ crate::ospi::OCTOSPIM_P1_LOW }>),
        ),
        (
            ("octospim", "P1_IO3"),
            quote!(crate::ospi::D3Src<{ crate::ospi::OCTOSPIM_P1_LOW }>),
        ),
        // when using IOH_PGROUP = IO7-4 (unswapped)
        (
            ("octospim", "P1_IO4"),
            quote!(crate::ospi::D4Src<{ crate::ospi::OCTOSPIM_P1_HIGH }>),
        ),
        (
            ("octospim", "P1_IO5"),
            quote!(crate::ospi::D5Src<{ crate::ospi::OCTOSPIM_P1_HIGH }>),
        ),
        (
            ("octospim", "P1_IO6"),
            quote!(crate::ospi::D6Src<{ crate::ospi::OCTOSPIM_P1_HIGH }>),
        ),
        (
            ("octospim", "P1_IO7"),
            quote!(crate::ospi::D7Src<{ crate::ospi::OCTOSPIM_P1_HIGH }>),
        ),
        // when using IOL_PGROUP = IO7-4 (swapped)
        (
            ("octospim", "P1_IO4"),
            quote!(crate::ospi::D0Src<{ crate::ospi::OCTOSPIM_P1_HIGH }>),
        ),
        (
            ("octospim", "P1_IO5"),
            quote!(crate::ospi::D1Src<{ crate::ospi::OCTOSPIM_P1_HIGH }>),
        ),
        (
            ("octospim", "P1_IO6"),
            quote!(crate::ospi::D2Src<{ crate::ospi::OCTOSPIM_P1_HIGH }>),
        ),
        (
            ("octospim", "P1_IO7"),
            quote!(crate::ospi::D3Src<{ crate::ospi::OCTOSPIM_P1_HIGH }>),
        ),
        // when using IOH_PGROUP = IO3-0 (swapped)
        (
            ("octospim", "P1_IO0"),
            quote!(crate::ospi::D4Src<{ crate::ospi::OCTOSPIM_P1_LOW }>),
        ),
        (
            ("octospim", "P1_IO1"),
            quote!(crate::ospi::D5Src<{ crate::ospi::OCTOSPIM_P1_LOW }>),
        ),
        (
            ("octospim", "P1_IO2"),
            quote!(crate::ospi::D6Src<{ crate::ospi::OCTOSPIM_P1_LOW }>),
        ),
        (
            ("octospim", "P1_IO3"),
            quote!(crate::ospi::D7Src<{ crate::ospi::OCTOSPIM_P1_LOW }>),
        ),
        (
            ("octospim", "P1_DQS"),
            quote!(crate::ospi::DQSSrc<{ crate::ospi::OCTOSPIM_P1_CTRL }>),
        ),
        (
            ("octospim", "P1_NCS"),
            quote!(crate::ospi::NSSSrc<{ crate::ospi::OCTOSPIM_P1_CTRL }>),
        ),
        (
            ("octospim", "P1_CLK"),
            quote!(crate::ospi::SckSrc<{ crate::ospi::OCTOSPIM_P1_CTRL }>),
        ),
        (
            ("octospim", "P1_NCLK"),
            quote!(crate::ospi::NckSrc<{ crate::ospi::OCTOSPIM_P1_CTRL }>),
        ),
        // when using IOL_PGROUP = IO3-0 (unswapped)
        (
            ("octospim", "P2_IO0"),
            quote!(crate::ospi::D0Src<{ crate::ospi::OCTOSPIM_P2_LOW }>),
        ),
        (
            ("octospim", "P2_IO1"),
            quote!(crate::ospi::D1Src<{ crate::ospi::OCTOSPIM_P2_LOW }>),
        ),
        (
            ("octospim", "P2_IO2"),
            quote!(crate::ospi::D2Src<{ crate::ospi::OCTOSPIM_P2_LOW }>),
        ),
        (
            ("octospim", "P2_IO3"),
            quote!(crate::ospi::D3Src<{ crate::ospi::OCTOSPIM_P2_LOW }>),
        ),
        // when using IOH_PGROUP = IO7-4 (unswapped)
        (
            ("octospim", "P2_IO4"),
            quote!(crate::ospi::D4Src<{ crate::ospi::OCTOSPIM_P2_HIGH }>),
        ),
        (
            ("octospim", "P2_IO5"),
            quote!(crate::ospi::D5Src<{ crate::ospi::OCTOSPIM_P2_HIGH }>),
        ),
        (
            ("octospim", "P2_IO6"),
            quote!(crate::ospi::D6Src<{ crate::ospi::OCTOSPIM_P2_HIGH }>),
        ),
        (
            ("octospim", "P2_IO7"),
            quote!(crate::ospi::D7Src<{ crate::ospi::OCTOSPIM_P2_HIGH }>),
        ),
        // when using IOL_PGROUP = IO7-4 (swapped)
        (
            ("octospim", "P2_IO4"),
            quote!(crate::ospi::D0Src<{ crate::ospi::OCTOSPIM_P2_HIGH }>),
        ),
        (
            ("octospim", "P2_IO5"),
            quote!(crate::ospi::D1Src<{ crate::ospi::OCTOSPIM_P2_HIGH }>),
        ),
        (
            ("octospim", "P2_IO6"),
            quote!(crate::ospi::D2Src<{ crate::ospi::OCTOSPIM_P2_HIGH }>),
        ),
        (
            ("octospim", "P2_IO7"),
            quote!(crate::ospi::D3Src<{ crate::ospi::OCTOSPIM_P2_HIGH }>),
        ),
        // when using IOH_PGROUP = IO3-0 (swapped)
        (
            ("octospim", "P2_IO0"),
            quote!(crate::ospi::D4Src<{ crate::ospi::OCTOSPIM_P2_LOW }>),
        ),
        (
            ("octospim", "P2_IO1"),
            quote!(crate::ospi::D5Src<{ crate::ospi::OCTOSPIM_P2_LOW }>),
        ),
        (
            ("octospim", "P2_IO2"),
            quote!(crate::ospi::D6Src<{ crate::ospi::OCTOSPIM_P2_LOW }>),
        ),
        (
            ("octospim", "P2_IO3"),
            quote!(crate::ospi::D7Src<{ crate::ospi::OCTOSPIM_P2_LOW }>),
        ),
        (
            ("octospim", "P2_DQS"),
            quote!(crate::ospi::DQSSrc<{ crate::ospi::OCTOSPIM_P2_CTRL }>),
        ),
        (
            ("octospim", "P2_NCS"),
            quote!(crate::ospi::NSSSrc<{ crate::ospi::OCTOSPIM_P2_CTRL }>),
        ),
        (
            ("octospim", "P2_CLK"),
            quote!(crate::ospi::SckSrc<{ crate::ospi::OCTOSPIM_P2_CTRL }>),
        ),
        (
            ("octospim", "P2_NCLK"),
            quote!(crate::ospi::NckSrc<{ crate::ospi::OCTOSPIM_P2_CTRL }>),
        ),
        (("xspi", "IO0"), quote!(crate::xspi::D0Pin)),
        (("xspi", "IO1"), quote!(crate::xspi::D1Pin)),
        (("xspi", "IO2"), quote!(crate::xspi::D2Pin)),
        (("xspi", "IO3"), quote!(crate::xspi::D3Pin)),
        (("xspi", "IO4"), quote!(crate::xspi::D4Pin)),
        (("xspi", "IO5"), quote!(crate::xspi::D5Pin)),
        (("xspi", "IO6"), quote!(crate::xspi::D6Pin)),
        (("xspi", "IO7"), quote!(crate::xspi::D7Pin)),
        (("xspi", "IO8"), quote!(crate::xspi::D8Pin)),
        (("xspi", "IO9"), quote!(crate::xspi::D9Pin)),
        (("xspi", "IO10"), quote!(crate::xspi::D10Pin)),
        (("xspi", "IO11"), quote!(crate::xspi::D11Pin)),
        (("xspi", "IO12"), quote!(crate::xspi::D12Pin)),
        (("xspi", "IO13"), quote!(crate::xspi::D13Pin)),
        (("xspi", "IO14"), quote!(crate::xspi::D14Pin)),
        (("xspi", "IO15"), quote!(crate::xspi::D15Pin)),
        (("xspi", "DQS0"), quote!(crate::xspi::DQS0Pin)),
        (("xspi", "DQS1"), quote!(crate::xspi::DQS1Pin)),
        (("xspi", "NCS1"), quote!(crate::xspi::NCSPin)),
        (("xspi", "NCS2"), quote!(crate::xspi::NCSPin)),
        (("xspi", "CLK"), quote!(crate::xspi::CLKPin)),
        (("xspi", "NCLK"), quote!(crate::xspi::NCLKPin)),
        (("xspim", "P1_IO0"), quote!(crate::xspi::D0Pin)),
        (("xspim", "P1_IO1"), quote!(crate::xspi::D1Pin)),
        (("xspim", "P1_IO2"), quote!(crate::xspi::D2Pin)),
        (("xspim", "P1_IO3"), quote!(crate::xspi::D3Pin)),
        (("xspim", "P1_IO4"), quote!(crate::xspi::D4Pin)),
        (("xspim", "P1_IO5"), quote!(crate::xspi::D5Pin)),
        (("xspim", "P1_IO6"), quote!(crate::xspi::D6Pin)),
        (("xspim", "P1_IO7"), quote!(crate::xspi::D7Pin)),
        (("xspim", "P1_IO8"), quote!(crate::xspi::D8Pin)),
        (("xspim", "P1_IO9"), quote!(crate::xspi::D9Pin)),
        (("xspim", "P1_IO10"), quote!(crate::xspi::D10Pin)),
        (("xspim", "P1_IO11"), quote!(crate::xspi::D11Pin)),
        (("xspim", "P1_IO12"), quote!(crate::xspi::D12Pin)),
        (("xspim", "P1_IO13"), quote!(crate::xspi::D13Pin)),
        (("xspim", "P1_IO14"), quote!(crate::xspi::D14Pin)),
        (("xspim", "P1_IO15"), quote!(crate::xspi::D15Pin)),
        (("xspim", "P1_DQS0"), quote!(crate::xspi::DQS0Pin)),
        (("xspim", "P1_DQS1"), quote!(crate::xspi::DQS1Pin)),
        (("xspim", "P1_NCS1"), quote!(crate::xspi::NCSPin)),
        (("xspim", "P1_NCS2"), quote!(crate::xspi::NCSPin)),
        (("xspim", "P1_CLK"), quote!(crate::xspi::CLKPin)),
        (("xspim", "P1_NCLK"), quote!(crate::xspi::NCLKPin)),
        (("xspim", "P2_IO0"), quote!(crate::xspi::D0Pin)),
        (("xspim", "P2_IO1"), quote!(crate::xspi::D1Pin)),
        (("xspim", "P2_IO2"), quote!(crate::xspi::D2Pin)),
        (("xspim", "P2_IO3"), quote!(crate::xspi::D3Pin)),
        (("xspim", "P2_IO4"), quote!(crate::xspi::D4Pin)),
        (("xspim", "P2_IO5"), quote!(crate::xspi::D5Pin)),
        (("xspim", "P2_IO6"), quote!(crate::xspi::D6Pin)),
        (("xspim", "P2_IO7"), quote!(crate::xspi::D7Pin)),
        (("xspim", "P2_IO8"), quote!(crate::xspi::D8Pin)),
        (("xspim", "P2_IO9"), quote!(crate::xspi::D9Pin)),
        (("xspim", "P2_IO10"), quote!(crate::xspi::D10Pin)),
        (("xspim", "P2_IO11"), quote!(crate::xspi::D11Pin)),
        (("xspim", "P2_IO12"), quote!(crate::xspi::D12Pin)),
        (("xspim", "P2_IO13"), quote!(crate::xspi::D13Pin)),
        (("xspim", "P2_IO14"), quote!(crate::xspi::D14Pin)),
        (("xspim", "P2_IO15"), quote!(crate::xspi::D15Pin)),
        (("xspim", "P2_DQS0"), quote!(crate::xspi::DQS0Pin)),
        (("xspim", "P2_DQS1"), quote!(crate::xspi::DQS1Pin)),
        (("xspim", "P2_NCS1"), quote!(crate::xspi::NCSPin)),
        (("xspim", "P2_NCS2"), quote!(crate::xspi::NCSPin)),
        (("xspim", "P2_CLK"), quote!(crate::xspi::CLKPin)),
        (("xspim", "P2_NCLK"), quote!(crate::xspi::NCLKPin)),
        (("hspi", "IO0"), quote!(crate::hspi::D0Pin)),
        (("hspi", "IO1"), quote!(crate::hspi::D1Pin)),
        (("hspi", "IO2"), quote!(crate::hspi::D2Pin)),
        (("hspi", "IO3"), quote!(crate::hspi::D3Pin)),
        (("hspi", "IO4"), quote!(crate::hspi::D4Pin)),
        (("hspi", "IO5"), quote!(crate::hspi::D5Pin)),
        (("hspi", "IO6"), quote!(crate::hspi::D6Pin)),
        (("hspi", "IO7"), quote!(crate::hspi::D7Pin)),
        (("hspi", "IO8"), quote!(crate::hspi::D8Pin)),
        (("hspi", "IO9"), quote!(crate::hspi::D9Pin)),
        (("hspi", "IO10"), quote!(crate::hspi::D10Pin)),
        (("hspi", "IO11"), quote!(crate::hspi::D11Pin)),
        (("hspi", "IO12"), quote!(crate::hspi::D12Pin)),
        (("hspi", "IO13"), quote!(crate::hspi::D13Pin)),
        (("hspi", "IO14"), quote!(crate::hspi::D14Pin)),
        (("hspi", "IO15"), quote!(crate::hspi::D15Pin)),
        (("hspi", "DQS0"), quote!(crate::hspi::DQS0Pin)),
        (("hspi", "DQS1"), quote!(crate::hspi::DQS1Pin)),
        (("hspi", "NCS"), quote!(crate::hspi::NSSPin)),
        (("hspi", "CLK"), quote!(crate::hspi::SckPin)),
        (("hspi", "NCLK"), quote!(crate::hspi::NckPin)),
        (("tsc", "G1_IO1"), quote!(crate::tsc::G1IO1Pin)),
        (("tsc", "G1_IO2"), quote!(crate::tsc::G1IO2Pin)),
        (("tsc", "G1_IO3"), quote!(crate::tsc::G1IO3Pin)),
        (("tsc", "G1_IO4"), quote!(crate::tsc::G1IO4Pin)),
        (("tsc", "G2_IO1"), quote!(crate::tsc::G2IO1Pin)),
        (("tsc", "G2_IO2"), quote!(crate::tsc::G2IO2Pin)),
        (("tsc", "G2_IO3"), quote!(crate::tsc::G2IO3Pin)),
        (("tsc", "G2_IO4"), quote!(crate::tsc::G2IO4Pin)),
        (("tsc", "G3_IO1"), quote!(crate::tsc::G3IO1Pin)),
        (("tsc", "G3_IO2"), quote!(crate::tsc::G3IO2Pin)),
        (("tsc", "G3_IO3"), quote!(crate::tsc::G3IO3Pin)),
        (("tsc", "G3_IO4"), quote!(crate::tsc::G3IO4Pin)),
        (("tsc", "G4_IO1"), quote!(crate::tsc::G4IO1Pin)),
        (("tsc", "G4_IO2"), quote!(crate::tsc::G4IO2Pin)),
        (("tsc", "G4_IO3"), quote!(crate::tsc::G4IO3Pin)),
        (("tsc", "G4_IO4"), quote!(crate::tsc::G4IO4Pin)),
        (("tsc", "G5_IO1"), quote!(crate::tsc::G5IO1Pin)),
        (("tsc", "G5_IO2"), quote!(crate::tsc::G5IO2Pin)),
        (("tsc", "G5_IO3"), quote!(crate::tsc::G5IO3Pin)),
        (("tsc", "G5_IO4"), quote!(crate::tsc::G5IO4Pin)),
        (("tsc", "G6_IO1"), quote!(crate::tsc::G6IO1Pin)),
        (("tsc", "G6_IO2"), quote!(crate::tsc::G6IO2Pin)),
        (("tsc", "G6_IO3"), quote!(crate::tsc::G6IO3Pin)),
        (("tsc", "G6_IO4"), quote!(crate::tsc::G6IO4Pin)),
        (("tsc", "G7_IO1"), quote!(crate::tsc::G7IO1Pin)),
        (("tsc", "G7_IO2"), quote!(crate::tsc::G7IO2Pin)),
        (("tsc", "G7_IO3"), quote!(crate::tsc::G7IO3Pin)),
        (("tsc", "G7_IO4"), quote!(crate::tsc::G7IO4Pin)),
        (("tsc", "G8_IO1"), quote!(crate::tsc::G8IO1Pin)),
        (("tsc", "G8_IO2"), quote!(crate::tsc::G8IO2Pin)),
        (("tsc", "G8_IO3"), quote!(crate::tsc::G8IO3Pin)),
        (("tsc", "G8_IO4"), quote!(crate::tsc::G8IO4Pin)),
        (("lcd", "SEG"), quote!(crate::lcd::SegPin)),
        (("lcd", "COM"), quote!(crate::lcd::ComPin)),
        (("lcd", "VLCD"), quote!(crate::lcd::VlcdPin)),
        (("dac", "OUT1"), quote!(crate::dac::DacPin<Ch1>)),
        (("dac", "OUT2"), quote!(crate::dac::DacPin<Ch2>)),
        (("adf", "CCK0"), quote!(crate::adf::CckPin)),
        (("adf", "CCK1"), quote!(crate::adf::CckPin)),
        (("adf", "SDI0"), quote!(crate::adf::SdiPin)),
        (("mdf", "CCK0"), quote!(crate::mdf::CckPin)),
        (("mdf", "CCK1"), quote!(crate::mdf::CckPin)),
        (("mdf", "CKI0"), quote!(crate::mdf::CkiPin)),
        (("mdf", "CKI1"), quote!(crate::mdf::CkiPin)),
        (("mdf", "CKI2"), quote!(crate::mdf::CkiPin)),
        (("mdf", "CKI3"), quote!(crate::mdf::CkiPin)),
        (("mdf", "CKI4"), quote!(crate::mdf::CkiPin)),
        (("mdf", "CKI5"), quote!(crate::mdf::CkiPin)),
        (("mdf", "SDI0"), quote!(crate::mdf::SdiPin)),
        (("mdf", "SDI1"), quote!(crate::mdf::SdiPin)),
        (("mdf", "SDI2"), quote!(crate::mdf::SdiPin)),
        (("mdf", "SDI3"), quote!(crate::mdf::SdiPin)),
        (("mdf", "SDI4"), quote!(crate::mdf::SdiPin)),
        (("mdf", "SDI5"), quote!(crate::mdf::SdiPin)),
        (("dfsdm", "CKOUT"), quote!(crate::dfsdm::CkoutPin)),
        (("dfsdm", "DATIN0"), quote!(crate::dfsdm::Datin0Pin)),
        (("dfsdm", "CKIN0"), quote!(crate::dfsdm::Ckin0Pin)),
        (("dfsdm", "DATIN1"), quote!(crate::dfsdm::Datin1Pin)),
        (("dfsdm", "CKIN1"), quote!(crate::dfsdm::Ckin1Pin)),
        (("dfsdm", "DATIN2"), quote!(crate::dfsdm::Datin2Pin)),
        (("dfsdm", "CKIN2"), quote!(crate::dfsdm::Ckin2Pin)),
        (("dfsdm", "DATIN3"), quote!(crate::dfsdm::Datin3Pin)),
        (("dfsdm", "CKIN3"), quote!(crate::dfsdm::Ckin3Pin)),
        (("dfsdm", "DATIN4"), quote!(crate::dfsdm::Datin4Pin)),
        (("dfsdm", "CKIN4"), quote!(crate::dfsdm::Ckin4Pin)),
        (("dfsdm", "DATIN5"), quote!(crate::dfsdm::Datin5Pin)),
        (("dfsdm", "CKIN5"), quote!(crate::dfsdm::Ckin5Pin)),
        (("dfsdm", "DATIN6"), quote!(crate::dfsdm::Datin6Pin)),
        (("dfsdm", "CKIN6"), quote!(crate::dfsdm::Ckin6Pin)),
        (("dfsdm", "DATIN7"), quote!(crate::dfsdm::Datin7Pin)),
        (("dfsdm", "CKIN7"), quote!(crate::dfsdm::Ckin7Pin)),
    ] {
        signals.entry(key).or_default().push(value);
    }

    // The `i3c` module is only compiled in for STM32N6, STM32H5, STM32U3,
    // STM32C5, and STM32H7R/H7S today; on other families that also expose an
    // "i3c" peripheral kind, `crate::i3c` doesn't exist, so drop these
    // signals there to avoid generating unresolvable pin_trait_impl!s.
    if !(chip_name.starts_with("stm32n6")
        || chip_name.starts_with("stm32h5")
        || chip_name.starts_with("stm32u3")
        || chip_name.starts_with("stm32c5")
        || chip_name.starts_with("stm32h7r")
        || chip_name.starts_with("stm32h7s"))
    {
        signals.remove(&("i3c", "SDA"));
        signals.remove(&("i3c", "SCL"));
    }

    // STM32U5 maps the external memory controller as kind "fsmc" (v5x1) but uses
    // the same pin signals as FMC on other families.
    for ((_, signal), traits) in signals.clone().into_iter().filter(|((kind, _), _)| *kind == "fmc") {
        signals.entry(("fsmc", signal)).or_default().extend(traits);
    }

    // On some families the USB DM/DP signals are present as alternate functions,
    // on other as additional functions where GPIO should be left in Analog mode.
    cfgs.declare("usb_alternate_function");

    for (p, regs) in &peripheral_list {
        let mut adc_pairs: BTreeMap<u8, (Option<Ident>, Option<Ident>)> = BTreeMap::new();
        let mut seen_lcd_seg_pins = HashSet::new();

        let stm32h5ef = chip_name.starts_with("stm32h5e") || chip_name.starts_with("stm32h5ef");
        if stm32h5ef && (regs.kind == "adf" || regs.kind == "eth" || regs.kind == "usb" || regs.kind == "otg") {
            continue;
        }

        if let Some(peri) = p.name.strip_prefix("SPI")
            && peripheral_map.contains_key(format!("I2S{}", peri).as_str())
        {
            let spi_peri = format_ident!("SPI{}", peri);
            let i2s_peri = format_ident!("I2S{}", peri);

            g.extend(quote! {
                impl_i2_ext_instance!(#spi_peri, #i2s_peri);
            });
        }

        if regs.kind == "dlybsd"
            && let Some(peri) = p.name.strip_prefix("DLYB_")
            && peripheral_map.contains_key(peri)
        {
            let peri = format_ident!("{}", peri);
            let dlyb = format_ident!("{}", p.name);

            g.extend(quote! {
                impl_dlyb_instance!(#peri, #dlyb);
            });
        }

        for pin in p.pins {
            let mut key = (regs.kind, pin.signal);

            // LCD is special. There are so many pins!
            if regs.kind == "lcd" {
                key.1 = pin.signal.trim_end_matches(char::is_numeric);

                if key.1 == "SEG" && !seen_lcd_seg_pins.insert(pin.pin) {
                    // LCD has SEG pins multiplexed in the peripheral
                    // This means we can see them twice. We need to skip those so we're not impl'ing the trait twice
                    continue;
                }
            }

            for tr in signals.get(&key).unwrap_or(&Vec::new()) {
                let mut peri = format_ident!("{}", p.name);

                let pin_name = {
                    // If we encounter a _C pin but the split_feature for this pin is not enabled, skip it
                    if pin.pin.ends_with("_C") && !split_features.iter().any(|x| x.pin_name_with_c == pin.pin) {
                        continue;
                    }

                    format_ident!("{}", pin.pin)
                };

                let af = pin.af.unwrap_or(0);

                // MCO is special
                if pin.signal.starts_with("MCO") {
                    peri = format_ident!("{}", pin.signal.replace('_', ""));
                }

                // OCTOSPIM is special
                if p.name == "OCTOSPIM" && !(chip_name.starts_with("stm32h5e") || chip_name.starts_with("stm32h5f")) {
                    // Some chips have OCTOSPIM but not OCTOSPI2.
                    if METADATA.peripherals.iter().any(|p| p.name == "OCTOSPI2") {
                        peri = format_ident!("{}", "OCTOSPI2");
                        if pin.signal.starts_with("P1_") || pin.signal.starts_with("P2_") {
                            g.extend(quote! {
                                ospi_signal_src_trait_impl!(#tr, #peri, #pin_name, #af);
                            });
                        }
                    }
                    peri = format_ident!("{}", "OCTOSPI1");
                    if pin.signal.starts_with("P1_") || pin.signal.starts_with("P2_") {
                        g.extend(quote! {
                            ospi_signal_src_trait_impl!(#tr, #peri, #pin_name, #af);
                        });
                    }
                }

                // XSPIM  is special
                let xspi_controllers = METADATA
                    .peripherals
                    .iter()
                    .filter(|p| p.name.starts_with("XSPI") && p.name != "XSPIM")
                    .count();
                if p.name == "XSPIM" {
                    // XSPI Controllers can be mapped to any port via the manager
                    for controller in 1..=xspi_controllers {
                        peri = format_ident!("XSPI{}", controller.to_string());
                        g.extend(quote! {
                            pin_trait_impl!(#tr, #peri, #pin_name, #af);
                        });
                        // XSPI NCS pin to CSSEL mapping
                        if pin.signal.contains("NCS") {
                            let slot: u8 = if pin.signal.ends_with("NCS1") { 0 } else { 1 };
                            g.extend(quote! {
                                sel_trait_impl!(crate::xspi::NCSEither, #peri, #pin_name, #slot);
                            });
                        }
                    }
                }

                // MDIO and MDC are special for ETH
                if (pin.signal == "MDIO" || pin.signal == "MDC") && p.name.starts_with("ETH") {
                    peri = format_ident!("{}", "ETH_SMA");
                }

                // Many families have USB as an additional function, not an
                // alternate function, where the pin must be left in analog
                // mode and enabling AF will break USB.
                if p.name.starts_with("USB") && (pin.signal == "DM" || pin.signal == "DP") && pin.af.is_some() {
                    cfgs.enable("usb_alternate_function");
                }

                let pin_trait_impl = if let Some(afio) = &p.afio {
                    let values = afio
                        .values
                        .iter()
                        .filter(|v| v.pins.contains(&pin.pin))
                        .map(|v| v.value)
                        .collect::<Vec<_>>();

                    if values.is_empty() {
                        None
                    } else {
                        let reg = format_ident!("{}", afio.register.to_lowercase());
                        let setter = format_ident!("set_{}", afio.field.to_lowercase());
                        let type_and_values = if is_bool_field("AFIO", afio.register, afio.field) {
                            let values = values.iter().map(|&v| v > 0);
                            quote!(AfioRemapBool, [#(#values),*])
                        } else {
                            quote!(AfioRemap, [#(#values),*])
                        };

                        Some(quote! {
                            pin_trait_afio_impl!(#tr, #peri, #pin_name, {#reg, #setter, #type_and_values});
                        })
                    }
                } else {
                    let peripherals_with_afio = [
                        "CAN",
                        "CEC",
                        "ETH",
                        "I2C",
                        "SPI",
                        "SUBGHZSPI",
                        "USART",
                        "UART",
                        "LPUART",
                        "TIM",
                    ];
                    let not_applicable = if peripherals_with_afio.iter().any(|&x| p.name.starts_with(x)) {
                        quote!(, crate::gpio::AfioRemapNotApplicable)
                    } else {
                        quote!()
                    };

                    if (p.name == "OCTOSPIM" && (pin.signal.starts_with("P1_") || pin.signal.starts_with("P2_")))
                        || p.name == "XSPIM"
                    {
                        // already handled above
                        None
                    } else {
                        Some(quote! {
                            pin_trait_impl!(#tr, #peri, #pin_name, #af #not_applicable);
                        })
                    }
                };

                g.extend(pin_trait_impl);
            }

            // ADC is special
            if regs.kind == "adc" {
                if p.rcc.is_none() {
                    continue;
                }

                let peri = format_ident!("{}", p.name);
                let pin_name = {
                    // If we encounter a _C pin but the split_feature for this pin is not enabled, skip it
                    if pin.pin.ends_with("_C") && !split_features.iter().any(|x| x.pin_name_with_c == pin.pin) {
                        continue;
                    }
                    format_ident!("{}", pin.pin)
                };

                // H7 has differential voltage measurements.
                let ch = parse_adc_pin_signal(pin.signal);
                if let Some((ch, false)) = ch {
                    adc_pairs.entry(ch).or_insert((None, None)).0.replace(pin_name.clone());

                    g.extend(quote! {
                        impl_adc_pin!( #peri, #pin_name, #ch);
                    })
                }
                if let Some((ch, true)) = ch {
                    adc_pairs.entry(ch).or_insert((None, None)).1.replace(pin_name.clone());
                }
            }

            if regs.kind == "opamp" {
                let peri = format_ident!("{}", p.name);
                let pin_name = format_ident!("{}", pin.pin);
                if let Some(ch_str) = pin.signal.strip_prefix("VINP") {
                    // Impl NonInvertingPin for VINP0, VINP1 etc.
                    if let Ok(ch) = ch_str.parse::<u8>() {
                        g.extend(quote! {
                            analog_pin_trait_impl!(crate::opamp::NonInvertingPin, #peri, #pin_name, #ch);
                        });
                    }
                } else if let Some(ch_str) = pin.signal.strip_prefix("VINM") {
                    if let Ok(ch) = ch_str.parse::<u8>() {
                        // Impl BiasPin for VINM0
                        if ch == 0 {
                            g.extend(quote! {
                                analog_pin_trait_impl!(crate::opamp::BiasPin, #peri, #pin_name, 0);
                            });
                        }

                        // Impl InvertingPin for VINM0, VINM1 etc.
                        g.extend(quote! {
                            analog_pin_trait_impl!(crate::opamp::InvertingPin, #peri, #pin_name, #ch);
                        });
                    }
                } else if pin.signal == "VOUT" {
                    // Impl OutputPin for the VOUT pin
                    g.extend(quote! {
                        analog_pin_trait_impl!(crate::opamp::OutputPin, #peri, #pin_name, 0);
                    });

                    for adc in METADATA.peripherals {
                        let Some(adc_regs) = &adc.registers else {
                            continue;
                        };
                        if adc_regs.kind != "adc" || adc.rcc.is_none() {
                            continue;
                        }

                        let adc_peri = format_ident!("{}", adc.name);
                        for adc_pin in adc.pins {
                            if adc_pin.pin != pin.pin {
                                continue;
                            }

                            if let Some((ch, false)) = parse_adc_pin_signal(adc_pin.signal) {
                                g.extend(quote! {
                                    impl_opamp_external_output!( #peri, #adc_peri, #ch );
                                });
                            }
                        }
                    }
                }
            }

            // Keep this version list in sync with the `comp` module gate in `lib.rs`.
            if regs.kind == "comp" && matches!(regs.version, "u5" | "v1" | "v2" | "u0") {
                let peri = format_ident!("{}", p.name);
                let pin_name = format_ident!("{}", pin.pin);
                // Check if this peripheral has numbered signals (e.g. INP0/INP1 from extra YAML).
                // If so, skip bare INP/INM to avoid duplicate trait impls.
                let has_numbered = p.pins.iter().any(|s| s.signal.starts_with("INP") && s.signal.len() > 3);
                if let Some(ch_str) = pin.signal.strip_prefix("INP") {
                    let ch: u8 = match ch_str.parse() {
                        Ok(ch) => ch,
                        Err(_) if !has_numbered => 0, // bare "INP" on chips without numbered signals
                        Err(_) => continue,           // skip bare "INP" when numbered signals exist
                    };
                    g.extend(quote! {
                        analog_pin_trait_impl!(crate::comp::NonInvertingPin, #peri, #pin_name, #ch);
                    });
                } else if let Some(ch_str) = pin.signal.strip_prefix("INM") {
                    let ch: u8 = match ch_str.parse() {
                        Ok(ch) => ch,
                        Err(_) if !has_numbered => 0,
                        Err(_) => continue,
                    };
                    g.extend(quote! {
                        analog_pin_trait_impl!(crate::comp::InvertingPin, #peri, #pin_name, #ch);
                    });
                }
            }

            if regs.kind == "spdifrx" {
                let peri = format_ident!("{}", p.name);
                let pin_name = format_ident!("{}", pin.pin);
                let af = pin.af.unwrap_or(0);
                let sel: u8 = pin.signal.strip_prefix("IN").unwrap().parse().unwrap();

                g.extend(quote! {
                    impl_spdifrx_pin!( #peri, #pin_name, #af, #sel);
                })
            }
        }

        {
            let peri = format_ident!("{}", p.name);

            for (ch, (pin, npin)) in adc_pairs {
                let (pin_name, npin_name) = match (pin, npin) {
                    (Some(pin), Some(npin)) => (pin, npin),
                    _ => {
                        continue;
                    }
                };

                g.extend(quote! {
                    impl_adc_pair!( #peri, #pin_name, #npin_name, #ch);
                })
            }
        }
    }

    // ========
    // Generate dma_trait_impl!

    let mut signals: HashMap<_, _> = [
        // (kind, signal) => trait
        (("adc", "ADC"), quote!(crate::adc::RxDma)),
        (("adc", "ADC1"), quote!(crate::adc::RxDma)),
        (("adc", "ADC2"), quote!(crate::adc::RxDma)),
        (("adc", "ADC3"), quote!(crate::adc::RxDma)),
        (("adc", "ADC4"), quote!(crate::adc::RxDma)),
        (("ucpd", "RX"), quote!(crate::ucpd::RxDma)),
        (("ucpd", "TX"), quote!(crate::ucpd::TxDma)),
        (("usart", "RX"), quote!(crate::usart::RxDma)),
        (("usart", "TX"), quote!(crate::usart::TxDma)),
        (("lpuart", "RX"), quote!(crate::usart::RxDma)),
        (("lpuart", "TX"), quote!(crate::usart::TxDma)),
        (("sai", "A"), quote!(crate::sai::Dma<A>)),
        (("sai", "B"), quote!(crate::sai::Dma<B>)),
        (("spi", "RX"), quote!(crate::spi::RxDma)),
        (("spi", "TX"), quote!(crate::spi::TxDma)),
        (("spi", "EXT"), quote!(crate::spi::RxDmaExt)),
        (("spdifrx", "RX"), quote!(crate::spdifrx::Dma)),
        (("i2c", "RX"), quote!(crate::i2c::RxDma)),
        (("i2c", "TX"), quote!(crate::i2c::TxDma)),
        (("dcmi", "DCMI"), quote!(crate::dcmi::FrameDma)),
        (("dcmi", "PSSI"), quote!(crate::dcmi::FrameDma)),
        (("pssi", "PSSI"), quote!(crate::pssi::Dma)),
        // SDMMCv1 uses the same channel for both directions, so just implement for RX
        (("sdmmc", "RX"), quote!(crate::sdmmc::SdmmcDma)),
        (("quadspi", "QUADSPI"), quote!(crate::qspi::QuadDma)),
        (("quadspi", "FIFO"), quote!(crate::qspi::QuadDma)),
        (("octospi", "OCTOSPI1"), quote!(crate::ospi::OctoDma)),
        (("octospi", "OCTOSPI2"), quote!(crate::ospi::OctoDma)),
        (("octospi", "FIFO"), quote!(crate::ospi::OctoDma)),
        (("hspi", "HSPI1"), quote!(crate::hspi::HspiDma)),
        (("dac", "CH1"), quote!(crate::dac::Dma<Ch1>)),
        (("dac", "CH2"), quote!(crate::dac::Dma<Ch2>)),
        (("timer", "UP"), quote!(crate::timer::UpDma)),
        (("hash", "IN"), quote!(crate::hash::Dma)),
        (("cryp", "IN"), quote!(crate::cryp::DmaIn)),
        (("cryp", "OUT"), quote!(crate::cryp::DmaOut)),
        (("timer", "CH1"), quote!(crate::timer::Dma<Ch1>)),
        (("timer", "CH2"), quote!(crate::timer::Dma<Ch2>)),
        (("timer", "CH3"), quote!(crate::timer::Dma<Ch3>)),
        (("timer", "CH4"), quote!(crate::timer::Dma<Ch4>)),
        (("cordic", "WRITE"), quote!(crate::cordic::WriteDma)),
        (("cordic", "READ"), quote!(crate::cordic::ReadDma)),
        (("adf", "FLT0"), quote!(crate::adf::RxDma<Flt0>)),
        (("mdf", "FLT0"), quote!(crate::mdf::RxDma<Flt0>)),
        (("mdf", "FLT1"), quote!(crate::mdf::RxDma<Flt1>)),
        (("mdf", "FLT2"), quote!(crate::mdf::RxDma<Flt2>)),
        (("mdf", "FLT3"), quote!(crate::mdf::RxDma<Flt3>)),
        (("mdf", "FLT4"), quote!(crate::mdf::RxDma<Flt4>)),
        (("mdf", "FLT5"), quote!(crate::mdf::RxDma<Flt5>)),
        (("xspi", "RX"), quote!(crate::xspi::XDma)),
        (("xspi", "RX"), quote!(crate::xspi::XDma)),
        (("xspi", "XSPI1"), quote!(crate::xspi::XDma)),
        (("xspi", "XSPI2"), quote!(crate::xspi::XDma)),
        (("xspi", "XSPI3"), quote!(crate::xspi::XDma)),
        (("dfsdm", "FLT0"), quote!(crate::dfsdm::Dma<Flt0>)),
        (("dfsdm", "FLT1"), quote!(crate::dfsdm::Dma<Flt1>)),
        (("dfsdm", "FLT2"), quote!(crate::dfsdm::Dma<Flt2>)),
        (("dfsdm", "FLT3"), quote!(crate::dfsdm::Dma<Flt3>)),
        (("dfsdm", "FLT4"), quote!(crate::dfsdm::Dma<Flt4>)),
        (("dfsdm", "FLT5"), quote!(crate::dfsdm::Dma<Flt5>)),
        (("dfsdm", "FLT6"), quote!(crate::dfsdm::Dma<Flt6>)),
        (("dfsdm", "FLT7"), quote!(crate::dfsdm::Dma<Flt7>)),
    ]
    .into();

    // ========
    // Generate trigger_trait_impl!

    let triggers: HashMap<_, _> = [
        // (kind, signal) => trait
        (("dac", "DAC_CHX_TRG"), quote!(crate::dac::ChannelTrigger)),
        (("dac", "DAC_INC_CHX_TRG"), quote!(crate::dac::ChannelIncTrigger)),
        (("adc", "ADC_EXT_TRG"), quote!(crate::adc::RegularTrigger)),
        (("adc", "ADC_JEXT_TRG"), quote!(crate::adc::InjectedTrigger)),
        (("timer", "TIMX_TI1_IN"), quote!(crate::timer::TimerInputTrigger<Ch1>)),
        (("timer", "TIMX_TI2_IN"), quote!(crate::timer::TimerInputTrigger<Ch2>)),
        (("timer", "TIMX_TI3_IN"), quote!(crate::timer::TimerInputTrigger<Ch3>)),
        (("timer", "TIMX_TI4_IN"), quote!(crate::timer::TimerInputTrigger<Ch4>)),
        (("gpdma", "GPDMA_TRG"), quote!(crate::dma::Trigger)),
        (("lpdma", "LPDMA_TRG"), quote!(crate::dma::Trigger)),
    ]
    .into();

    let mut trigger_list: BTreeSet<&str> = BTreeSet::new();

    // JPEG HAL: emit dma_trait impls on chips that use RX/TX DMA signal names.
    // ST naming: jpeg_rx_dma = mem→peri (input), jpeg_tx_dma = peri→mem (output).
    if chip_name.starts_with("stm32n6") || chip_name.starts_with("stm32u5f9") || chip_name.starts_with("stm32u5g9") {
        signals.insert(("jpeg", "RX"), quote!(crate::jpeg::DmaIn));
        signals.insert(("jpeg", "TX"), quote!(crate::jpeg::DmaOut));
    }

    if chip_name.starts_with("stm32g4") {
        let line_number = chip_name.chars().nth(8).unwrap();
        if line_number == '3' || line_number == '4' {
            signals.insert(("adc", "ADC5"), quote!(crate::adc::RxDma));
        }
    }

    let mut has_dfsdm_adc = false;
    for (p, regs) in &peripheral_list {
        let stm32h5ef = chip_name.starts_with("stm32h5e") || chip_name.starts_with("stm32h5ef");
        if stm32h5ef && regs.kind == "adf" {
            continue;
        }

        if regs.kind == "dfsdm" {
            g.extend(dfsdm_codegen::gen_instance(p.name, regs.block));
            if dfsdm_codegen::parse(regs.block).map_or(false, |s| s.adc) {
                has_dfsdm_adc = true;
            }
        }

        for trigger in p.triggers {
            let (signal, idx) = split_trailing_number(trigger.signal)
                .unwrap_or_else(|| panic!("trigger signal without index: {}", trigger.signal));
            let idx: u8 = idx.try_into().unwrap();

            trigger_list.insert(trigger.source);

            let source = format_ident!("{}", trigger.source);
            let idx_q = quote!(#idx);

            if regs.kind == "dfsdm" {
                g.extend(dfsdm_codegen::gen_trigger_source(p.name, regs.block, &source, idx));
                continue;
            }

            if let Some(tr) = triggers.get(&(regs.kind, signal)) {
                let peri = format_ident!("{}", p.name);

                g.extend(quote! {
                    trigger_trait_impl!(#tr, #peri, #source, #idx_q);
                });
            }
        }

        let mut dupe = HashSet::new();
        let mut dma_channels = vec![p.dma_channels.iter()];

        if let Some(peri) = p.name.strip_prefix("SPI")
            && let Some((i2s_peri, _)) = peripheral_map.get(format!("I2S{}", peri).as_str())
        {
            dma_channels.push(i2s_peri.dma_channels.iter());
        }

        for ch in dma_channels.iter_mut().flatten() {
            if let Some(tr) = signals.get(&(regs.kind, ch.signal)) {
                let peri = format_ident!("{}", p.name);

                let channels = if let Some(channel) = &ch.channel {
                    // Chip with DMA/BDMA, without DMAMUX
                    vec![*channel]
                } else if let Some(dmamux) = &ch.dmamux {
                    // Chip with DMAMUX
                    METADATA
                        .dma_channels
                        .iter()
                        .filter(|ch| ch.dmamux == Some(*dmamux))
                        .map(|ch| ch.name)
                        .collect()
                } else if let Some(dma) = &ch.dma {
                    // Chip with GPDMA
                    METADATA
                        .dma_channels
                        .iter()
                        .filter(|ch| ch.dma == *dma)
                        .map(|ch| ch.name)
                        .collect()
                } else {
                    unreachable!();
                };

                for channel in channels {
                    // Some chips have multiple request numbers for the same (peri, signal, channel) combos.
                    // Ignore the dupes, picking the first one. Otherwise this causes conflicting trait impls
                    let key = (ch.signal, channel.to_string());
                    if !dupe.insert(key) {
                        continue;
                    }

                    let request = if let Some(request) = ch.request {
                        let request = request as u8;
                        quote!(#request)
                    } else if let Some(channel) = &ch.channel
                        && ch.dmamux.is_none()
                    {
                        // Peripheral is connected directly to a DMA/BDMA channel without going
                        // through a DMAMUX. In that case there is no separate "request number" —
                        // the request IS the fixed channel index (e.g. BDMA1/DFSDM1 on H7A3/H7B3/H7B0,
                        // see RM0455 §16.3.2). Verified only for that case; if other chip families
                        // hit this branch, confirm the same equivalence holds for them too.
                        let found_channel = METADATA
                            .dma_channels
                            .iter()
                            .find(|dma| dma.name == *channel)
                            .expect("DMA channel not found in metadata");
                        let request = found_channel.channel as u8;
                        quote!(#request)
                    } else {
                        quote!(())
                    };

                    let mut remap = quote!();
                    for remap_info in ch.remap {
                        let register = format_ident!("{}", remap_info.register.to_lowercase());
                        let setter = format_ident!("set_{}", remap_info.field.to_lowercase());

                        let value = if is_bool_field("SYSCFG", remap_info.register, remap_info.field) {
                            let bool_value = format_ident!("{}", remap_info.value > 0);
                            quote!(#bool_value)
                        } else {
                            let value = remap_info.value;
                            quote!(#value.into())
                        };

                        remap.extend(quote!(crate::pac::SYSCFG.#register().modify(|w| w.#setter(#value));));
                    }

                    let channel = format_ident!("{}", channel);
                    g.extend(quote! {
                        dma_trait_impl!(#tr, #peri, #channel, #request, {#remap});
                    });
                }
            }
        }
    }

    cfgs.set("dfsdm_adc", has_dfsdm_adc);

    // ========
    // Generate Triggers mod
    {
        let triggers_mod: TokenStream = trigger_list
            .iter()
            .map(|trigger| {
                let trigger = format_ident!("{}", trigger);

                quote! {
                    #[allow(non_camel_case_types)]
                    pub struct #trigger;
                }
            })
            .collect();

        g.extend(quote! {
            pub mod triggers {
                #triggers_mod
            }
        });
    }

    // ========
    // Generate Div/Mul impls for RCC and ADC prescalers/dividers/multipliers.
    for (kind, psc_enums) in ["rcc", "adc", "adccommon"].iter().filter_map(|kind| {
        peripheral_list
            .iter()
            .find(|(_, r)| r.kind == *kind)
            .map(|(_, r)| (*kind, r.ir.enums))
    }) {
        for e in psc_enums.iter() {
            fn is_adc_name(e: &str) -> bool {
                matches!(e, "Presc" | "Adcpre")
            }

            fn is_rcc_name(e: &str) -> bool {
                match e {
                    "Pllp" | "Pllq" | "Pllr" | "Plldivst" | "Pllm" | "Plln" | "Prediv1" | "Prediv2" | "Hpre5" => true,
                    "Timpre" | "Pllrclkpre" => false,
                    e if e.ends_with("pre") || e.ends_with("pres") || e.ends_with("div") || e.ends_with("mul") => true,
                    _ => false,
                }
            }

            fn parse_num(n: &str) -> Result<Frac, ()> {
                for prefix in ["Div", "Mul"] {
                    if let Some(n) = n.strip_prefix(prefix) {
                        let exponent = n.find('_').map(|e| n.len() - 1 - e).unwrap_or(0) as u32;
                        let mantissa = n.replace('_', "").parse().map_err(|_| ())?;
                        let f = Frac {
                            num: mantissa,
                            denom: 10u32.pow(exponent),
                        };
                        return Ok(f.simplify());
                    }
                }
                if n == "Disable" || n.contains("Disabled") {
                    return Ok(Frac { num: 1, denom: 0 });
                }
                Err(())
            }

            if (kind == "rcc" && is_rcc_name(e.name)) || ((kind == "adccommon" || kind == "adc") && is_adc_name(e.name))
            {
                let kind = format_ident!("{}", kind);
                let enum_name = format_ident!("{}", e.name);
                let mut nums = Vec::new();
                let mut denoms = Vec::new();
                for v in e.variants {
                    let Ok(val) = parse_num(v.name) else {
                        panic!("could not parse mul/div. enum={} variant={}", e.name, v.name)
                    };
                    let variant_name = format_ident!("{}", v.name);
                    let variant = quote!(crate::pac::#kind::vals::#enum_name::#variant_name);
                    let num = val.num;
                    let denom = val.denom;
                    nums.push(quote!(#variant => #num,));
                    denoms.push(quote!(#variant => #denom,));
                }

                g.extend(quote! {
                    impl crate::time::Prescaler for crate::pac::#kind::vals::#enum_name {
                        fn num(&self) -> u32 {
                            match *self {
                                #(#nums)*
                                #[allow(unreachable_patterns)]
                                _ => unreachable!(),
                            }
                        }

                        fn denom(&self) -> u32 {
                            match *self {
                                #(#denoms)*
                                #[allow(unreachable_patterns)]
                                _ => unreachable!(),
                            }
                        }
                    }
                });
            }
        }
    }

    // ========
    // Write peripheral_interrupts module.
    let mut mt = TokenStream::new();
    for p in METADATA.peripherals {
        let mut pt = TokenStream::new();

        let mut exti2_tsc_injected = false;
        if let Some(ref irq) = exti2_tsc_shared_int_present
            && p.name == "EXTI"
        {
            exti2_tsc_injected = true;
            let iname = format_ident!("{}", irq.name);
            let sname = format_ident!("{}", "EXTI2");
            pt.extend(quote!(pub type #sname = crate::interrupt::typelevel::#iname;));
        }
        for irq in p.interrupts {
            if exti2_tsc_injected && irq.signal == "EXTI2" {
                continue;
            }
            let iname = format_ident!("{}", irq.interrupt);
            let sname = format_ident!("{}", irq.signal);
            pt.extend(quote!(pub type #sname = crate::interrupt::typelevel::#iname;));
        }
        if let Some(regs) = &p.registers
            && regs.kind == "spdifrx"
            && p.interrupts.is_empty()
        {
            let iname = format_ident!("{}", p.name);
            pt.extend(quote!(pub type GLOBAL = crate::interrupt::typelevel::#iname;));
        }

        let pname = format_ident!("{}", p.name);
        mt.extend(quote!(pub mod #pname { #pt }));
    }
    g.extend(quote!(#[allow(non_camel_case_types)] pub mod peripheral_interrupts { #mt }));

    // ========
    // Write foreach_foo! macrotables

    let mut flash_regions_table: Vec<Vec<String>> = Vec::new();
    let mut interrupts_table: Vec<Vec<String>> = Vec::new();
    let mut peripherals_table: Vec<Vec<String>> = Vec::new();
    let mut pins_table: Vec<Vec<String>> = Vec::new();
    let mut adc_table: Vec<Vec<String>> = Vec::new();

    for m in memory
        .iter()
        .filter(|m| m.kind == MemoryRegionKind::Flash && m.settings.is_some())
    {
        let settings = m.settings.as_ref().unwrap();
        let row = vec![
            get_flash_region_type_name(m.name),
            settings.write_size.to_string(),
            settings.erase_size.to_string(),
        ];
        flash_regions_table.push(row);
    }

    let gpio_base = peripheral_map.get("GPIOA").unwrap().0.address as u32;
    let gpio_stride = 0x400;
    let mut init_gpio_analog = TokenStream::new();

    for pin in METADATA.pins {
        let port_letter = pin.name.chars().nth(1).unwrap();
        let pname = format!("GPIO{}", port_letter);
        let p = METADATA.peripherals.iter().find(|p| p.name == pname).unwrap();
        assert_eq!(0, (p.address as u32 - gpio_base) % gpio_stride);
        let port_num = (p.address as u32 - gpio_base) / gpio_stride;
        let pin_num: u32 = pin.name[2..].parse().unwrap();

        let port_num = if chip_name.starts_with("stm32n6") && port_num > 7 {
            port_num - 5 // Ports I-M are not present
        } else {
            port_num
        };

        pins_table.push(vec![
            pin.name.to_string(),
            p.name.to_string(),
            port_num.to_string(),
            pin_num.to_string(),
            format!("EXTI{}", pin_num),
        ]);

        // set all GPIOs to analog mode except for PA13 and PA14 which are SWDIO and SWDCLK
        let pin_port = (port_num * 16 + pin_num) as u8;
        if pin.name != "PA13" && pin.name != "PA14" {
            init_gpio_analog.extend(quote! {
                crate::gpio::PinNumber::new(#pin_port).set_as_analog();
            });
        }

        // If we have the split pins, we need to do a little extra work:
        // Add the "_C" variant to the table. The solution is not optimal, though.
        // Adding them only when the corresponding GPIOx also appears.
        // This should avoid unintended side-effects as much as possible.
        #[cfg(feature = "_split-pins-enabled")]
        for split_feature in &split_features {
            if split_feature.pin_name_without_c == pin.name {
                let pin_name = format_ident!("{}", split_feature.pin_name_with_c);

                g.extend(quote! {
                    impl_analog_pin!(#pin_name);
                });
            }
        }
    }

    if cfg!(feature = "gpio-init-analog") {
        g.extend(quote! {
            fn init_gpio_analog() {
                #init_gpio_analog
            }
        });
    }

    for (p, regs) in &peripheral_list {
        if regs.kind == "adc" {
            let adc_num = p.name.strip_prefix("ADC").unwrap();
            let mut adc_common = None;
            for p2 in METADATA.peripherals {
                if let Some(common_nums) = p2.name.strip_prefix("ADC").and_then(|s| s.strip_suffix("_COMMON"))
                    && common_nums.contains(adc_num)
                    // Common peripherals without registers (their bits live in the ADC block).
                    && p2.registers.is_some()
                {
                    adc_common = Some(p2);
                }
            }
            let adc_common = adc_common.map(|p| p.name).unwrap_or("none");
            // Which driver implementation handles this instance: the first component of the
            // register version (`v1_f4` -> legacy `v1`, ...). The U5 has both ADC generations
            // in one register version; its `ADC4` block is a `v2` ADC. The H72x/H73x `ADC3`
            // block is a second, 12-bit, `v3` layout next to the main one.
            let family = match (regs.version, regs.block) {
                ("v3_u5", "ADC4") => {
                    cfgs.enable("adc_v2");
                    cfgs.enable("adc_v2_u5");
                    "v2"
                }
                ("v3_h7", "ADC3") => {
                    cfgs.enable("adc_v3_h7_adc3");
                    "v3"
                }
                (version, _) => version.split('_').next().unwrap(),
            };
            // Which configuration options the hardware has, so the `Config` enums only offer
            // what this chip can do.
            for (cfg, enable) in [
                (
                    "adc_oversampler",
                    matches!(
                        regs.version,
                        "v2_l0"
                            | "v2_g0"
                            | "v2_wba"
                            | "v3_l4"
                            | "v3_g4"
                            | "v3_h7"
                            | "v3_u5"
                            | "v3_u3"
                            | "v3_n6"
                            | "v3_c5"
                    ),
                ),
                (
                    "adc_oversampler_1024",
                    matches!(
                        (regs.version, regs.block),
                        ("v3_u3" | "v3_n6" | "v3_c5", _) | ("v3_h7" | "v3_u5", "ADC")
                    ),
                ),
                (
                    "adc_sync_clock",
                    matches!(
                        regs.version,
                        "v2_f0" | "v2_l0" | "v2_wb1" | "v2_g0" | "v3_f3" | "v3_l4" | "v3_g4" | "v3_h7"
                    ),
                ),
                (
                    "adc_sync_div1",
                    matches!(
                        regs.version,
                        "v2_l0" | "v2_wb1" | "v2_g0" | "v3_f3" | "v3_l4" | "v3_g4" | "v3_h7"
                    ),
                ),
                ("adc_presc_f4", regs.version == "v1_f4"),
                ("adc_presc_l1", regs.version == "v1_l1"),
                (
                    "adc_presc_full",
                    matches!(
                        regs.version,
                        "v2_l0" | "v2_wb1" | "v2_g0" | "v2_wba" | "v3_u5" | "v3_l4" | "v3_g4" | "v3_h7" | "v3_u3"
                    ),
                ),
                (
                    "adc_res6",
                    !matches!(
                        (regs.version, regs.block),
                        ("v1_f1", _) | ("v3_h7", "ADC") | ("v3_u5", "ADC")
                    ),
                ),
                (
                    "adc_res14",
                    matches!((regs.version, regs.block), ("v3_h7", "ADC") | ("v3_u5", "ADC")),
                ),
                ("adc_res16", (regs.version, regs.block) == ("v3_h7", "ADC")),
            ] {
                if enable {
                    cfgs.enable(cfg);
                }
            }
            // The Rust type name of the register block (`ADC` -> `Adc`, `ADC4` -> `Adc4`).
            let block = {
                let mut b = regs.block.to_ascii_lowercase();
                b[..1].make_ascii_uppercase();
                b
            };
            let row = vec![p.name.to_string(), adc_common.to_string(), block, family.to_string()];
            adc_table.push(row);
        }

        for irq in p.interrupts {
            let row = vec![
                p.name.to_string(),
                regs.kind.to_string(),
                regs.block.to_string(),
                irq.signal.to_string(),
                irq.interrupt.to_ascii_uppercase(),
            ];
            interrupts_table.push(row)
        }
        if regs.kind == "spdifrx" && p.interrupts.is_empty() {
            interrupts_table.push(vec![
                p.name.to_string(),
                regs.kind.to_string(),
                regs.block.to_string(),
                "GLOBAL".to_string(),
                p.name.to_string(),
            ]);
        }

        let row = vec![regs.kind.to_string(), p.name.to_string()];
        peripherals_table.push(row);
    }

    cfgs.declare_all(&[
        "adc_vrefint_cal",
        "adc_temp_cal",
        "adc_temp_two_point",
        "adc_temp_one_point",
        "adc_temp_nominal",
    ]);

    if let Some(cal) = METADATA.adc_calibration {
        if let Some(vref) = cal.vrefint {
            cfgs.enable("adc_vrefint_cal");
            let vref_mv = vref.vref_mv as u32;
            let cal_bits = vref.cal_bits;
            g.extend(quote! {
                pub(crate) const ADC_VREF_CAL_MV: u32 = #vref_mv;
                pub(crate) const ADC_VREF_CAL_BITS: u8 = #cal_bits;
            });
        }
        if let Some(temp) = cal.temp {
            match temp {
                TempCalibration::TwoPoint(t) => {
                    cfgs.enable("adc_temp_cal");
                    cfgs.enable("adc_temp_two_point");
                    let vref_mv = t.vref_mv as u32;
                    let cal_bits = t.cal_bits;
                    let cal1_temp_c = t.cal1_temp_c as i32;
                    let cal2_temp_c = t.cal2_temp_c as i32;
                    g.extend(quote! {
                        pub(crate) const ADC_TEMP_CAL_MV: u32 = #vref_mv;
                        pub(crate) const ADC_TEMP_CAL_BITS: u8 = #cal_bits;
                        pub(crate) const ADC_TEMP_CAL1_C: i32 = #cal1_temp_c;
                        pub(crate) const ADC_TEMP_CAL2_C: i32 = #cal2_temp_c;
                    });
                }
                TempCalibration::OnePoint(t) => {
                    cfgs.enable("adc_temp_cal");
                    cfgs.enable("adc_temp_one_point");
                    let vref_mv = t.vref_mv as u32;
                    let cal_bits = t.cal_bits;
                    let cal1_temp_c = t.cal1_temp_c as i32;
                    let avg_slope_uv_per_c = t.avg_slope_uv_per_c;
                    g.extend(quote! {
                        pub(crate) const ADC_TEMP_CAL_MV: u32 = #vref_mv;
                        pub(crate) const ADC_TEMP_CAL_BITS: u8 = #cal_bits;
                        pub(crate) const ADC_TEMP_CAL1_C: i32 = #cal1_temp_c;
                        pub(crate) const ADC_TEMP_AVG_SLOPE_UV_PER_C: i32 = #avg_slope_uv_per_c;
                    });
                }
                TempCalibration::Nominal(t) => {
                    cfgs.enable("adc_temp_nominal");
                    let ref_temp_c = t.ref_temp_c as i32;
                    let v_ref_mv = t.v_ref_mv as u32;
                    let avg_slope_uv_per_c = t.avg_slope_uv_per_c;
                    g.extend(quote! {
                        pub(crate) const ADC_TEMP_REF_C: i32 = #ref_temp_c;
                        pub(crate) const ADC_TEMP_VREF_MV: u32 = #v_ref_mv;
                        pub(crate) const ADC_TEMP_AVG_SLOPE_UV_PER_C: i32 = #avg_slope_uv_per_c;
                    });
                }
            }
        }
    }

    cfgs.declare_all(&["power_stop0", "power_stop1", "power_stop2", "power_stop3"]);
    if let Some(power) = &METADATA.power {
        for m in power.modes {
            let cfg = match m.kind {
                PowerModeKind::Stop0 => "power_stop0",
                PowerModeKind::Stop1 => "power_stop1",
                PowerModeKind::Stop2 => "power_stop2",
                PowerModeKind::Stop3 => "power_stop3",
            };
            cfgs.enable(cfg);
        }
    }

    g.extend(dfsdm_codegen::gen_shapes());

    let mut dmas = TokenStream::new();
    let has_dmamux = METADATA
        .peripherals
        .iter()
        .flat_map(|p| &p.registers)
        .any(|p| p.kind == "dmamux");

    let mut dma_irqs: BTreeMap<&str, Vec<String>> = BTreeMap::new();

    for (p, r) in &peripheral_list {
        match r.kind {
            "dma" | "bdma" | "gpdma" | "lpdma" => {
                for irq in p.interrupts {
                    let ch_name = format!("{}_{}", p.name, irq.signal);
                    let ch = METADATA.dma_channels.iter().find(|c| c.name == ch_name);

                    if ch.is_none() {
                        continue;
                    }

                    dma_irqs.entry(irq.interrupt).or_default().push(ch_name);
                }
            }
            "mdma" => {
                for irq in p.interrupts {
                    for c in METADATA.dma_channels.iter().filter(|c| c.name.starts_with("MDMA")) {
                        dma_irqs.entry(irq.interrupt).or_default().push(c.name.to_string());
                    }
                }
            }
            _ => (),
        }
    }

    // Build a map from DMA channel name to its interrupt name.
    // This is used to generate the interrupt type for each DMA channel.
    let mut dma_ch_to_irq: BTreeMap<&str, Vec<String>> = BTreeMap::new();

    for (irq, channels) in &dma_irqs {
        for channel in channels {
            dma_ch_to_irq.entry(channel).or_default().push(irq.to_string());
        }
    }

    let mut has_gpdma_2d = false;

    for ch in METADATA.dma_channels.iter() {
        let (dma_peri, _) = peripheral_map.get(ch.dma).unwrap();
        let stop_mode = dma_peri
            .rcc
            .as_ref()
            .map(|_| legacy_stop_mode(&chip_name, dma_peri.name))
            .unwrap_or_else(|| format_ident!("Stop1"));

        let name = format_ident!("{}", ch.name);

        // Get the interrupt type for this DMA channel
        let irq_name = dma_ch_to_irq
            .get(ch.name)
            .and_then(|v| v.first())
            .unwrap_or_else(|| panic!("failed to find dma interrupt for channel {}", ch.name));
        let irq_ident = format_ident!("{}", irq_name);
        let irq_type = quote!(crate::interrupt::typelevel::#irq_ident);

        let irq_pac = quote!(crate::pac::Interrupt::#irq_ident);

        g.extend(quote!(dma_channel_impl!(#name, #irq_type);));

        if ch.supports_2d.unwrap_or(false) {
            g.extend(quote!(dma_channel_2d_impl!(#name);));
        }

        let dma = format_ident!("{}", ch.dma);
        let ch_num = ch.channel as usize;
        let bi = dma_peri.registers.as_ref().unwrap();

        if ch.supports_2d.unwrap_or(false) && bi.kind == "gpdma" {
            has_gpdma_2d = true;
        }

        let dma_info = match bi.kind {
            "dma" => quote!(crate::dma::DmaInfo::Dma(crate::pac::#dma)),
            "bdma" => quote!(crate::dma::DmaInfo::Bdma(crate::pac::#dma)),
            "gpdma" => quote!(crate::dma::DmaInfo::Gpdma(crate::pac::#dma)),
            "mdma" => quote!(crate::dma::DmaInfo::Mdma(crate::pac::#dma)),
            "lpdma" => quote!(crate::dma::DmaInfo::Lpdma(crate::pac::#dma)),
            _ => panic!("bad dma channel kind {}", bi.kind),
        };

        let dmamux = if has_dmamux {
            match &ch.dmamux {
                Some(dmamux) => {
                    let dmamux = format_ident!("{}", dmamux);
                    let num = ch.dmamux_channel.unwrap() as usize;
                    quote! {
                        dmamux: Some(crate::dma::DmamuxInfo {
                            mux: crate::pac::#dmamux,
                            num: #num,
                        }),
                    }
                }
                None => quote!(dmamux: None),
            }
        } else {
            quote!()
        };

        let supports_2d_field = match bi.kind {
            "gpdma" | "lpdma" => {
                let supports_2d = ch.supports_2d.unwrap_or(false);
                quote!(#[cfg(gpdma2d)] supports_2d: #supports_2d,)
            }
            _ => quote!(),
        };

        dmas.extend(quote! {
            crate::dma::ChannelInfo {
                dma: #dma_info,
                num: #ch_num,
                #supports_2d_field
                #[cfg(any(feature = "_dual-core", feature = "low-power"))]
                irq: #irq_pac,
                #[cfg(feature = "low-power")]
                stop_mode: crate::rcc::StopMode::#stop_mode,
                #dmamux
            },
        });
    }

    if has_gpdma_2d {
        cfgs.enable("gpdma2d");
    }

    g.extend(quote! {
        pub(crate) const DMA_CHANNELS: &[crate::dma::ChannelInfo] = &[#dmas];
    });

    let ch_names = METADATA.dma_channels.iter().map(|ch| format_ident!("{}", ch.name));
    g.extend(quote! {
        #[derive(Copy, Clone)]
        #[repr(u8)]
        #[allow(non_camel_case_types)]
        pub(crate) enum DmaChannel {
            #(#ch_names),*
        }
    });

    // Generate per-channel ringbuffer table statics and lookup function.
    let mut ringbuffer_statics = TokenStream::new();
    let mut ringbuffer_arms = TokenStream::new();

    // Memory regions that hold the descriptor tables of DMA controllers whose
    // access is restricted (stm32-data `dma_memory_regions`), so that
    // `gen_memory_x` can emit the matching linker region and section.
    let mut dma_table_regions: BTreeSet<&str> = BTreeSet::new();
    let default_ram = get_memory_range(memory, MemoryRegionKind::Ram);

    for ch in METADATA.dma_channels.iter() {
        let dma_peri = peripheral_map.get(ch.dma).unwrap().0;
        let bi = dma_peri.registers.as_ref().unwrap();
        if bi.kind == "gpdma" || bi.kind == "lpdma" {
            let ch_name = format_ident!("{}", ch.name);
            let static_name = format_ident!("_RINGBUFFER_TABLE_{}", ch.name);

            // A controller with restricted memory access must find its
            // descriptor in a region it can reach: LPDMA1 on U5 can only
            // access SRAM4, for instance, so a table in the default RAM
            // layout would hard fault. Put the table in the first allowed
            // region that the default RAM layout does not already cover;
            // `gen_memory_x` emits the section rule that places it there.
            let section = dma_peri
                .dma_memory_regions
                .and_then(|regions| {
                    regions.iter().copied().find(|region| {
                        memory.iter().any(|m| {
                            m.name == *region
                                && m.kind == MemoryRegionKind::Ram
                                && !(m.address >= default_ram.0 && m.address + m.size <= default_ram.0 + default_ram.1)
                        })
                    })
                })
                .map(|region| {
                    dma_table_regions.insert(region);
                    format!(".{}", region.to_ascii_lowercase())
                });

            let section_attr = section.map_or_else(TokenStream::new, |section| {
                quote! { #[unsafe(link_section = #section)] }
            });

            ringbuffer_statics.extend(quote! {
                #section_attr
                static #static_name: crate::dma::RingbufferTableSlot = crate::dma::RingbufferTableSlot::new();
            });

            ringbuffer_arms.extend(quote! {
                DmaChannel::#ch_name => #static_name.get_mut(),
            });
        }
    }

    g.extend(quote! {
        #[cfg(any(gpdma, lpdma))]
        #[allow(unused)]
        pub(crate) unsafe fn ringbuffer_table(channel: DmaChannel) -> &'static mut core::mem::MaybeUninit<crate::dma::Table<crate::dma::LinearItem, 1>> {
            #ringbuffer_statics
            match channel {
                #ringbuffer_arms
                #[allow(unreachable_patterns)]
                _ => unreachable!(),
            }
        }
    });

    // ========
    // Generate gpio_block() function

    let gpio_base = peripheral_map.get("GPIOA").unwrap().0.address as usize;
    let gpio_stride = 0x400_usize;

    for (p, bi) in &peripheral_list {
        if bi.kind == "gpio" {
            assert_eq!(0, (p.address as usize - gpio_base) % gpio_stride);
        }
    }

    g.extend(quote!(
        pub const fn gpio_block(port_num: usize) -> crate::pac::gpio::Gpio {
            #[cfg(stm32n6)]
            let port_num = if port_num > 7 {
                port_num + 5 // Ports I-M are not present
            } else {
                port_num
            };

            unsafe { crate::pac::gpio::Gpio::from_ptr((#gpio_base + #gpio_stride*port_num) as _) }
        }
    ));

    // ========
    // Generate backup sram constants
    if let Some(m) = memory.iter().find(|m| m.name == "BKPSRAM") {
        let bkpsram_base = m.address as usize;
        let bkpsram_size = m.size as usize;

        g.extend(quote!(
            pub const BKPSRAM_BASE: usize = #bkpsram_base;
            pub const BKPSRAM_SIZE: usize = #bkpsram_size;
        ));
    }

    // Generate constants identifying Tightly Coupled RAM regions
    if let Some(m) = memory.iter().find(|m| m.name == "ITCM") {
        let start = m.address;
        let end = m.address + m.size;

        g.extend(quote!(
            pub const MEMORY_REGION_ITCM: core::ops::Range<u32> = #start..#end;
        ));
    }

    if let Some(m) = memory.iter().find(|m| m.name == "DTCM") {
        let start = m.address;
        let end = m.address + m.size;

        g.extend(quote!(
            pub const MEMORY_REGION_DTCM: core::ops::Range<u32> = #start..#end;
        ));
    }

    // ========
    // Generate flash constants

    if has_flash {
        let flash_regions: Vec<&MemoryRegion> = memory
            .iter()
            .filter(|x| x.kind == MemoryRegionKind::Flash && x.name.starts_with("BANK_"))
            .collect();
        let first_flash = flash_regions.iter().min_by_key(|region| region.address).unwrap();
        let total_flash_size = flash_regions
            .iter()
            .map(|x| x.size)
            .reduce(|acc, item| acc + item)
            .unwrap();
        let write_sizes: HashSet<_> = flash_regions
            .iter()
            .map(|r| r.settings.as_ref().unwrap().write_size)
            .collect();
        assert_eq!(1, write_sizes.len());

        let flash_base = first_flash.address as usize;
        let total_flash_size = total_flash_size as usize;
        let write_size = (*write_sizes.iter().next().unwrap()) as usize;

        // Merge adjacent/overlapping flash regions into contiguous blocks
        let mut flash_regions_sorted: Vec<(usize, usize)> = flash_regions
            .iter()
            .map(|r| (r.address as usize, r.size as usize))
            .collect();
        flash_regions_sorted.sort_by_key(|(addr, _)| *addr);

        let mut contiguous_regions: Vec<(usize, usize)> = Vec::new();
        for (addr, size) in flash_regions_sorted {
            if let Some((last_addr, last_size)) = contiguous_regions.last_mut() {
                let last_end = *last_addr + *last_size;
                if addr <= last_end {
                    // Overlapping or adjacent — extend the current region
                    let new_end = addr + size;
                    if new_end > last_end {
                        *last_size = new_end - *last_addr;
                    }
                } else {
                    // Gap — start a new region
                    contiguous_regions.push((addr, size));
                }
            } else {
                contiguous_regions.push((addr, size));
            }
        }

        let flash_region_count = contiguous_regions.len();
        let region_tokens = contiguous_regions.iter().map(|(addr, size)| quote!((#addr, #size)));

        g.extend(quote!(
            pub const FLASH_BASE: usize = #flash_base;
            pub const FLASH_SIZE: usize = #total_flash_size;
            pub const WRITE_SIZE: usize = #write_size;
            pub const FLASH_CONTIGUOUS_REGIONS: [(usize, usize); #flash_region_count] = [
                #(#region_tokens),*
            ];
        ));
    }

    // ========
    // Generate EEPROM constants

    cfgs.declare("eeprom");

    let eeprom_memory_regions: Vec<&MemoryRegion> =
        memory.iter().filter(|x| x.kind == MemoryRegionKind::Eeprom).collect();

    if !eeprom_memory_regions.is_empty() {
        cfgs.enable("eeprom");

        let mut sorted_eeprom_regions = eeprom_memory_regions.clone();
        sorted_eeprom_regions.sort_by_key(|r| r.address);

        let first_eeprom_address = sorted_eeprom_regions[0].address;
        let mut total_eeprom_size = 0;
        let mut current_expected_address = first_eeprom_address;

        for region in sorted_eeprom_regions.iter() {
            if region.address != current_expected_address {
                // For STM32L0 and STM32L1, EEPROM regions (if multiple) are expected to be contiguous.
                // If they are not, this indicates an issue with the chip metadata or an unsupported configuration.
                panic!(
                    "EEPROM regions for chip {} are not contiguous, which is unexpected for L0/L1 series. \
                    First region: '{}' at {:#X}. Found next non-contiguous region: '{}' at {:#X}. \
                    Please verify chip metadata. Embassy currently assumes contiguous EEPROM for these series.",
                    chip_name, sorted_eeprom_regions[0].name, first_eeprom_address, region.name, region.address
                );
            }
            total_eeprom_size += region.size;
            current_expected_address += region.size;
        }

        let eeprom_base_usize = first_eeprom_address as usize;
        let total_eeprom_size_usize = total_eeprom_size as usize;

        g.extend(quote! {
            pub const EEPROM_BASE: usize = #eeprom_base_usize;
            pub const EEPROM_SIZE: usize = #total_eeprom_size_usize;
        });
    }

    // ========
    // Generate macro-tables

    for irq in METADATA.interrupts {
        let name = irq.name.to_ascii_uppercase();
        interrupts_table.push(vec![name.clone()]);
        if name.contains("EXTI") {
            interrupts_table.push(vec!["EXTI".to_string(), name.clone()]);
        }
    }

    let mut m = clocks_macro.to_string();

    // DO NOT ADD more macros like these.
    // These turned to be a bad idea!
    // Instead, make build.rs generate the final code.
    make_table(&mut m, "foreach_flash_region", &flash_regions_table);
    make_table(&mut m, "foreach_interrupt", &interrupts_table);
    make_table(&mut m, "foreach_peripheral", &peripherals_table);
    make_table(&mut m, "foreach_pin", &pins_table);
    make_table(&mut m, "foreach_adc", &adc_table);

    let out_dir = &PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let out_file = out_dir.join("_macros.rs").to_string_lossy().to_string();
    fs::write(&out_file, m).unwrap();
    rustfmt(&out_file);

    // ========
    // Write generated.rs

    let out_file = out_dir.join("_generated.rs").to_string_lossy().to_string();
    fs::write(&out_file, g.to_string()).unwrap();
    rustfmt(&out_file);

    // ========
    // Configs for multicore and for targeting groups of chips

    fn get_chip_cfgs(chip_name: &str) -> Vec<String> {
        let mut cfgs = Vec::new();

        // Multicore

        let mut s = chip_name.split('_');
        let mut chip_name: String = s.next().unwrap().to_string();
        let core_name = if let Some(c) = s.next() {
            if !c.starts_with("CM") {
                chip_name.push('_');
                chip_name.push_str(c);
                None
            } else {
                Some(c)
            }
        } else {
            None
        };

        if let Some(core) = core_name {
            cfgs.push(format!("{}_{}", &chip_name[..chip_name.len() - 2], core));
        }

        // Configs for targeting groups of chips
        if &chip_name[..8] == "stm32wba" {
            cfgs.push(chip_name[..8].to_owned()); // stm32wba
            cfgs.push(chip_name[..9].to_owned()); // stm32wba5 / stm32wba6
            cfgs.push(chip_name[..10].to_owned()); // stm32wba52
            cfgs.push(format!("package_{}", &chip_name[10..11]));
            cfgs.push(format!("flashsize_{}", &chip_name[11..12]));
        } else {
            if &chip_name[..8] == "stm32h7r" || &chip_name[..8] == "stm32h7s" {
                cfgs.push("stm32h7rs".to_owned());
            } else {
                cfgs.push(chip_name[..7].to_owned()); // stm32f4
            }
            cfgs.push(chip_name[..9].to_owned()); // stm32f429
            cfgs.push(format!("{}x", &chip_name[..8])); // stm32f42x
            cfgs.push(format!("{}x{}", &chip_name[..7], &chip_name[8..9])); // stm32f4x9
            cfgs.push(format!("package_{}", &chip_name[9..10]));
            cfgs.push(format!("flashsize_{}", &chip_name[10..11]));
        }

        // Mark the L4+ chips as they have many differences to regular L4.
        if &chip_name[..7] == "stm32l4" {
            if "pqrs".contains(&chip_name[7..8]) {
                cfgs.push("stm32l4_plus".to_owned());
            } else {
                cfgs.push("stm32l4_nonplus".to_owned());
            }
        }

        if chip_name.starts_with("stm32h5e") || chip_name.starts_with("stm32h5f") {
            cfgs.push("stm32h5ef".to_owned());
        }

        cfgs
    }

    cfgs.enable_all(&get_chip_cfgs(&chip_name));
    for &chip_name in ALL_CHIPS.iter() {
        cfgs.declare_all(&get_chip_cfgs(&chip_name.to_ascii_lowercase()));
    }

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/dfsdm/codegen.rs");

    if cfg!(feature = "memory-x") {
        gen_memory_x(memory, out_dir, &dma_table_regions);
        println!("cargo:rustc-link-search={}", out_dir.display());
    } else {
        // Without `memory-x` the linker script is the user's to write: spell
        // out what their `memory.x` needs for restricted DMA controllers to
        // find their descriptor tables.
        for region in &dma_table_regions {
            let m = memory.iter().find(|m| m.name == *region).unwrap();
            let section = format!(".{}", region.to_ascii_lowercase());
            println!(
                "cargo:warning=embassy-stm32: DMA descriptor tables must be placed in {region} (0x{:08x}..0x{:08x}), but the `memory-x` feature is off; add to memory.x: `{region} : ORIGIN = 0x{:08x}, LENGTH = {}K` in MEMORY and `SECTIONS {{ {section} (NOLOAD) : {{ *({section}) *({section}.*) }} > {region} }}`",
                m.address,
                m.address + m.size,
                m.address,
                m.size / 1024,
            );
        }
    }
}

enum GetOneError {
    None,
    Multiple,
}

trait IteratorExt: Iterator {
    fn get_one(self) -> Result<Self::Item, GetOneError>;
}

impl<T: Iterator> IteratorExt for T {
    fn get_one(mut self) -> Result<Self::Item, GetOneError> {
        match self.next() {
            None => Err(GetOneError::None),
            Some(res) => match self.next() {
                Some(_) => Err(GetOneError::Multiple),
                None => Ok(res),
            },
        }
    }
}

fn make_table(out: &mut String, name: &str, data: &Vec<Vec<String>>) {
    write!(
        out,
        "#[allow(unused)]
macro_rules! {} {{
    ($($pat:tt => $code:tt;)*) => {{
        macro_rules! __{}_inner {{
            $(($pat) => $code;)*
            ($_:tt) => {{}}
        }}
",
        name, name
    )
    .unwrap();

    for row in data {
        writeln!(out, "        __{}_inner!(({}));", name, row.join(",")).unwrap();
    }

    write!(
        out,
        "    }};
}}"
    )
    .unwrap();
}

fn get_flash_region_name(name: &str) -> String {
    let name = name.replace("BANK_", "BANK").replace("REGION_", "REGION");
    if name.contains("REGION") {
        name
    } else {
        name + "_REGION"
    }
}

fn get_flash_region_type_name(name: &str) -> String {
    get_flash_region_name(name)
        .replace("BANK", "Bank")
        .replace("REGION", "Region")
        .replace('_', "")
}

/// rustfmt a given path.
/// Failures are logged to stderr and ignored.
fn rustfmt(path: impl AsRef<Path>) {
    let path = path.as_ref();
    match Command::new("rustfmt").args([path]).output() {
        Err(e) => {
            eprintln!("failed to exec rustfmt {:?}: {:?}", path, e);
        }
        Ok(out) => {
            if !out.status.success() {
                eprintln!("rustfmt {:?} failed:", path);
                eprintln!("=== STDOUT:");
                std::io::stderr().write_all(&out.stdout).unwrap();
                eprintln!("=== STDERR:");
                std::io::stderr().write_all(&out.stderr).unwrap();
            }
        }
    }
}

fn gen_memory_x(memory: &[MemoryRegion], out_dir: &Path, dma_table_regions: &BTreeSet<&str>) {
    let mut memory_x = String::new();

    let flash = get_memory_range(memory, MemoryRegionKind::Flash);
    let ram = get_memory_range(memory, MemoryRegionKind::Ram);

    write!(memory_x, "MEMORY\n{{\n").unwrap();
    writeln!(
        memory_x,
        "    FLASH : ORIGIN = 0x{:08x}, LENGTH = {:>4}K /* {} */",
        flash.0,
        flash.1 / 1024,
        flash.2
    )
    .unwrap();
    writeln!(
        memory_x,
        "    RAM   : ORIGIN = 0x{:08x}, LENGTH = {:>4}K /* {} */",
        ram.0,
        ram.1 / 1024,
        ram.2
    )
    .unwrap();

    // Regions that hold the descriptor tables of DMA controllers whose access
    // is restricted (stm32-data `dma_memory_regions`), e.g. SRAM4 for U5
    // LPDMA1. They sit outside the default RAM layout, so they need a memory
    // region of their own here.
    for region in dma_table_regions {
        let m = memory.iter().find(|m| m.name == *region).unwrap();
        writeln!(
            memory_x,
            "    {:<7} : ORIGIN = 0x{:08x}, LENGTH = {:>4}K /* {} */",
            m.name,
            m.address,
            m.size / 1024,
            m.name
        )
        .unwrap();
    }
    write!(memory_x, "}}\n").unwrap();

    // Sections collecting those descriptor tables (and anything else the user
    // links there) in the regions above. NOLOAD: the tables are `MaybeUninit`
    // and written before the DMA controller reads them.
    if !dma_table_regions.is_empty() {
        write!(memory_x, "\nSECTIONS\n{{\n").unwrap();
        for region in dma_table_regions {
            let section = format!(".{}", region.to_ascii_lowercase());
            writeln!(memory_x, "    {section} (NOLOAD) : {{").unwrap();
            write!(
                memory_x,
                "        *({section})\n        *({section}.*)\n    }} > {region}\n"
            )
            .unwrap();
        }
        write!(memory_x, "}}").unwrap();
    }

    std::fs::write(out_dir.join("memory.x"), memory_x.as_bytes()).unwrap();
}

fn get_memory_range(memory: &[MemoryRegion], kind: MemoryRegionKind) -> (u32, u32, String) {
    let mut mems: Vec<_> = memory.iter().filter(|m| m.kind == kind && m.size != 0).collect();
    mems.sort_by_key(|m| m.address);

    let mut start = u32::MAX;
    let mut end = u32::MAX;
    let mut names = Vec::new();
    let mut best: Option<(u32, u32, String)> = None;
    for m in mems {
        if !mem_filter(METADATA.name, m.name) {
            continue;
        }

        if m.address != end {
            names = Vec::new();
            start = m.address;
            end = m.address;
        }

        end += m.size;
        names.push(m.name.to_string());

        if best.is_none() || end - start > best.as_ref().unwrap().1 {
            best = Some((start, end - start, names.join(" + ")));
        }
    }

    best.unwrap()
}

fn mem_filter(chip: &str, region: &str) -> bool {
    // in STM32WB, SRAM2a/SRAM2b are reserved for the radio core.
    if chip.starts_with("STM32WB")
        && !chip.starts_with("STM32WBA")
        && !chip.starts_with("STM32WB0")
        && region.starts_with("SRAM2")
    {
        return false;
    }

    if region.starts_with("SDRAM_") || region.starts_with("FMC_") || region.starts_with("OCTOSPI_") {
        return false;
    }

    true
}

fn parse_adc_pin_signal(signal: &str) -> Option<(u8, bool)> {
    if signal.starts_with("INP") {
        Some((signal.strip_prefix("INP").unwrap().parse().unwrap(), false))
    } else if signal.starts_with("INN") {
        Some((signal.strip_prefix("INN").unwrap().parse().unwrap(), true))
    } else if signal.starts_with("IN") && signal.ends_with('b') {
        // We number STM32L1 ADC bank 1 as 0..=31, bank 2 as 32..=63.
        let signal = signal.strip_prefix("IN").unwrap().strip_suffix('b').unwrap();
        Some((32u8 + signal.parse::<u8>().unwrap(), false))
    } else if signal.starts_with("IN") {
        Some((signal.strip_prefix("IN").unwrap().parse().unwrap(), false))
    } else {
        None
    }
}

/// Split `"FOO12"` into `("FOO", 12)`. Returns `None` if `s` doesn't end with a digit or is all digits.
fn split_trailing_number(s: &str) -> Option<(&str, u32)> {
    let prefix = s.trim_end_matches(|c: char| c.is_ascii_digit());
    if prefix.is_empty() || prefix.len() == s.len() {
        return None;
    }
    Some((prefix, s[prefix.len()..].parse().unwrap()))
}

#[derive(Copy, Clone, Debug)]
struct Frac {
    num: u32,
    denom: u32,
}

impl Frac {
    fn simplify(self) -> Self {
        let d = gcd(self.num, self.denom);
        Self {
            num: self.num / d,
            denom: self.denom / d,
        }
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 {
        return a;
    }
    gcd(b, a % b)
}

fn is_bool_field(peripheral: &str, register: &str, field: &str) -> bool {
    let field_metadata = METADATA
        .peripherals
        .iter()
        .filter(|p| p.name == peripheral)
        .flat_map(|p| p.registers.as_ref().unwrap().ir.fieldsets.iter())
        .filter(|f| f.name.eq_ignore_ascii_case(register))
        .flat_map(|f| f.fields.iter())
        .find(|f| f.name.eq_ignore_ascii_case(field))
        .unwrap();

    field_metadata.bit_size == 1
}
