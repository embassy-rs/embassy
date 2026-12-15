//! UAC2 microphone at full speed with two channels, each fed a different sinusoid, and no Feature Unit.
//!
//! Channel 1 = 440 Hz, channel 2 = 1000 Hz, 24-bit, at 44.1, 48 or 96 kHz.
//! Minimal config: no Feature Unit, three advertised sample rates.
//!
//! Board: WeAct STM32H723VGT6 core board (25 MHz crystal). USB on the
//! OTG_HS peripheral running full speed via its internal FS PHY (PA11/PA12).
//!
//! On Linux:
//! ```text
//! arecord -l                                # find the card number, e.g. 2
//! arecord -D hw:2,0 -f S24_3LE -r 44100 -c 2 test441.wav
//! arecord -D hw:2,0 -f S24_3LE -r 48000 -c 2 test48.wav
//! arecord -D hw:2,0 -f S24_3LE -r 96000 -c 2 test96.wav
//! # Spectra in Audacity: 440 Hz on ch1, 1000 Hz on ch2, in ALL three files.
//! # At 44.1 kHz, check the line frequencies PRECISELY: 44.000 kHz effective
//! # (dropped remainders) would read as ~439.6 / 999 Hz.
//! # The 44.1k stream alternates 44- and 45-frame packets (264/270 bytes):
//! # that's the fractional pacer and implicit feedback working.
//! ```

#![no_std]
#![no_main]

use defmt::*;
use defmt_rtt as _;

use embassy_executor::Spawner;

use embassy_stm32::peripherals::USB_OTG_HS;
use embassy_stm32::time::Hertz;
use embassy_stm32::usb::{ Driver, InterruptHandler };
use embassy_stm32::bind_interrupts;

use embassy_usb::class::uac::device::SampleWidth;
use embassy_usb::class::uac::device::uac2::microphone::{self, Channels, Microphone, State};
use embassy_usb::driver::{Endpoint as _, EndpointIn as _};
use embassy_usb::{Builder, UsbDeviceSpeed};

use embassy_futures::join::join;

use panic_probe as _;

const RATES: [u32; 3] = [44_100, 48_000, 96_000];
const MAX_RATE_HZ: u32 = 96_000;
const WIDTH: SampleWidth = SampleWidth::Width3Byte;
const CHANNELS: u8 = 2;
const FRAME_LEN: usize = WIDTH as usize * CHANNELS as usize;
const SPEED: UsbDeviceSpeed = UsbDeviceSpeed::Full;
const PACKET_RATE: u32 = microphone::packet_rate_hz(SPEED);
const MAX_PACKET: usize = microphone::max_packet_size(SPEED, MAX_RATE_HZ, WIDTH, CHANNELS as usize);

// Tone Generation constants
const LUT_BITS: u32 = 8;
const LUT_SIZE: usize = 1 << LUT_BITS;
const AMPLITUDE: f32 = 4_194_304.0; // -6 dBFS for 24-bit samples
const TONE_A_HZ: u32 = 440;
const TONE_B_HZ: u32 = 1000;

bind_interrupts!(struct Irqs {
    OTG_HS => InterruptHandler<USB_OTG_HS>; // VERIFY: interrupt + peripheral names for H723
});

#[cortex_m_rt::exception]
unsafe fn HardFault(frame: &cortex_m_rt::ExceptionFrame) -> ! {
    defmt::error!(
        "HardFault pc={=u32:#x} cfsr={=u32:#x} hfsr={=u32:#x} bfar={=u32:#x}",
        frame.pc() as u32,
        core::ptr::read_volatile(0xE000_ED28 as *const u32),
        core::ptr::read_volatile(0xE000_ED2C as *const u32),
        core::ptr::read_volatile(0xE000_ED38 as *const u32),
    );
    loop {}
}

#[embassy_executor::main]
async fn main(_spawner: Spawner){
    info!("UAC2 Microphone, full speed, 2 channels");

    // Board initialization
    use embassy_stm32::rcc::{mux, AHBPrescaler, APBPrescaler, Hse, HseMode, Pll, PllDiv, PllMul, PllPreDiv, PllSource, Sysclk, VoltageScale};
        let mut config = embassy_stm32::Config::default();
        config.rcc.hse = Some(Hse {
            freq: Hertz::mhz(25),
            mode: HseMode::Oscillator,
        });
    
    // System and USB clock
    // 25 MHz / 5 = 5 MHz; * 96 = 480 MHz
    // sys  = 480 / 2  = 240 MHz
    // usb  = 480 / 10 = 48 MHz kernel clock
    config.rcc.pll1 = Some(Pll {
        source: PllSource::Hse,
        prediv: PllPreDiv::Div5,
        mul: PllMul::Mul96,
        fracn: Some(0),
        divp: Some(PllDiv::Div2),
        divq: Some(PllDiv::Div10),
        divr: None,
    });

    config.rcc.sys = Sysclk::Pll1P;
    config.rcc.ahb_pre = AHBPrescaler::Div2;
    config.rcc.apb1_pre = APBPrescaler::Div2;
    config.rcc.apb2_pre = APBPrescaler::Div2;
    config.rcc.voltage_scale = VoltageScale::Scale0;
    config.rcc.mux.usbsel = mux::Usbsel::Pll1Q;

    let p = embassy_stm32::init(config);
    
    // USB Driver initialization
    let mut ep_out_buffer = [0u8; 256]; // OUT-endpoint pool (EP0 = 64 bytes lives here)

    let mut drv_config = embassy_stm32::usb::Config::default();
    drv_config.vbus_detection = false;                   // WeAct boards don't wire VBUS sense

    let driver = Driver::new_fs(
        p.USB_OTG_HS,
        p.PA12,
        p.PA11,
        Irqs,
        &mut ep_out_buffer,
        drv_config);
    
    // Protocol initialization
    let mut usb_config = embassy_usb::Config::new(0x1fa7, 0xb00b); // No idea what I am allowed to put here so I am using some funny things, I am sure they won't be taken.
    usb_config.manufacturer = Some("Embassy");
    usb_config.product = Some("UAC2 Microphone");
    usb_config.max_power = 100;
    usb_config.max_packet_size_0 = 64;
    usb_config.max_speed = SPEED;

    // Configuration Descriptor (over sized) buffer
    let mut config_descriptor_buf = [0;512];
    // Binary Object Store buffer
    let mut bos_descriptor_buf = [0;256];
    // Control Packet buffer
    let mut control_buf = [0;64];
    
    // 0 Feature Units
    let mut state = State::<0>::new();
    
    info!("builder");
    let mut builder = Builder::new(
        driver,
        usb_config,
        &mut config_descriptor_buf,
        &mut bos_descriptor_buf,
        &mut [], // UAC2 matches usbaudio2.sys by class codes, so ok for compatible windows version (past April 2017, windows 10 1703 and above).
        &mut control_buf);
    
    info!("mic config");
    // USB Audio Device initialization
    let mic_config = microphone::Config::<0>::new(
        &RATES,
        WIDTH,
        Channels::Numbered(CHANNELS));
    
    info!("Create mic");
    let Microphone {
        mut line_in,
        control_monitor,
    } = Microphone::new(&mut builder, &mut state, mic_config);

    info!("usb");
    let mut usb = builder.build();
    
    // Sine table
    info!("sine lut");
    let mut sine_lut = [0i32; LUT_SIZE];
    for (i, e) in sine_lut.iter_mut().enumerate(){
        let t = i as f32 /LUT_SIZE as f32 * core::f32::consts::TAU;
        *e = (libm::sinf(t) * AMPLITUDE) as i32;
    }

    // Streaming task: phase accumulators -> packets
    info!("mic fut");
    let mic_fut = async move{
        let mut packet = [0u8; MAX_PACKET];
        loop{
            line_in.wait_enabled().await;
            info!("line in: streaming");
            // Audio framesper USB fram: rate/1000, the remainder carried.
            // Integer for multiple of 1000 (48 and 96 kHz); 
            // 44.1 kHz alternates between 44 and 45 frames packets
            let mut accumulator: u32 = 0;
            let mut phase_a: u32 = 0;
            let mut phase_b: u32 = 0;

            loop{
                let rate = control_monitor.sample_rate_hz();

                // Phase stes for the current rate: freq * 2^32/rate
                // Two divisions per packet (once per ms)
                let step_a = (((TONE_A_HZ as u64) << 32) / rate as u64) as u32;
                let step_b = (((TONE_B_HZ as u64) << 32) / rate as u64) as u32;

                accumulator = accumulator.wrapping_add(rate);
                let frames = (accumulator / PACKET_RATE) as usize;
                accumulator %= PACKET_RATE;

                let mut i = 0;
                for _ in 0..frames {
                    phase_a = phase_a.wrapping_add(step_a);
                    phase_b = phase_b.wrapping_add(step_b);
                    for (ph, off) in [(phase_a, 0usize), (phase_b, 3usize)]{
                        let s = sine_lut[(ph >> (32 - LUT_BITS)) as usize];
                        packet[i + off] = s as u8;
                        packet[i + off + 1] = (s >> 8) as u8;
                        packet[i + off + 2] = (s >> 16) as u8;
                    }
                    i += FRAME_LEN;
                }

                if line_in.write_transfer(&packet[..i], false).await.is_err(){
                    break;
                }
            }
            info!("line in stopped");
        }
    };

    join(usb.run(), mic_fut).await;
}