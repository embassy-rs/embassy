//! Generic SMI Ethernet PHY

#[cfg(feature = "time")]
use core::pin::Pin;
use core::task::Context;
#[cfg(feature = "time")]
use core::task::Poll;

#[cfg(feature = "time")]
use embassy_time::{Duration, Timer};

use crate::eth::{
    Error, LinkDuplex, LinkMode, LinkSpeed, LinkStatus, PHY_RESET_TIMEOUT_US, Phy, StationManagement, wait_for,
};

#[allow(dead_code)]
mod phy_consts {
    pub const PHY_REG_BCR: u8 = 0x00;
    pub const PHY_REG_BSR: u8 = 0x01;
    pub const PHY_REG_ID1: u8 = 0x02;
    pub const PHY_REG_ID2: u8 = 0x03;
    pub const PHY_REG_ANTX: u8 = 0x04;
    pub const PHY_REG_ANRX: u8 = 0x05;
    pub const PHY_REG_ANEXP: u8 = 0x06;
    pub const PHY_REG_ANNPTX: u8 = 0x07;
    pub const PHY_REG_ANNPRX: u8 = 0x08;
    pub const PHY_REG_GBCR: u8 = 0x09; // 1000BASE-T Control
    pub const PHY_REG_CTL: u8 = 0x0D; // Ethernet PHY Register Control
    pub const PHY_REG_ADDAR: u8 = 0x0E; // Ethernet PHY Address or Data

    pub const PHY_REG_WUCSR: u16 = 0x8010;

    pub const PHY_REG_BCR_COLTEST: u16 = 1 << 7;
    pub const PHY_REG_BCR_FD: u16 = 1 << 8;
    pub const PHY_REG_BCR_ANRST: u16 = 1 << 9;
    pub const PHY_REG_BCR_ISOLATE: u16 = 1 << 10;
    pub const PHY_REG_BCR_POWERDN: u16 = 1 << 11;
    pub const PHY_REG_BCR_AN: u16 = 1 << 12;
    pub const PHY_REG_BCR_100M: u16 = 1 << 13;
    pub const PHY_REG_BCR_LOOPBACK: u16 = 1 << 14;
    pub const PHY_REG_BCR_RESET: u16 = 1 << 15;

    pub const PHY_REG_ANTX_100BTX_FD: u16 = 0b1 << 8;

    pub const PHY_REG_ANTX_TECH: u16 = 0b11111 << 5;

    pub const PHY_REG_BSR_JABBER: u16 = 1 << 1;
    pub const PHY_REG_BSR_UP: u16 = 1 << 2;
    pub const PHY_REG_BSR_FAULT: u16 = 1 << 4;
}
use self::phy_consts::*;

/// Generic SMI Ethernet PHY implementation
pub struct GenericPhy<SM: StationManagement> {
    phy_addr: u8,
    sm: SM,
    #[cfg(feature = "time")]
    poll_interval: Duration,
    #[cfg(feature = "time")]
    timer: Timer,
}

impl<SM: StationManagement> GenericPhy<SM> {
    /// Construct the PHY. It assumes the address `phy_addr` in the SMI communication
    ///
    /// # Panics
    /// `phy_addr` must be in range `0..32`
    pub fn new(sm: SM, phy_addr: u8) -> Self {
        assert!(phy_addr < 32);
        Self {
            phy_addr,
            sm,
            #[cfg(feature = "time")]
            poll_interval: Duration::from_millis(500),
            #[cfg(feature = "time")]
            timer: Timer::after_ticks(0),
        }
    }

    /// Construct the PHY. Try to probe all addresses from 0 to 31 during initialization
    ///
    /// Addresses whose PHY ID registers both read all-ones are skipped, because nothing drives
    /// the MDIO line there.
    ///
    /// Ethernet initialization returns [`Error::PhyNotFound`] if no address completes a PHY reset.
    pub fn new_auto(sm: SM) -> Self {
        Self {
            sm,
            phy_addr: 0xFF,
            #[cfg(feature = "time")]
            poll_interval: Duration::from_millis(500),
            #[cfg(feature = "time")]
            timer: Timer::after_ticks(0),
        }
    }
}

impl<SM: StationManagement> Phy for GenericPhy<SM> {
    fn phy_reset(&mut self) -> Result<(), Error> {
        // Detect SMI address
        if self.phy_addr == 0xFF {
            for addr in 0..32 {
                let id1 = self.sm.smi_read(addr, PHY_REG_ID1)?;
                let id2 = self.sm.smi_read(addr, PHY_REG_ID2)?;
                if (id1, id2) == (u16::MAX, u16::MAX) {
                    continue;
                }

                match self.reset_at(addr) {
                    Ok(()) => {
                        trace!("Found ETH PHY on address {}", addr);
                        self.phy_addr = addr;
                        return Ok(());
                    }
                    Err(Error::PhyResetTimeout) => {}
                    Err(error) => return Err(error),
                }
            }
            return Err(Error::PhyNotFound);
        }

        self.reset_at(self.phy_addr)
    }

    fn phy_init(&mut self) -> Result<(), Error> {
        // Clear WU CSR
        self.smi_write_ext(PHY_REG_WUCSR, 0)?;

        #[cfg(eth_v2a)]
        {
            // The v2a MAC is fixed at 100M full duplex; advertise only that.
            let antx = self.sm.smi_read(self.phy_addr, PHY_REG_ANTX)?;
            let antx = (antx & !PHY_REG_ANTX_TECH) | PHY_REG_ANTX_100BTX_FD;
            self.sm.smi_write(self.phy_addr, PHY_REG_ANTX, antx)?;
            self.sm.smi_write(self.phy_addr, PHY_REG_GBCR, 0)?;
        }
        self.sm
            .smi_write(self.phy_addr, PHY_REG_BCR, PHY_REG_BCR_AN | PHY_REG_BCR_ANRST)
    }

    fn poll_link(&mut self, cx: &mut Context) -> Option<LinkStatus> {
        #[cfg(not(feature = "time"))]
        cx.waker().wake_by_ref();

        #[cfg(feature = "time")]
        if matches!(Pin::new(&mut self.timer).poll(cx), Poll::Ready(())) {
            self.timer = Timer::after(self.poll_interval);

            let _ = Pin::new(&mut self.timer).poll(cx);
        } else {
            return None;
        }

        let Ok(bsr) = self.sm.smi_read(self.phy_addr, PHY_REG_BSR) else {
            return Some(LinkStatus::Down);
        };

        if bsr & PHY_REG_BSR_UP != 0 {
            // TODO: implement automatic link speed and duplex check
            Some(LinkStatus::Up(LinkMode {
                speed: LinkSpeed::Mbps100,
                duplex: LinkDuplex::Full,
            }))
        } else {
            Some(LinkStatus::Down)
        }
    }
}

impl<SM: StationManagement> GenericPhy<SM> {
    fn reset_at(&mut self, address: u8) -> Result<(), Error> {
        self.sm.smi_write(address, PHY_REG_BCR, PHY_REG_BCR_RESET)?;
        let mut read_error = None;
        let finished = wait_for(
            || match self.sm.smi_read(address, PHY_REG_BCR) {
                Ok(bcr) => bcr & PHY_REG_BCR_RESET == 0,
                Err(error) => {
                    read_error = Some(error);
                    true
                }
            },
            PHY_RESET_TIMEOUT_US,
        );
        match read_error {
            Some(error) => Err(error),
            None if finished => Ok(()),
            None => Err(Error::PhyResetTimeout),
        }
    }
}

/// Public functions for the PHY
impl<SM: StationManagement> GenericPhy<SM> {
    /// Set the SMI polling interval.
    #[cfg(feature = "time")]
    pub fn set_poll_interval(&mut self, poll_interval: Duration) {
        self.poll_interval = poll_interval
    }

    // Writes a value to an extended PHY register in MMD address space
    fn smi_write_ext(&mut self, reg_addr: u16, reg_data: u16) -> Result<(), Error> {
        self.sm.smi_write(self.phy_addr, PHY_REG_CTL, 0x0003)?; // set address
        self.sm.smi_write(self.phy_addr, PHY_REG_ADDAR, reg_addr)?;
        self.sm.smi_write(self.phy_addr, PHY_REG_CTL, 0x4003)?; // set data
        self.sm.smi_write(self.phy_addr, PHY_REG_ADDAR, reg_data)
    }

    /// Access the underlying station management.
    pub fn station_management(&mut self) -> &mut SM {
        &mut self.sm
    }
}
