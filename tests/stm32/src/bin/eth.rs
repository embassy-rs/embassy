// required-features: eth
#![no_std]
#![no_main]

#[path = "../common.rs"]
mod common;
use common::*;
use embassy_executor::Spawner;
use embassy_net::{StackStorage, StaticPool};
use embassy_stm32::eth::{Ethernet, GenericPhy, PacketQueue, Sma};
use embassy_stm32::peripherals::{ETH, ETH_SMA};
#[cfg(feature = "stop")]
use embassy_stm32::rcc::{PowerMode, WakeGuard};
use embassy_stm32::rng::Rng;
use embassy_stm32::{bind_interrupts, eth, peripherals, rng};
use static_cell::{ConstStaticCell, StaticCell};

teleprobe_meta::timeout!(120);

#[cfg(not(any(
    feature = "stm32h563zi",
    feature = "stm32h5f5j-dk",
    feature = "stm32f767zi",
    feature = "stm32f207zg",
    feature = "stm32h723zg"
)))]
bind_interrupts!(struct Irqs {
    ETH => eth::InterruptHandler<ETH>;
    HASH_RNG => rng::InterruptHandler<peripherals::RNG>;
});
#[cfg(any(
    feature = "stm32h563zi",
    feature = "stm32h5f5j-dk",
    feature = "stm32f767zi",
    feature = "stm32f207zg",
    feature = "stm32h723zg"
))]
bind_interrupts!(struct Irqs {
    ETH => eth::InterruptHandler<ETH>;
    RNG => rng::InterruptHandler<peripherals::RNG>;
});

type Device = Ethernet<'static, ETH, GenericPhy<Sma<'static, ETH_SMA>>>;

#[embassy_executor::task]
async fn net_task(mut runner: embassy_net::Runner<'static>) -> ! {
    runner.run().await
}

#[embassy_executor::main(executor = "common::Executor", entry = "cortex_m_rt::entry")]
async fn main(spawner: Spawner) {
    let p = init();
    info!("Hello World!");

    // Generate random seed.
    let mut rng = Rng::new(p.RNG, Irqs);
    let mut seed = [0; 8];
    rng.blocking_fill_bytes(&mut seed);
    let seed = u64::from_le_bytes(seed);

    // Ensure different boards get different MAC
    // so running tests concurrently doesn't break (they're all in the same LAN)
    #[cfg(feature = "stm32f429zi")]
    let n = 1;
    #[cfg(feature = "stm32h755zi")]
    let n = 2;
    #[cfg(feature = "stm32h563zi")]
    let n = 3;
    #[cfg(feature = "stm32f767zi")]
    let n = 4;
    #[cfg(feature = "stm32f207zg")]
    let n = 5;
    #[cfg(feature = "stm32h753zi")]
    let n = 6;
    #[cfg(feature = "stm32h723zg")]
    let n = 7;
    #[cfg(feature = "stm32h5f5j-dk")]
    let n = 8;

    let mac_addr = [0x00, n, 0xDE, 0xAD, 0xBE, 0xEF];

    // F2 runs out of RAM
    #[cfg(feature = "stm32f207zg")]
    const PACKET_QUEUE_SIZE: usize = 2;
    #[cfg(not(feature = "stm32f207zg"))]
    const PACKET_QUEUE_SIZE: usize = 4;

    static PACKETS: StaticCell<PacketQueue<PACKET_QUEUE_SIZE, PACKET_QUEUE_SIZE>> = StaticCell::new();

    #[cfg(not(feature = "stm32h5f5j-dk"))]
    let device = unwrap!(Ethernet::new(
        PACKETS.init(PacketQueue::<PACKET_QUEUE_SIZE, PACKET_QUEUE_SIZE>::new()),
        p.ETH,
        p.PA1,
        p.PA7,
        p.PC4,
        p.PC5,
        p.PG13,
        #[cfg(not(feature = "stm32h563zi"))]
        p.PB13,
        #[cfg(feature = "stm32h563zi")]
        p.PB15,
        p.PG11,
        mac_addr,
        p.ETH_SMA,
        p.PA2,
        p.PC1,
        Irqs,
    ));
    #[cfg(feature = "stm32h5f5j-dk")]
    let device = unwrap!(Ethernet::new(
        PACKETS.init(PacketQueue::<PACKET_QUEUE_SIZE, PACKET_QUEUE_SIZE>::new()),
        p.ETH,
        p.PA1,
        p.PD1,
        p.PC4,
        p.PE5,
        p.PB12,
        p.PG12,
        p.PB11,
        mac_addr,
        p.ETH_SMA,
        p.PJ6,
        p.PJ7,
        Irqs,
    ));

    // Init network stack
    static STACK: StaticCell<StackStorage> = StaticCell::new();
    // F2 runs out of RAM
    #[cfg(feature = "stm32f207zg")]
    const POOL_COUNT: usize = 4;
    #[cfg(not(feature = "stm32f207zg"))]
    const POOL_COUNT: usize = 16;
    // The ethernet DMA needs 8-byte aligned buffers, sized in multiples of 8.
    static POOL: ConstStaticCell<StaticPool<1520, POOL_COUNT, 8>> = ConstStaticCell::new(StaticPool::new());
    let (stack, runner) = embassy_net::Stack::new(STACK.init(StackStorage::new()), POOL.take(), seed);

    // Add the ethernet interface to the stack.
    static ETH: StaticCell<Device> = StaticCell::new();
    let eth = unwrap!(stack.add_iface_borrowed(ETH.init(device)));

    // Get an address over DHCP.
    unwrap!(eth.set_dhcpv4(Some(Default::default())));
    //eth.add_ip_addr(IpCidr::new(Ipv4Addr::new(10, 42, 0, 61).into(), 24)).unwrap();
    //stack.routes().add_default_ipv4_route(Ipv4Addr::new(10, 42, 0, 1), eth.handle()).unwrap();

    #[cfg(feature = "stop")]
    let _guard = WakeGuard::new(PowerMode::Sleep);

    // Launch network task
    spawner.spawn(unwrap!(net_task(runner)));

    perf_client::run(
        eth,
        perf_client::Expected {
            down_kbps: 1000,
            up_kbps: 1000,
            #[cfg(not(feature = "stm32h755zi"))]
            updown_kbps: 1000,
            #[cfg(feature = "stm32h755zi")]
            updown_kbps: 500,
        },
    )
    .await;

    info!("Test OK");
    cortex_m::asm::bkpt();
}
