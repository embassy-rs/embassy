//! USB Host MSC (flash drive, direct or behind a HS hub) test for NUCLEO-WBA65RI.

#![no_std]
#![no_main]

use defmt::*;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_futures::select::{Either, select};
use embassy_stm32::usb::HostDriver;
use embassy_stm32::{Config, bind_interrupts, peripherals, usb};
use embassy_time::{Duration, Instant, Timer};
use embassy_usb::class::hub::host::{HubEvent, HubHandler};
use embassy_usb::class::msc::host::{MscDevice, find_msc};
use embassy_usb::driver::host::DeviceEvent;
use embassy_usb::host::handler::HandlerEvent;
use embassy_usb::host::{BusRoute, BusState};
use panic_probe as _;
use static_cell::StaticCell;

bind_interrupts!(struct Irqs {
    USB_OTG_HS => usb::HostInterruptHandler<peripherals::USB_OTG_HS>;
});

#[repr(align(4))]
struct AlignedBuf([u8; 16 * 1024]);

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    info!("USB Host MSC example");

    let mut config = Config::default();
    {
        use embassy_stm32::rcc::*;
        config.rcc.pll1 = Some(Pll {
            source: PllSource::Hsi,
            prediv: PllPreDiv::Div1,
            mul: PllMul::Mul30,
            divr: Some(PllDiv::Div5),
            divq: Some(PllDiv::Div10),
            divp: Some(PllDiv::Div30),
            frac: Some(0),
        });
        config.rcc.mux.otghssel = mux::Otghssel::Pll1P;
    }
    let p = embassy_stm32::init(config);

    let mut dma_staging = [0u32; 512];
    let driver = HostDriver::new_hs_host_with_dma_buffer(p.USB_OTG_HS, p.PD6, p.PD7, Irqs, &mut dma_staging);
    static BUS_STATE: BusState = BusState::new();
    let (mut bus_ctrl, bus) = embassy_usb::host::bus(driver, &BUS_STATE);
    static IO_BUF: StaticCell<AlignedBuf> = StaticCell::new();
    let buf = &mut IO_BUF.init(AlignedBuf([0; 16 * 1024])).0;
    info!("USB host initialized, waiting for device...");

    loop {
        let speed = bus_ctrl.wait_for_connection().await;
        info!("Root port connected at speed {:?}", speed);

        let mut config_buf = [0u8; 256];
        let (mut enum_info, mut config_len) = match bus.enumerate(BusRoute::Direct(speed), &mut config_buf).await {
            Ok(r) => r,
            Err(e) => {
                error!("Root enumeration failed: {:?}", e);
                continue;
            }
        };
        info!(
            "Root enumerated: VID={:04x} PID={:04x} class={:02x} addr={}",
            enum_info.device_desc.vendor_id,
            enum_info.device_desc.product_id,
            enum_info.device_desc.device_class,
            enum_info.device_address
        );

        let mut _hub_hold = None;
        if find_msc(&config_buf[..config_len]).is_none() && enum_info.device_desc.device_class == 0x09 {
            info!("Hub detected, registering...");
            let mut hub = match HubHandler::<_, 8>::try_register(&bus, &enum_info).await {
                Ok(h) => h,
                Err(e) => {
                    error!("Hub registration failed: {:?}", e);
                    continue;
                }
            };

            let mut found = None;
            for _ in 0..32 {
                match select(hub.wait_for_event(), Timer::after(Duration::from_secs(3))).await {
                    Either::First(Ok(HandlerEvent::HandlerEvent(HubEvent::DeviceDetected { port, speed }))) => {
                        info!("Hub port {} detected device at {:?}", port, speed);
                        let mut dev_cfg = [0u8; 256];
                        match hub.enumerate_port(&mut dev_cfg, port, speed).await {
                            Ok((info, len)) => {
                                info!(
                                    "Downstream enumerated: VID={:04x} PID={:04x} class={:02x} addr={}",
                                    info.device_desc.vendor_id,
                                    info.device_desc.product_id,
                                    info.device_desc.device_class,
                                    info.device_address
                                );
                                if find_msc(&dev_cfg[..len]).is_some() {
                                    config_buf = dev_cfg;
                                    found = Some((info, len));
                                    break;
                                }
                            }
                            Err(e) => warn!("Hub port {} enum failed: {:?}", port, e),
                        }
                    }
                    Either::First(Ok(_)) => {}
                    Either::First(Err(e)) => {
                        error!("Hub event error: {:?}", e);
                        break;
                    }
                    Either::Second(_) => {
                        warn!("Timed out waiting for MSC device on hub");
                        break;
                    }
                }
            }
            let Some((info, len)) = found else {
                continue;
            };
            enum_info = info;
            config_len = len;
            _hub_hold = Some(hub);
        }

        let device = match MscDevice::new(&bus, &enum_info, &config_buf[..config_len]).await {
            Ok(d) => d,
            Err(e) => {
                error!("MSC init failed: {:?}", e);
                continue;
            }
        };
        info!("MSC initialized with {} LUN(s)", device.num_luns());

        let mut lun = unwrap!(device.lun(0));
        let mut inq = [0u8; 36];
        match lun.inquiry(&mut inq).await {
            Ok(info) => info!(
                "INQUIRY: {:?} removable={} vendor={:a} product={:a} rev={:a}",
                info.peripheral, info.removable, info.vendor, info.product, info.revision
            ),
            Err(e) => {
                error!("INQUIRY failed: {:?}", e);
                continue;
            }
        }

        for _ in 0..20 {
            match lun.test_unit_ready().await {
                Ok(true) => break,
                Ok(false) => {}
                Err(e) => warn!("TUR failed: {:?}", e),
            }
            Timer::after_millis(100).await;
        }

        let cap = match lun.capacity().await {
            Ok(c) => c,
            Err(e) => {
                error!("READ CAPACITY failed: {:?}", e);
                continue;
            }
        };
        info!(
            "Capacity: {} blocks x {} bytes ({} MiB)",
            cap.block_count,
            cap.block_size,
            cap.block_count * cap.block_size as u64 / (1024 * 1024)
        );

        match lun.read_blocks(0, &mut buf[..512]).await {
            Ok(()) => info!("Aligned read LBA0 ok, sig={:02x} {:02x}", buf[510], buf[511]),
            Err(e) => {
                error!("Aligned LBA0 failed: {:?}", e);
                continue;
            }
        }

        let mut unaligned = [0u8; 514];
        match lun.read_blocks(0, &mut unaligned[1..513]).await {
            Ok(()) => {
                if unaligned[1..513] == buf[..512] {
                    info!("Unaligned bounce read LBA0 matches aligned read byte-for-byte!");
                } else {
                    error!("Unaligned mismatch!");
                }
            }
            Err(e) => error!("Unaligned LBA0 failed: {:?}", e),
        }

        // Sequential 1 MiB (64 x 16 KiB) throughput benchmark.
        let blocks_per_xfer = (buf.len() / cap.block_size as usize) as u64;
        let iters = 64u64;
        let total_bytes = iters * buf.len() as u64;
        let start = Instant::now();
        let mut lba = 0u64;
        let mut ok = true;
        for _ in 0..iters {
            if let Err(e) = lun.read_blocks(lba, &mut buf[..]).await {
                error!("Benchmark read failed at LBA {}: {:?}", lba, e);
                ok = false;
                break;
            }
            lba = (lba + blocks_per_xfer) % cap.block_count;
        }
        if ok {
            let elapsed_ms = start.elapsed().as_millis().max(1);
            let kb_s = total_bytes * 1000 / (elapsed_ms * 1024);
            info!("Read {} KiB in {} ms ({} KiB/s)", total_bytes / 1024, elapsed_ms, kb_s);
        }

        info!("Waiting for disconnect...");
        while bus_ctrl.wait_for_device_event().await != DeviceEvent::Disconnected {}
        info!("Disconnected");
    }
}
