#![no_std]
#![no_main]

use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_mcxa as hal;
use hal::bind_interrupts;
use hal::config::Config;
use hal::peripherals::TRNG0;
use hal::trng::{InterruptHandler, Trng};
use panic_probe as _;
use rand_core::Rng;
use rand_core::block::Generator;

bind_interrupts!(
    struct Irqs {
        TRNG0 => InterruptHandler<TRNG0>;
    }
);

#[embassy_executor::main(executor = "embassy_mcxa::executor::Executor", entry = "cortex_m_rt::entry")]
async fn main(_spawner: Spawner) {
    let config = Config::default();
    let mut p = hal::init(config);

    defmt::info!("TRNG example");

    let mut trng = Trng::new_blocking(p.TRNG0.reborrow(), Default::default());

    defmt::info!("========== BLOCKING ==========");

    defmt::info!("Generate 10 u32");
    for _ in 0..10 {
        let rand = trng.blocking_next_u32();
        defmt::info!("{}", rand);
    }

    defmt::info!("Generate 10 u64");
    for _ in 0..10 {
        let rand = trng.blocking_next_u64();
        defmt::info!("{}", rand);
    }

    let mut buf = [0_u8; 256];

    defmt::info!("Generate 10 256-byte buffers");
    for _ in 0..10 {
        trng.blocking_fill_bytes(&mut buf);
        defmt::info!("{:02x}", buf);
    }

    defmt::info!("Rng");

    for _ in 0..10 {
        defmt::info!("u32: {}", trng.next_u32());
        defmt::info!("u64: {}", trng.next_u64());
    }

    defmt::info!("Generate full block");

    let mut block = [0_u32; 8];
    trng.generate(&mut block);
    defmt::info!("Block: {}", block);

    drop(trng);

    defmt::info!("========== ASYNC ==========");

    let mut trng = Trng::new_async(p.TRNG0.reborrow(), Irqs, Default::default());

    defmt::info!("Generate 10 u32");
    for _ in 0..10 {
        let rand = trng.async_next_u32().await.unwrap();
        defmt::info!("{}", rand);
    }

    defmt::info!("Generate 10 u64");
    for _ in 0..10 {
        let rand = trng.async_next_u64().await.unwrap();
        defmt::info!("{}", rand);
    }

    let mut buf = [0_u8; 256];

    defmt::info!("Generate 10 256-byte buffers");
    for _ in 0..10 {
        trng.async_fill_bytes(&mut buf).await.unwrap();
        defmt::info!("{:02x}", buf);
    }

    defmt::info!("Rng");

    for _ in 0..10 {
        defmt::info!("u32: {}", trng.next_u32());
        defmt::info!("u64: {}", trng.next_u64());
    }

    defmt::info!("Generate full block");

    let mut block = [0_u32; 8];
    trng.async_next_block(&mut block).await.unwrap();
    defmt::info!("Block: {}", block);
}
