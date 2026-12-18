#![no_std]
#![no_main]

use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_rp::bind_interrupts;
use embassy_rp::peripherals::USB;
use embassy_rp::usb::{Driver, InterruptHandler};
#[cfg(feature = "acm")]
use embassy_usb::class::cdc_acm::device as acm;
use embassy_usb::class::cdc_ncm::device as ncm;
use embassy_usb::{Builder, Config, UsbDevice};
use panic_probe as _;
use static_cell::{ConstStaticCell, StaticCell};

mod server;

bind_interrupts!(struct Irqs {
    USBCTRL_IRQ => InterruptHandler<USB>;
});

type Usb = Driver<'static, USB>;

#[embassy_executor::task]
async fn usb_task(mut usb: UsbDevice<'static, Usb>) -> ! {
    usb.run().await
}

#[embassy_executor::task]
async fn ncm_task(runner: ncm::embassy_net::Runner<'static, Usb>) -> ! {
    runner.run().await
}

#[cfg(feature = "acm")]
#[embassy_executor::task]
async fn acm_task(mut serial: acm::CdcAcmClass<'static, Usb>) -> ! {
    let mut buf = [0; 64];
    loop {
        serial.wait_connection().await;
        while let Ok(n) = serial.read_packet(&mut buf).await {
            if serial.write_packet(&buf[..n]).await.is_err()
                || (n == buf.len() && serial.write_packet(&[]).await.is_err())
            {
                break;
            }
        }
    }
}

#[embassy_executor::main(executor = "embassy_rp::executor::Executor", entry = "cortex_m_rt::entry")]
async fn main(spawner: Spawner) {
    let p = embassy_rp::init(Default::default());
    static CONFIG: ConstStaticCell<[u8; 256]> = ConstStaticCell::new([0; 256]);
    static BOS: ConstStaticCell<[u8; 64]> = ConstStaticCell::new([0; 64]);
    static CONTROL: ConstStaticCell<[u8; 128]> = ConstStaticCell::new([0; 128]);
    let mut builder = Builder::new(
        Driver::new(p.USB, Irqs),
        Config::new(0xc0de, 0xcafe),
        CONFIG.take(),
        BOS.take(),
        &mut [],
        CONTROL.take(),
    );
    static NCM: StaticCell<ncm::State> = StaticCell::new();
    let host = ncm::Config::new([0x02, 0, 0, 0, 0, 2]);
    let class = ncm::CdcNcmClass::new(&mut builder, NCM.init(ncm::State::new()), host);
    #[cfg(feature = "acm")]
    {
        static ACM: StaticCell<acm::State> = StaticCell::new();
        let serial = acm::CdcAcmClass::new(&mut builder, ACM.init(acm::State::new()), acm::Config::new());
        spawner.spawn(acm_task(serial).unwrap());
    }
    spawner.spawn(usb_task(builder.build()).unwrap());

    static STATE: StaticCell<ncm::embassy_net::State<4, 4>> = StaticCell::new();
    static DEVICE: StaticCell<ncm::embassy_net::Device> = StaticCell::new();
    let (runner, device) = class.into_embassy_net_device(STATE.init(ncm::embassy_net::State::new()), server::MAC, 1514);
    spawner.spawn(ncm_task(runner).unwrap());
    server::run(spawner, DEVICE.init(device)).await
}
