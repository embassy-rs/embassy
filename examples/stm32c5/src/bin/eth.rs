#![no_std]
#![no_main]

use defmt::*;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_net::tcp::TcpSocket;
use embassy_net::wire::Ipv4Addr;
use embassy_net::{StackStorage, StaticPool};
use embassy_stm32::eth::{Ethernet, GenericPhy, PacketQueue, Sma};
use embassy_stm32::peripherals::{ETH_SMA, ETH1};
use embassy_stm32::rcc::mux::Clk48sel;
use embassy_stm32::rcc::{AHBPrescaler, APBPrescaler, Hse, HseMode};
use embassy_stm32::rng::Rng;
use embassy_stm32::time::Hertz;
use embassy_stm32::{Config, bind_interrupts, eth, peripherals, rng};
use embassy_time::Timer;
use embedded_io_async::Write;
use panic_probe as _;
use static_cell::{ConstStaticCell, StaticCell};

bind_interrupts!(struct Irqs {
    ETH1 => eth::InterruptHandler<ETH1>;
    RNG => rng::InterruptHandler<peripherals::RNG>;
});

type Device = Ethernet<'static, ETH1, GenericPhy<Sma<'static, ETH_SMA>>>;

#[embassy_executor::task]
async fn net_task(mut runner: embassy_net::Runner<'static>) -> ! {
    runner.run().await
}

#[embassy_executor::main]
async fn main(spawner: Spawner) -> ! {
    let mut config = Config::default();
    config.rcc.hse = Some(Hse {
        freq: Hertz(48_000_000),
        mode: HseMode::Oscillator,
    });
    config.rcc.ahb_pre = AHBPrescaler::Div1;
    config.rcc.apb1_pre = APBPrescaler::Div1;
    config.rcc.apb2_pre = APBPrescaler::Div1;
    config.rcc.apb3_pre = APBPrescaler::Div1;
    config.rcc.mux.clk48sel = Clk48sel::Hsidiv3;
    let p = embassy_stm32::init(config);
    info!("Hello World!");

    // Generate random seed.
    let mut rng = Rng::new(p.RNG, Irqs);
    let mut seed = [42; 8];
    rng.blocking_fill_bytes(&mut seed);
    let seed = u64::from_le_bytes(seed);

    let mac_addr = [0x00, 0x00, 0xDE, 0xAD, 0xBE, 0xEF];

    static PACKETS: StaticCell<PacketQueue<4, 4>> = StaticCell::new();
    let device = unwrap!(Ethernet::new(
        PACKETS.init(PacketQueue::<4, 4>::new()),
        p.ETH1,
        p.PA1,
        p.PD1,
        p.PC4,
        p.PC5,
        p.PG13,
        p.PG12,
        p.PG11,
        mac_addr,
        p.ETH_SMA,
        p.PE12,
        p.PC1,
        Irqs,
    ));

    // Init network stack
    static STACK: StaticCell<StackStorage> = StaticCell::new();
    // The ethernet DMA needs 8-byte aligned buffers, sized in multiples of 8.
    static POOL: ConstStaticCell<StaticPool<1520, 16, 8>> = ConstStaticCell::new(StaticPool::new());
    let (stack, runner) = embassy_net::Stack::new(STACK.init(StackStorage::new()), POOL.take(), seed);

    // Add the network interface to the stack.
    static DEVICE: StaticCell<Device> = StaticCell::new();
    let iface = unwrap!(stack.add_iface_borrowed(DEVICE.init(device)));
    unwrap!(iface.set_dhcpv4(Some(Default::default())));

    // Launch network task
    spawner.spawn(unwrap!(net_task(runner)));

    // Ensure DHCP configuration is up before trying connect
    iface.wait_config_up().await;

    info!("Network task initialized");

    // Then we can use it!
    let mut rx_buffer = [0; 1024];
    let mut tx_buffer = [0; 1024];

    loop {
        let mut socket = unwrap!(TcpSocket::new(stack, &mut rx_buffer, &mut tx_buffer));

        socket.set_timeout(Some(embassy_time::Duration::from_secs(10)));

        let remote_addr = (Ipv4Addr::new(10, 42, 0, 1), 8000);
        info!("connecting...");
        let r = socket.connect(remote_addr).await;
        if let Err(e) = r {
            info!("connect error: {:?}", e);
            Timer::after_secs(3).await;
            continue;
        }
        info!("connected!");
        loop {
            let r = socket.write_all(b"Hello\n").await;
            if let Err(e) = r {
                info!("write error: {:?}", e);
                break;
            }
            Timer::after_secs(1).await;
        }
    }
}
