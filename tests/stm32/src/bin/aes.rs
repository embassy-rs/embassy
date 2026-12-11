// required-features: aes-driver
#![no_std]
#![no_main]

//! The AES peripheral through its own API: operations split over calls and
//! interleaved on one driver, against the same operations in one call and, for
//! GCM, against a software implementation. Between calls the chip may enter
//! Stop, where some chips power the peripheral down.

#[path = "../common.rs"]
mod common;

#[cfg(not(feature = "stm32l4a6zg"))]
use aes_gcm::Aes128Gcm;
#[cfg(not(feature = "stm32l4a6zg"))]
use aes_gcm::aead::{AeadInOut, KeyInit};
#[cfg(not(feature = "stm32l4a6zg"))]
use aes_gcm::aes::cipher::InOutBuf;
use common::*;
use embassy_executor::Spawner;
use embassy_stm32::aes::{Aes, AesCbc, AesCtr, Direction};
#[cfg(not(feature = "stm32l4a6zg"))]
use embassy_stm32::aes::{AesCcm, AesGcm};
use embassy_time::Timer;

#[cfg(any(
    feature = "stm32u5a5zj",
    feature = "stm32u585ai",
    feature = "stm32wba52cg",
    feature = "stm32wba65ri"
))]
embassy_stm32::bind_interrupts!(struct Irqs {
    AES => embassy_stm32::aes::InterruptHandler<embassy_stm32::peripherals::AES>;
});

const LEN: usize = 100;

/// Lets the chip sleep, possibly in Stop, between two calls of an operation.
async fn pause() {
    Timer::after_millis(20).await;
}

#[embassy_executor::main(executor = "common::Executor", entry = "cortex_m_rt::entry")]
async fn main(_spawner: Spawner) {
    let p: embassy_stm32::Peripherals = init();

    #[cfg(any(
        feature = "stm32u5a5zj",
        feature = "stm32u585ai",
        feature = "stm32wba52cg",
        feature = "stm32wba65ri"
    ))]
    let mut aes = Aes::new_blocking(p.AES, Irqs);
    #[cfg(feature = "stm32wb55rg")]
    let mut aes = Aes::new_blocking(p.AES1);
    #[cfg(any(feature = "stm32l4a6zg", feature = "stm32wl55jc", feature = "stm32u083rc"))]
    let mut aes = Aes::new_blocking(p.AES);

    let key = [
        0x2b, 0x7e, 0x15, 0x16, 0x28, 0xae, 0xd2, 0xa6, 0xab, 0xf7, 0x15, 0x88, 0x09, 0xcf, 0x4f, 0x3c,
    ];
    let iv = [
        0xf0, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa, 0xfb, 0xfc, 0xfd, 0xfe, 0xff,
    ];
    let mut data = [0u8; LEN];
    for (i, b) in data.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(7).wrapping_add(3);
    }

    // CBC and CTR, each in one call.
    let cbc = AesCbc::new(&key, &iv);
    let ctr = AesCtr::new(&key, &iv);
    let mut cbc_ref = [0u8; 96];
    let mut ctx = aes.start(&cbc, Direction::Encrypt);
    aes.payload_blocking(&mut ctx, &data[..96], &mut cbc_ref, true).unwrap();
    aes.finish_blocking(ctx).unwrap();
    let mut ctr_ref = [0u8; LEN];
    let mut ctx = aes.start(&ctr, Direction::Encrypt);
    aes.payload_blocking(&mut ctx, &data, &mut ctr_ref, true).unwrap();
    aes.finish_blocking(ctx).unwrap();

    // CBC encryption, CBC decryption (which derives the decryption key on
    // every resume) and CTR, a block per call, interleaved.
    let mut cbc_enc = [0u8; 96];
    let mut cbc_dec = [0u8; 96];
    let mut ctr_out = [0u8; LEN];
    let mut enc = aes.start(&cbc, Direction::Encrypt);
    let mut dec = aes.start(&cbc, Direction::Decrypt);
    let mut ks = aes.start(&ctr, Direction::Encrypt);
    for i in 0..7 {
        let r = i * 16..(i * 16 + 16).min(LEN);
        if i < 6 {
            aes.payload_blocking(&mut enc, &data[r.clone()], &mut cbc_enc[r.clone()], i == 5)
                .unwrap();
            pause().await;
            aes.payload_blocking(&mut dec, &cbc_ref[r.clone()], &mut cbc_dec[r.clone()], i == 5)
                .unwrap();
            pause().await;
        }
        aes.payload_blocking(&mut ks, &data[r.clone()], &mut ctr_out[r], i == 6)
            .unwrap();
        pause().await;
    }
    aes.finish_blocking(enc).unwrap();
    aes.finish_blocking(dec).unwrap();
    aes.finish_blocking(ks).unwrap();
    defmt::assert!(cbc_enc == cbc_ref, "interleaved CBC encryption differs");
    defmt::assert!(cbc_dec == data[..96], "interleaved CBC decryption differs");
    defmt::assert!(ctr_out == ctr_ref, "interleaved CTR differs");
    info!("CBC/CTR interleaved OK");

    #[cfg(not(feature = "stm32l4a6zg"))]
    {
        let nonce: [u8; 12] = iv[..12].try_into().unwrap();
        let mut aad = [0u8; 37];
        for (i, b) in aad.iter_mut().enumerate() {
            *b = i as u8 ^ 0x5a;
        }

        // GCM in software.
        let mut gcm_ref = data;
        let gcm_ref_tag = Aes128Gcm::new(&key.into())
            .encrypt_inout_detached(&nonce.into(), &aad, InOutBuf::from(&mut gcm_ref[..]))
            .unwrap();
        let gcm_ref_tag: [u8; 16] = gcm_ref_tag.into();

        // CCM in one call.
        let ccm_nonce: [u8; 13] = iv[..13].try_into().unwrap();
        let ccm = AesCcm::<16, 13, 16>::new(&key, &ccm_nonce, aad.len(), LEN);
        let mut ccm_ref = [0u8; LEN];
        let mut ctx = aes.start(&ccm, Direction::Encrypt);
        aes.aad_blocking(&mut ctx, &aad, true).unwrap();
        aes.payload_blocking(&mut ctx, &data, &mut ccm_ref, true).unwrap();
        let ccm_ref_tag = aes.finish_blocking(ctx).unwrap().unwrap();

        // GCM encryption, GCM decryption and CCM encryption: the associated
        // data in 5-byte pieces, then the payload a block per call, interleaved.
        let gcm = AesGcm::new(&key, &nonce);
        let mut gcm_enc = [0u8; LEN];
        let mut gcm_dec = [0u8; LEN];
        let mut ccm_out = [0u8; LEN];
        let mut enc = aes.start(&gcm, Direction::Encrypt);
        let mut dec = aes.start(&gcm, Direction::Decrypt);
        let mut mac = aes.start(&ccm, Direction::Encrypt);
        for piece in aad.chunks(5) {
            aes.aad_blocking(&mut enc, piece, false).unwrap();
            aes.aad_blocking(&mut dec, piece, false).unwrap();
            pause().await;
            aes.aad_blocking(&mut mac, piece, false).unwrap();
        }
        aes.aad_blocking(&mut enc, &[], true).unwrap();
        aes.aad_blocking(&mut dec, &[], true).unwrap();
        aes.aad_blocking(&mut mac, &[], true).unwrap();
        for i in 0..7 {
            let r = i * 16..(i * 16 + 16).min(LEN);
            let last = i == 6;
            aes.payload_blocking(&mut enc, &data[r.clone()], &mut gcm_enc[r.clone()], last)
                .unwrap();
            pause().await;
            aes.payload_blocking(&mut dec, &gcm_ref[r.clone()], &mut gcm_dec[r.clone()], last)
                .unwrap();
            pause().await;
            aes.payload_blocking(&mut mac, &data[r.clone()], &mut ccm_out[r], last)
                .unwrap();
            pause().await;
        }
        let enc_tag = aes.finish_blocking(enc).unwrap().unwrap();
        let dec_tag = aes.finish_blocking(dec).unwrap().unwrap();
        let mac_tag = aes.finish_blocking(mac).unwrap().unwrap();
        defmt::assert!(gcm_enc == gcm_ref, "interleaved GCM encryption differs");
        defmt::assert!(enc_tag == gcm_ref_tag, "interleaved GCM encryption tag differs");
        defmt::assert!(gcm_dec == data, "interleaved GCM decryption differs");
        defmt::assert!(dec_tag == gcm_ref_tag, "interleaved GCM decryption tag differs");
        defmt::assert!(ccm_out == ccm_ref, "interleaved CCM differs");
        defmt::assert!(mac_tag == ccm_ref_tag, "interleaved CCM tag differs");
        info!("GCM/CCM interleaved OK");
    }

    info!("Test OK");
    cortex_m::asm::bkpt();
}
