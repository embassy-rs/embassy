use core::cmp;
use core::future::poll_fn;
use core::mem::DropGuard;
use core::task::Poll;

use config::{Address, OA2, OwnAddresses};
use embassy_embedded_hal::SetConfig;
use embassy_futures::select::{Either, select};
use embedded_hal_1::i2c::Operation;
use mode::{Master, MultiMaster};
use stm32_metapac::i2c::regs::Isr;
use stm32_metapac::i2c::vals::{Addmode, Oamsk};

use super::*;
use crate::atomic::{AtomicModify, InterruptRegister};
use crate::pac::i2c;
use crate::rcc::{PowerMode, WakeGuard};
use crate::wait::try_until_timeout;

/// Bytes a slave transmits when it is read but has nothing to send.
///
/// I2C has no encoding for "nothing to send": once a slave ACKs an address with R=1 it is the
/// transmitter and must drive the MSB of a data byte at the next SCL low. `0xFF` leaves SDA
/// released for every bit, which is both what an idle bus reads as and what lets the master
/// generate its STOP or repeated START at any point — driving a `0` bit would hold SDA low and
/// prevent the master from forming a STOP at all.
///
/// A master that reads past this length under-runs the slave, which also releases SDA, so the
/// wire keeps reading `0xFF`. The length only bounds how much is queued, not what is seen.
const SLAVE_READ_FILLER: [u8; 16] = [0xFF; 16];

impl From<AddrMask> for Oamsk {
    fn from(value: AddrMask) -> Self {
        match value {
            AddrMask::NOMASK => Oamsk::NoMask,
            AddrMask::MASK1 => Oamsk::Mask1,
            AddrMask::MASK2 => Oamsk::Mask2,
            AddrMask::MASK3 => Oamsk::Mask3,
            AddrMask::MASK4 => Oamsk::Mask4,
            AddrMask::MASK5 => Oamsk::Mask5,
            AddrMask::MASK6 => Oamsk::Mask6,
            AddrMask::MASK7 => Oamsk::Mask7,
        }
    }
}

impl Address {
    pub(super) fn add_mode(&self) -> stm32_metapac::i2c::vals::Addmode {
        match self {
            Address::SevenBit(_) => stm32_metapac::i2c::vals::Addmode::Bit7,
            Address::TenBit(_) => stm32_metapac::i2c::vals::Addmode::Bit10,
        }
    }
}

enum ReceiveResult {
    DataAvailable,
    StopReceived,
    NewStart,
}

fn debug_print_interrupts(isr: stm32_metapac::i2c::regs::Isr) {
    if isr.tcr() {
        trace!("interrupt: tcr");
    }
    if isr.tc() {
        trace!("interrupt: tc");
    }
    if isr.addr() {
        trace!("interrupt: addr");
    }
    if isr.stopf() {
        trace!("interrupt: stopf");
    }
    if isr.nackf() {
        trace!("interrupt: nackf");
    }
    if isr.berr() {
        trace!("interrupt: berr");
    }
    if isr.arlo() {
        trace!("interrupt: arlo");
    }
    if isr.ovr() {
        trace!("interrupt: ovr");
    }
}

pub(crate) unsafe fn on_interrupt<T: Instance>() {
    let regs = T::info().regs;
    let isr = regs.isr().read();
    let cr1 = regs.cr1().read();

    // TXIS and RXNE are set all the time, so they only count while a transfer without DMA has
    // armed TXIE / RXIE to be woken by them.
    if isr.tcr()
        || isr.tc()
        || isr.addr()
        || isr.stopf()
        || isr.nackf()
        || isr.berr()
        || isr.arlo()
        || isr.ovr()
        || (isr.txis() && cr1.txie())
        || (isr.rxne() && cr1.rxie())
    {
        debug_print_interrupts(isr);

        T::state().waker.wake();
    }

    critical_section::with(|_| {
        regs.cr1().modify(|w| {
            w.set_addrie(false);
            w.set_stopie(false);
            // The flag can only be cleared by writing to nbytes, we won't do that here
            w.set_tcie(false);
            // Error flags are to be read in the routines, so we also don't clear them here
            w.set_nackie(false);
            w.set_errie(false);
            // Cleared by loading TXDR / reading RXDR, which the routines do
            w.set_txie(false);
            w.set_rxie(false);

            // WUPEN keep triggering ADDR interrupt, it seems to override ADDRIE
            #[cfg(feature = "low-power")]
            w.set_wupen(false);
        });
    });
}

impl<'d, M: Mode, IM: MasterMode> I2c<'d, M, IM> {
    #[inline]
    fn to_reload(reload: bool) -> i2c::vals::Reload {
        if reload {
            i2c::vals::Reload::NotCompleted
        } else {
            i2c::vals::Reload::Completed
        }
    }

    /// Calculate total bytes in a group of operations
    #[inline]
    fn total_operation_bytes<O: TransactionOp>(operations: &[O]) -> usize {
        operations.iter().map(|op| op.len()).sum()
    }

    pub(crate) fn init(&mut self, config: Config) {
        self.info.regs.cr1().modify(|reg| {
            reg.set_pe(false);
            reg.set_anfoff(false);
        });

        let timings = Timings::new(self.kernel_clock, config.frequency);

        self.info.regs.timingr().write(|reg| {
            reg.set_presc(timings.prescale);
            reg.set_scll(timings.scll);
            reg.set_sclh(timings.sclh);
            reg.set_sdadel(timings.sdadel);
            reg.set_scldel(timings.scldel);
        });

        self.info.regs.cr1().modify(|reg| {
            reg.set_pe(true);
        });
    }

    fn master_stop(&mut self) {
        self.info.regs.cr2().write(|w| w.set_stop(true));
    }

    /// Aborts the transfer of a blocking call that returned [`Error::Timeout`], leaving the
    /// peripheral idle.
    ///
    /// The timeout abandons the transfer halfway: its START (and STOP, if one was requested) can
    /// still be pending in CR2, the peripheral can still wait for TXDR/RXDR, and NACKF/STOPF
    /// arrive once the target lets go of SCL. The next transfer would run into all of that: it
    /// returns the old transfer's NACK after starting its own transfer, which then runs with
    /// nobody serving it, and the peripheral stays stuck until PE is toggled. So toggle PE now,
    /// as `error_occurred` does for BERR and ARLO.
    fn abort_on_timeout<R>(&self, result: Result<R, Error>) -> Result<R, Error> {
        if matches!(result, Err(Error::Timeout)) {
            trace!("Timeout, resetting the peripheral.");
            self.soft_reset();
        }
        result
    }

    /// Resets the I2C peripheral state machine while preserving configuration.
    ///
    /// This can be used to recover from a spurious start condition that leaves the BUSY flag set
    /// as well as recovering from other error conditions.
    ///
    /// Toggle PE off/on to reset the I2C peripheral state machine.
    /// TIMINGR and other config registers are preserved across this.
    pub fn soft_reset(&self) {
        self.info.regs.cr1().modify(|w| w.set_pe(false));
        // PE needs a few APB cycles to actually clear
        while self.info.regs.cr1().read().pe() {}
        self.info.regs.cr1().modify(|w| w.set_pe(true));
    }

    /// Wait for the START bit to be cleared by hardware, i.e. for any previous
    /// address sequence to end automatically. This could be up to 50% of a bus
    /// cycle (ie. up to 0.5/freq).
    fn wait_start_cleared(info: &'static Info, timeout: Timeout) -> Result<(), Error> {
        while info.regs.cr2().read().start() {
            timeout.check()?;
        }
        Ok(())
    }

    /// Program the CR2 register for the start of a master transfer.
    ///
    /// The START bit can be set even if the bus is BUSY or I2C is in slave mode.
    fn start_transfer(
        info: &'static Info,
        address: Address,
        length: usize,
        stop: Stop,
        reload: bool,
        dir: i2c::vals::Dir,
    ) {
        info.regs.cr2().modify(|w| {
            w.set_sadd(address.sadd());
            w.set_add10(address.add_mode());
            w.set_dir(dir);
            w.set_nbytes(length as u8);
            w.set_start(true);
            w.set_autoend(stop.autoend());
            w.set_reload(Self::to_reload(reload));
        });
    }

    fn master_read(
        info: &'static Info,
        address: Address,
        length: usize,
        stop: Stop,
        reload: bool,
        restart: bool,
        timeout: Timeout,
    ) -> Result<(), Error> {
        assert!(length < 256);

        if !restart {
            Self::wait_start_cleared(info, timeout)?;
        }

        // Set START and prepare to receive bytes into `buffer`.
        Self::start_transfer(info, address, length, stop, reload, i2c::vals::Dir::Read);

        Ok(())
    }

    fn master_write(
        info: &'static Info,
        address: Address,
        length: usize,
        stop: Stop,
        reload: bool,
        restart: bool,
        timeout: Timeout,
    ) -> Result<(), Error> {
        assert!(length < 256);

        if !restart {
            Self::wait_start_cleared(info, timeout)?;
        }

        // Set START and prepare to send `bytes`.
        Self::start_transfer(info, address, length, stop, reload, i2c::vals::Dir::Write);

        Ok(())
    }

    /// Wait for either TCR (Transfer Complete Reload) or TC (Transfer Complete).
    /// TCR occurs when RELOAD=1, TC occurs when RELOAD=0.
    /// Both indicate the peripheral is ready for the next transfer.
    fn wait_transfer_ready(info: &'static Info, timeout: Timeout) -> Result<(), Error> {
        loop {
            let isr = info.regs.isr().read();
            if isr.tcr() || isr.tc() {
                return Ok(());
            }
            timeout.check()?;
        }
    }

    /// Program the next chunk length into CR2.
    fn program_reload(info: &'static Info, length: usize, will_reload: bool, stop: Stop) {
        info.regs.cr2().modify(|w| {
            w.set_nbytes(length as u8);
            w.set_reload(Self::to_reload(will_reload));
            w.set_autoend(stop.autoend());
        });
    }

    fn reload(
        info: &'static Info,
        length: usize,
        will_reload: bool,
        stop: Stop,
        timeout: Timeout,
    ) -> Result<(), Error> {
        assert!(length < 256 && length > 0);

        Self::wait_transfer_ready(info, timeout)?;
        Self::program_reload(info, length, will_reload, stop);

        Ok(())
    }

    /// Returns `Err` for any error flag set in `isr`. The flags are not cleared here;
    /// the callers clear them (directly or via `error_occurred`) once they take over.
    #[inline]
    fn error_flags(isr: &i2c::regs::Isr) -> Result<(), Error> {
        if isr.nackf() {
            Err(Error::Nack)
        } else if isr.arlo() {
            Err(Error::Arbitration)
        } else if isr.berr() {
            Err(Error::Bus)
        } else if isr.ovr() {
            Err(Error::Overrun)
        } else {
            Ok(())
        }
    }

    fn flush_txdr(&self) {
        if self.info.regs.isr().read().txis() {
            trace!("Flush TXDATA with zeroes");
            self.info.regs.txdr().modify(|w| w.set_txdata(0));
        }
        if !self.info.regs.isr().read().txe() {
            trace!("Flush TXDR");
            self.info.regs.isr().modify(|w| w.set_txe(true))
        }
    }

    fn error_occurred(&self, isr: &i2c::regs::Isr, timeout: Timeout) -> Result<(), Error> {
        if isr.nackf() {
            trace!("NACK triggered.");
            self.info.regs.icr().write(|reg| reg.set_nackcf(true));
            // NACK should be followed by STOP
            if let Ok(()) = self.wait_stop(timeout) {
                trace!("Got STOP after NACK, clearing flag.");
                self.info.regs.icr().write(|reg| reg.set_stopcf(true));
            }
            self.flush_txdr();
            return Err(Error::Nack);
        } else if isr.berr() {
            trace!("BERR triggered.");
            self.info.regs.icr().write(|reg| reg.set_berrcf(true));
            self.flush_txdr();
            self.soft_reset();
            return Err(Error::Bus);
        } else if isr.arlo() {
            trace!("ARLO triggered.");
            self.info.regs.icr().write(|reg| reg.set_arlocf(true));
            self.flush_txdr();
            self.soft_reset();
            return Err(Error::Arbitration);
        } else if isr.ovr() {
            trace!("OVR triggered.");
            self.info.regs.icr().write(|reg| reg.set_ovrcf(true));
            return Err(Error::Overrun);
        }
        Ok(())
    }

    fn wait_txis(&self, timeout: Timeout) -> Result<(), Error> {
        let mut first_loop = true;

        loop {
            let isr = self.info.regs.isr().read();
            self.error_occurred(&isr, timeout)?;
            if isr.txis() {
                trace!("TXIS");
                return Ok(());
            }

            {
                if first_loop {
                    trace!("Waiting for TXIS...");
                    first_loop = false;
                }
            }
            timeout.check()?;
        }
    }

    /// Wait for TXIS or NACK. Returns Ok(true) if TXIS, Ok(false) if NACK.
    /// Used in slave transmit mode where NACK indicates master terminated early (not an error).
    fn wait_txis_or_nack(&self, timeout: Timeout) -> Result<bool, Error> {
        loop {
            let isr = self.info.regs.isr().read();

            // Check for actual errors (not NACK, which is expected in slave mode)
            if isr.berr() {
                trace!("BERR triggered.");
                self.info.regs.icr().write(|reg| reg.set_berrcf(true));
                self.flush_txdr();
                self.soft_reset();
                return Err(Error::Bus);
            }
            if isr.arlo() {
                trace!("ARLO triggered.");
                self.info.regs.icr().write(|reg| reg.set_arlocf(true));
                self.flush_txdr();
                self.soft_reset();
                return Err(Error::Arbitration);
            }
            if isr.ovr() {
                trace!("OVR triggered.");
                self.info.regs.icr().write(|reg| reg.set_ovrcf(true));
                self.flush_txdr();
                return Err(Error::Overrun);
            }

            if isr.txis() {
                trace!("TXIS");
                return Ok(true);
            }

            if isr.nackf() {
                trace!("NACK received (master terminated early)");
                self.info.regs.icr().write(|reg| reg.set_nackcf(true));
                return Ok(false);
            }

            timeout.check()?;
        }
    }

    fn wait_stop_or_err(&self, timeout: Timeout) -> Result<(), Error> {
        loop {
            let isr = self.info.regs.isr().read();
            self.error_occurred(&isr, timeout)?;
            if isr.stopf() {
                trace!("STOP triggered.");
                self.info.regs.icr().write(|reg| reg.set_stopcf(true));
                return Ok(());
            }
            timeout.check()?;
        }
    }
    fn wait_stop(&self, timeout: Timeout) -> Result<(), Error> {
        loop {
            let isr = self.info.regs.isr().read();
            if isr.stopf() {
                trace!("STOP triggered.");
                self.info.regs.icr().write(|reg| reg.set_stopcf(true));
                return Ok(());
            }
            timeout.check()?;
        }
    }

    fn wait_af(&self, timeout: Timeout) -> Result<(), Error> {
        loop {
            let isr = self.info.regs.isr().read();
            if isr.nackf() {
                trace!("AF triggered.");
                self.info.regs.icr().write(|reg| reg.set_nackcf(true));
                return Ok(());
            }
            timeout.check()?;
        }
    }

    fn wait_rxne(&self, timeout: Timeout) -> Result<ReceiveResult, Error> {
        let mut first_loop = true;

        loop {
            let isr = self.info.regs.isr().read();
            self.error_occurred(&isr, timeout)?;
            if isr.stopf() {
                trace!("STOP when waiting for RXNE.");
                if self.info.regs.isr().read().rxne() {
                    trace!("Data received with STOP.");
                    return Ok(ReceiveResult::DataAvailable);
                }
                trace!("STOP triggered without data.");
                return Ok(ReceiveResult::StopReceived);
            } else if isr.rxne() {
                trace!("RXNE.");
                return Ok(ReceiveResult::DataAvailable);
            } else if isr.addr() {
                // Another addr event received, which means START was sent again
                // which happens when accessing memory registers (common i2c interface design)
                // e.g. master sends: START, write 1 byte (register index), START, read N bytes (until NACK)
                // Possible to receive this flag at the same time as rxne, so check rxne first
                trace!("START when waiting for RXNE. Ending receive loop.");
                // Return without clearing ADDR so `listen` can catch it
                return Ok(ReceiveResult::NewStart);
            }
            {
                if first_loop {
                    trace!("Waiting for RXNE...");
                    first_loop = false;
                }
            }

            timeout.check()?;
        }
    }

    fn wait_tc(&self, timeout: Timeout) -> Result<(), Error> {
        loop {
            let isr = self.info.regs.isr().read();
            self.error_occurred(&isr, timeout)?;
            // Wait for either TC or TCR - both indicate transfer completion
            // TCR occurs when RELOAD=1, TC occurs when RELOAD=0
            if isr.tc() || isr.tcr() {
                return Ok(());
            }
            timeout.check()?;
        }
    }

    fn read_internal(
        &mut self,
        address: Address,
        read: &mut [u8],
        restart: bool,
        timeout: Timeout,
    ) -> Result<(), Error> {
        let completed_chunks = read.len() / 255;
        let total_chunks = if completed_chunks * 255 == read.len() {
            completed_chunks
        } else {
            completed_chunks + 1
        };
        let last_chunk_idx = total_chunks.saturating_sub(1);

        Self::master_read(
            self.info,
            address,
            read.len().min(255),
            Stop::Automatic,
            last_chunk_idx != 0, // reload
            restart,
            timeout,
        )?;

        for (number, chunk) in read.chunks_mut(255).enumerate() {
            if number != 0 {
                Self::reload(
                    self.info,
                    chunk.len(),
                    number != last_chunk_idx,
                    Stop::Automatic,
                    timeout,
                )?;
            }

            for byte in chunk {
                // Wait until we have received something
                self.wait_rxne(timeout)?;

                *byte = self.info.regs.rxdr().read().rxdata();
            }
        }
        self.wait_stop(timeout)?;
        Ok(())
    }

    fn write_internal(
        &mut self,
        address: Address,
        write: &[u8],
        send_stop: bool,
        timeout: Timeout,
    ) -> Result<(), Error> {
        let completed_chunks = write.len() / 255;
        let total_chunks = if completed_chunks * 255 == write.len() {
            completed_chunks
        } else {
            completed_chunks + 1
        };
        let last_chunk_idx = total_chunks.saturating_sub(1);

        // I2C start
        //
        // ST SAD+W
        Self::master_write(
            self.info,
            address,
            write.len().min(255),
            Stop::Software,
            last_chunk_idx != 0,
            false, // restart
            timeout,
        )?;

        for (number, chunk) in write.chunks(255).enumerate() {
            if number != 0 {
                Self::reload(
                    self.info,
                    chunk.len(),
                    number != last_chunk_idx,
                    Stop::Software,
                    timeout,
                )?;
            }

            for byte in chunk {
                // Wait until we are allowed to send data
                // (START has been ACKed or last byte when
                // through)
                if let Err(err) = self.wait_txis(timeout) {
                    // STOP is sent automatically if a NACK was received, and a timeout is
                    // aborted by resetting the peripheral instead (see `abort_on_timeout`).
                    if send_stop && !matches!(err, Error::Nack | Error::Timeout) {
                        self.master_stop();
                    }
                    return Err(err);
                }

                self.info.regs.txdr().write(|w| w.set_txdata(*byte));
            }
        }
        // Wait until the write finishes
        self.wait_tc(timeout)?;
        if send_stop {
            self.master_stop();
            self.wait_stop(timeout)?;
        }

        Ok(())
    }

    // =========================
    //  Blocking public API

    /// Blocking read.
    pub fn blocking_read(&mut self, address: impl Into<Address>, read: &mut [u8]) -> Result<(), Error> {
        let result = self.read_internal(address.into(), read, false, self.timeout());
        // Automatic Stop
        self.abort_on_timeout(result)
    }

    /// Blocking write.
    pub fn blocking_write(&mut self, address: impl Into<Address>, write: &[u8]) -> Result<(), Error> {
        let result = self.write_internal(address.into(), write, true, self.timeout());
        self.abort_on_timeout(result)
    }

    /// Blocking write, restart, read.
    pub fn blocking_write_read(
        &mut self,
        address: impl Into<Address>,
        write: &[u8],
        read: &mut [u8],
    ) -> Result<(), Error> {
        let address = address.into();
        let timeout = self.timeout();
        let result = self
            .write_internal(address, write, false, timeout)
            .and_then(|()| self.read_internal(address, read, true, timeout));
        // Automatic Stop
        self.abort_on_timeout(result)
    }

    /// Blocking transaction with operations.
    ///
    /// Consecutive operations of same type are merged. See [transaction contract] for details.
    ///
    /// [transaction contract]: embedded_hal_1::i2c::I2c::transaction
    pub fn blocking_transaction(
        &mut self,
        addr: impl Into<Address>,
        operations: &mut [Operation<'_>],
    ) -> Result<(), Error> {
        self.blocking_transaction_inner(addr, operations)
    }

    pub(crate) fn blocking_transaction_inner<O: TransactionOp>(
        &mut self,
        addr: impl Into<Address>,
        operations: &mut [O],
    ) -> Result<(), Error> {
        let address = addr.into();
        let timeout = self.timeout();
        let result = self.execute_groups(address, operations, timeout);
        self.abort_on_timeout(result)
    }

    fn execute_groups<O: TransactionOp>(
        &mut self,
        address: Address,
        operations: &mut [O],
        timeout: Timeout,
    ) -> Result<(), Error> {
        // Group consecutive operations of the same type
        let mut op_idx = 0;
        let mut is_first_group = true;

        while op_idx < operations.len() {
            // Determine the type of current group and find all consecutive operations of same type
            let is_read = operations[op_idx].is_read();
            let group_start = op_idx;

            // Find end of this group (consecutive operations of same type)
            while op_idx < operations.len() && operations[op_idx].is_read() == is_read {
                op_idx += 1;
            }
            let group_end = op_idx;
            let is_last_group = op_idx >= operations.len();

            // Execute this group of operations
            if is_read {
                self.execute_read_group(
                    address,
                    &mut operations[group_start..group_end],
                    is_first_group,
                    is_last_group,
                    timeout,
                )?;
            } else {
                self.execute_write_group(
                    address,
                    &operations[group_start..group_end],
                    is_first_group,
                    is_last_group,
                    timeout,
                )?;
            }

            is_first_group = false;
        }

        Ok(())
    }

    fn execute_write_group<O: TransactionOp>(
        &mut self,
        address: Address,
        operations: &[O],
        is_first_group: bool,
        is_last_group: bool,
        timeout: Timeout,
    ) -> Result<(), Error> {
        // Calculate total bytes across all operations in this group
        let total_bytes = Self::total_operation_bytes(operations);

        if total_bytes == 0 {
            // Handle empty write group - just send address
            Self::master_write(self.info, address, 0, Stop::Software, false, !is_first_group, timeout)?;
            if is_last_group {
                self.wait_tc(timeout)?;
                self.master_stop();
                self.wait_stop(timeout)?;
            } else {
                self.wait_tc(timeout)?;
            }
            return Ok(());
        }

        let mut total_remaining = total_bytes;
        let mut first_chunk = true;

        for operation in operations {
            if let Some(buffer) = operation.write_buf() {
                for chunk in buffer.chunks(255) {
                    let chunk_len = chunk.len();
                    total_remaining -= chunk_len;
                    let is_last_chunk = total_remaining == 0;
                    let will_reload = !is_last_chunk;

                    if first_chunk {
                        // First chunk: initiate transfer
                        // If not first group, use RESTART instead of START
                        Self::master_write(
                            self.info,
                            address,
                            chunk_len,
                            Stop::Software,
                            will_reload,
                            !is_first_group,
                            timeout,
                        )?;
                        first_chunk = false;
                    } else {
                        // Subsequent chunks: use reload
                        // Always use Software stop for writes
                        Self::reload(self.info, chunk_len, will_reload, Stop::Software, timeout)?;
                    }

                    // Send data bytes
                    for byte in chunk {
                        self.wait_txis(timeout)?;
                        self.info.regs.txdr().write(|w| w.set_txdata(*byte));
                    }
                }
            }
        }

        // Wait for transfer to complete
        if is_last_group {
            self.wait_tc(timeout)?;
            self.master_stop();
            self.wait_stop(timeout)?;
        } else {
            // Wait for TC before next group (enables RESTART)
            self.wait_tc(timeout)?;
        }

        Ok(())
    }

    fn execute_read_group<O: TransactionOp>(
        &mut self,
        address: Address,
        operations: &mut [O],
        is_first_group: bool,
        is_last_group: bool,
        timeout: Timeout,
    ) -> Result<(), Error> {
        // Calculate total bytes across all operations in this group
        let total_bytes = Self::total_operation_bytes(operations);

        if total_bytes == 0 {
            // Handle empty read group
            Self::master_read(
                self.info,
                address,
                0,
                if is_last_group { Stop::Automatic } else { Stop::Software },
                false, // reload
                !is_first_group,
                timeout,
            )?;
            if is_last_group {
                self.wait_stop(timeout)?;
            } else {
                self.wait_tc(timeout)?;
            }
            return Ok(());
        }

        let mut total_remaining = total_bytes;
        let mut first_chunk = true;

        for operation in operations {
            if let Some(buffer) = operation.read_buf() {
                for chunk in buffer.chunks_mut(255) {
                    let chunk_len = chunk.len();
                    total_remaining -= chunk_len;
                    let is_last_chunk = total_remaining == 0;
                    let will_reload = !is_last_chunk;

                    if first_chunk {
                        // First chunk: initiate transfer
                        let stop = if is_last_group && is_last_chunk {
                            Stop::Automatic
                        } else {
                            Stop::Software
                        };

                        Self::master_read(
                            self.info,
                            address,
                            chunk_len,
                            stop,
                            will_reload,
                            !is_first_group, // restart if not first group
                            timeout,
                        )?;
                        first_chunk = false;
                    } else {
                        // Subsequent chunks: use reload
                        let stop = if is_last_group && is_last_chunk {
                            Stop::Automatic
                        } else {
                            Stop::Software
                        };
                        Self::reload(self.info, chunk_len, will_reload, stop, timeout)?;
                    }

                    // Receive data bytes
                    for byte in chunk {
                        self.wait_rxne(timeout)?;
                        *byte = self.info.regs.rxdr().read().rxdata();
                    }
                }
            }
        }

        // Wait for transfer to complete
        if is_last_group {
            self.wait_stop(timeout)?;
        }
        // For non-last read groups, don't wait for TC - the peripheral may hold SCL low
        // in Software AUTOEND mode until the next START is issued. Just proceed directly
        // to the next group which will issue RESTART and release the clock.

        Ok(())
    }

    /// Blocking write multiple buffers.
    ///
    /// The buffers are concatenated in a single write transaction.
    pub fn blocking_write_vectored(&mut self, address: u8, write: &[&[u8]]) -> Result<(), Error> {
        let result = self.write_vectored_internal(address, write);
        self.abort_on_timeout(result)
    }

    fn write_vectored_internal(&mut self, address: u8, write: &[&[u8]]) -> Result<(), Error> {
        if write.is_empty() {
            return self.write_internal(address.into(), &[], true, self.timeout());
        }

        let timeout = self.timeout();

        let first_length = write[0].len();
        let last_slice_index = write.len() - 1;

        Self::master_write(
            self.info,
            address.into(),
            first_length.min(255),
            Stop::Software,
            (first_length > 255) || (last_slice_index != 0),
            false, // restart
            timeout,
        )?;

        for (idx, slice) in write.iter().enumerate() {
            let slice_len = slice.len();
            let completed_chunks = slice_len / 255;
            let total_chunks = if completed_chunks * 255 == slice_len {
                completed_chunks
            } else {
                completed_chunks + 1
            };
            let last_chunk_idx = total_chunks.saturating_sub(1);

            if idx != 0 {
                // Only fails with a timeout, which the caller resets the peripheral for.
                Self::reload(
                    self.info,
                    slice_len.min(255),
                    (idx != last_slice_index) || (slice_len > 255),
                    Stop::Software,
                    timeout,
                )?;
            }

            for (number, chunk) in slice.chunks(255).enumerate() {
                if number != 0 {
                    Self::reload(
                        self.info,
                        chunk.len(),
                        (number != last_chunk_idx) || (idx != last_slice_index),
                        Stop::Software,
                        timeout,
                    )?;
                }

                for byte in chunk {
                    // Wait until we are allowed to send data
                    // (START has been ACKed or last byte when
                    // through)
                    if let Err(err) = self.wait_txis(timeout) {
                        if !matches!(err, Error::Nack | Error::Timeout) {
                            self.master_stop();
                        }
                        return Err(err);
                    }

                    // Put byte on the wire
                    //self.i2c.txdr.write(|w| w.txdata().bits(*byte));
                    self.info.regs.txdr().write(|w| w.set_txdata(*byte));
                }
            }
        }
        // Wait until the write finishes
        self.wait_tc(timeout)?;
        self.master_stop();
        self.wait_stop(timeout)?;

        Ok(())
    }
}

/// Async variants of the master transfer helpers.
///
/// These mirror the blocking helpers but wait without spinning on the status
/// registers, so other tasks get to run while the peripheral completes a transfer
/// (see https://github.com/embassy-rs/embassy/issues/7052). Waits that depend only
/// on ISR flags are woken by the I2C event/error interrupts (the relevant interrupt
/// enable is armed for the duration of the wait) and bounded by `timeout`; the
/// remaining waits poll on a ticker because the peripheral has no interrupt for
/// them.
impl<'d, IM: MasterMode> I2c<'d, Async, IM> {
    async fn master_read_async(
        info: &'static Info,
        address: Address,
        length: usize,
        stop: Stop,
        reload: bool,
        restart: bool,
        timeout: Timeout,
    ) -> Result<(), Error> {
        assert!(length < 256);

        if !restart {
            Self::wait_start_cleared_async(info, timeout).await?;
        }

        // Set START and prepare to receive bytes into `buffer`.
        Self::start_transfer(info, address, length, stop, reload, i2c::vals::Dir::Read);

        Ok(())
    }

    async fn master_write_async(
        info: &'static Info,
        address: Address,
        length: usize,
        stop: Stop,
        reload: bool,
        restart: bool,
        timeout: Timeout,
    ) -> Result<(), Error> {
        assert!(length < 256);

        if !restart {
            Self::wait_start_cleared_async(info, timeout).await?;
        }

        // Set START and prepare to send `bytes`.
        Self::start_transfer(info, address, length, stop, reload, i2c::vals::Dir::Write);

        Ok(())
    }

    /// Wait for any previous address sequence to end automatically, yielding to other
    /// tasks instead of spinning. This could be up to 50% of a bus cycle (ie. up to 0.5/freq).
    ///
    /// Unlike the other waits there is no interrupt that signals the START bit
    /// clearing, so this one polls on a ticker and is bounded by `timeout`.
    async fn wait_start_cleared_async(info: &'static Info, timeout: Timeout) -> Result<(), Error> {
        try_until_timeout(async || !info.regs.cr2().read().start(), timeout).await?;
        Ok(())
    }

    /// Wait for TCR (Transfer Complete Reload) or TC (Transfer Complete), then program
    /// the next chunk length.
    ///
    /// The wait depends only on ISR flags, so it is woken by the I2C event interrupt
    /// (TCIE) instead of polling, and bounded by `timeout`. `on_interrupt` disables
    /// TCIE when it fires, so it is re-armed here both before the wait and after the
    /// NBYTES write (which clears TC/TCR) for the next chunk.
    async fn reload_async(&self, length: usize, will_reload: bool, stop: Stop, timeout: Timeout) -> Result<(), Error> {
        assert!(length < 256 && length > 0);

        self.info.regs.cr1().modify(|w| w.set_tcie(true));
        timeout
            .with(poll_fn(|cx| {
                self.state.waker.register(cx.waker());
                let isr = self.info.regs.isr().read();
                match Self::error_flags(&isr) {
                    Err(e) => Poll::Ready(Err(e)),
                    Ok(()) if isr.tcr() || isr.tc() => Poll::Ready(Ok(())),
                    Ok(()) => Poll::Pending,
                }
            }))
            .await?;
        Self::program_reload(self.info, length, will_reload, stop);
        self.info.regs.cr1().modify(|w| w.set_tcie(true));

        Ok(())
    }

    /// Async version of [`I2c::wait_stop`].
    ///
    /// The wait depends only on the STOPF ISR flag, so it is woken by the I2C event
    /// interrupt (STOPIE, armed here) instead of polling, and bounded by `timeout`.
    async fn wait_stop_async(&self, timeout: Timeout) -> Result<(), Error> {
        let _irq = self.info.regs.cr1().enable_interrupts(|w| w.set_stopie(true));
        let result = timeout
            .with(poll_fn(|cx| -> Poll<Result<(), Error>> {
                self.state.waker.register(cx.waker());
                if self.info.regs.isr().read().stopf() {
                    Poll::Ready(Ok(()))
                } else {
                    Poll::Pending
                }
            }))
            .await;

        result?;
        trace!("STOP triggered.");
        self.info.regs.icr().write(|reg| reg.set_stopcf(true));
        Ok(())
    }

    /// Async version of [`I2c::wait_tc`].
    ///
    /// The wait depends only on ISR flags (TC/TCR and the error flags), so it is woken
    /// by the I2C event/error interrupts (armed here) instead of polling, and bounded
    /// by `timeout`.
    async fn wait_tc_async(&self, timeout: Timeout) -> Result<(), Error> {
        let _irq = self.info.regs.cr1().enable_interrupts(|w| {
            w.set_tcie(true);
            w.set_nackie(true);
            w.set_errie(true);
        });

        let isr = timeout
            .with(poll_fn(|cx| {
                self.state.waker.register(cx.waker());
                let isr = self.info.regs.isr().read();
                match Self::error_flags(&isr) {
                    Err(_) => Poll::Ready(Ok::<_, Error>(isr)),
                    Ok(()) if isr.tc() || isr.tcr() => Poll::Ready(Ok(isr)),
                    Ok(()) => Poll::Pending,
                }
            }))
            .await?;

        self.error_occurred(&isr, timeout)
    }

    /// Zero-length write (address probe): no data bytes, [`Stop::Software`] end mode.
    async fn write_empty_async(&mut self, address: Address, send_stop: bool, timeout: Timeout) -> Result<(), Error> {
        Self::master_write_async(self.info, address, 0, Stop::Software, false, false, timeout).await?;
        self.wait_tc_async(timeout).await?;
        if send_stop {
            self.master_stop();
            self.wait_stop_async(timeout).await?;
        }
        Ok(())
    }

    /// Zero-length read (address probe): no data bytes, [`Stop::Automatic`] end mode.
    async fn read_empty_async(&self, address: Address, restart: bool, timeout: Timeout) -> Result<(), Error> {
        Self::master_read_async(self.info, address, 0, Stop::Automatic, false, restart, timeout).await?;
        self.wait_stop_async(timeout).await?;
        Ok(())
    }

    /// Async version of [`I2c::drain_rxdr_until_stop`].
    ///
    /// The wait depends only on ISR flags (STOPF/ADDR/RXNE and the error flags), so it
    /// is woken by the I2C event/error interrupts instead of polling, and bounded
    /// by `timeout`. `on_interrupt` disables every enable when it fires, and RXNE does
    /// not end the drain, so the enables are armed again each time it goes to sleep.
    async fn drain_rxdr_until_stop_async(&self, timeout: Timeout) -> Result<usize, Error> {
        let arm = |w: &mut i2c::regs::Cr1| {
            w.set_stopie(true);
            w.set_addrie(true);
            w.set_nackie(true);
            w.set_errie(true);
            w.set_rxie(true);
        };
        // The DMA transfer is done and its DropGuard has run, so no context expects these
        // enabled anymore. Make sure they are off on every exit.
        let _irq = self.info.regs.cr1().enable_interrupts(arm);

        let mut discarded = 0;
        loop {
            let isr = self.info.regs.isr().read();

            if isr.rxne() {
                // First: the last byte can still be in RXDR when STOP (or a repeated START)
                // arrives, and it must not be left there for the next transfer.
                let _ = self.info.regs.rxdr().read().rxdata();
                discarded += 1;
                continue;
            }

            if isr.stopf() {
                self.info.regs.icr().write(|w| w.set_stopcf(true));
                if discarded > 0 {
                    trace!("Drained {} excess bytes", discarded);
                }
                return Ok(discarded);
            }

            if isr.addr() {
                // New START received (repeated start) - don't clear ADDR, let listen() handle it
                trace!("New START during drain, ending receive");
                return Ok(discarded);
            }

            // Nothing pending yet: sleep until a relevant flag changes, then re-check errors.
            let isr = timeout
                .with(poll_fn(|cx| -> Poll<Result<Isr, Error>> {
                    self.state.waker.register(cx.waker());
                    let isr = self.info.regs.isr().read();
                    if isr.stopf() || isr.addr() || isr.rxne() || isr.nackf() || isr.berr() || isr.arlo() || isr.ovr() {
                        Poll::Ready(Ok(isr))
                    } else {
                        self.info.regs.cr1().set_bits(arm);
                        Poll::Pending
                    }
                }))
                .await?;

            self.error_occurred(&isr, timeout)?;
        }
    }

    /// Wait for `dma_transfer` to finish, returning early with the I2C error if
    /// an error flag (NACK/BERR/ARLO/OVR) is raised while it runs.
    ///
    /// A NACK stops the peripheral from requesting further DMA transfers, so the
    /// DMA future alone would never complete and the error would only surface as
    /// a timeout. The error interrupts (armed here) wake us; on error the DMA
    /// transfer is dropped, which stops the channel, and `error_occurred`
    /// performs the usual flag cleanup.
    async fn dma_transfer_with_errors<T>(
        &self,
        dma_transfer: impl Future<Output = T>,
        timeout: Timeout,
    ) -> Result<T, Error> {
        let _irq = self.info.regs.cr1().enable_interrupts(|w| {
            w.set_nackie(true);
            w.set_errie(true);
        });

        match select(
            dma_transfer,
            poll_fn(|cx| {
                self.state.waker.register(cx.waker());
                let isr = self.info.regs.isr().read();
                match Self::error_flags(&isr) {
                    Err(_) => Poll::Ready(isr),
                    Ok(()) => Poll::Pending,
                }
            }),
        )
        .await
        {
            Either::First(result) => Ok(result),
            Either::Second(isr) => {
                self.error_occurred(&isr, timeout)?;
                unreachable!("error_occurred returns Err when any error flag is set")
            }
        }
    }

    // =========================
    //  Interrupt-driven transfers (no DMA)
    //
    // A driver from `new_no_dma` has no DMA channel to move the data, so these helpers wait for TXIS
    // or RXNE on every byte instead. The event interrupt wakes them through TXIE / RXIE, the way
    // TCIE / STOPIE / NACKIE wake the waits above. `on_interrupt` disables every interrupt enable
    // when it fires, so each wait arms the enables it needs each time it goes to sleep.

    /// Sleeps until `ready` accepts the ISR, with the interrupt enables set by `arm` armed meanwhile.
    ///
    /// Every enable `arm` sets must belong to a flag `ready` accepts. Otherwise that flag would
    /// keep raising the interrupt without ending the wait.
    async fn wait_isr<R>(&self, arm: impl Fn(&mut i2c::regs::Cr1), mut ready: impl FnMut(Isr) -> Option<R>) -> R {
        poll_fn(|cx| {
            self.state.waker.register(cx.waker());
            if let Some(result) = ready(self.info.regs.isr().read()) {
                return Poll::Ready(result);
            }
            self.info.regs.cr1().set_bits(&arm);
            Poll::Pending
        })
        .await
    }

    /// Async [`I2c::wait_txis`]: sleeps until the next byte can be loaded into TXDR.
    async fn wait_txis_async(&self, timeout: Timeout) -> Result<(), Error> {
        let isr = self
            .wait_isr(
                |w| {
                    w.set_txie(true);
                    w.set_nackie(true);
                    w.set_errie(true);
                },
                |isr| (isr.txis() || Self::error_flags(&isr).is_err()).then_some(isr),
            )
            .await;
        self.error_occurred(&isr, timeout)
    }

    /// Master receive: sleeps until a byte is in RXDR.
    async fn wait_rxne_async(&self, timeout: Timeout) -> Result<(), Error> {
        let isr = self
            .wait_isr(
                |w| {
                    w.set_rxie(true);
                    w.set_nackie(true);
                    w.set_errie(true);
                },
                |isr| (isr.rxne() || Self::error_flags(&isr).is_err()).then_some(isr),
            )
            .await;
        self.error_occurred(&isr, timeout)
    }

    /// Sends `chunk`, one byte per TXIS. The chunk must not exceed what NBYTES was programmed for.
    async fn write_chunk_async(&self, chunk: &[u8], timeout: Timeout) -> Result<(), Error> {
        for &byte in chunk {
            self.wait_txis_async(timeout).await?;
            self.info.regs.txdr().write(|w| w.set_txdata(byte));
        }
        Ok(())
    }

    /// Receives `chunk`, one byte per RXNE. The chunk must not exceed what NBYTES was programmed for.
    async fn read_chunk_async(&self, chunk: &mut [u8], timeout: Timeout) -> Result<(), Error> {
        for byte in chunk {
            self.wait_rxne_async(timeout).await?;
            *byte = self.info.regs.rxdr().read().rxdata();
        }
        Ok(())
    }

    /// What the DMA transfers' `DropGuard` does, minus the DMA enables: disarms the interrupt
    /// enables the transfer used and clears the error flags it may have left.
    fn finish_irq_transfer(regs: Regs) {
        let isr = regs.isr().read();
        regs.cr1().modify(|w| {
            w.set_txie(false);
            w.set_rxie(false);
            w.set_tcie(false);
            w.set_stopie(false);
            w.set_nackie(false);
            w.set_errie(false);
        });
        regs.icr().write(|w| {
            w.set_nackcf(true);
            w.set_berrcf(true);
            w.set_arlocf(true);
            w.set_ovrcf(true);
        });
        if isr.berr() || isr.arlo() {
            regs.cr1().modify(|w| w.set_pe(false));
            while regs.cr1().read().pe() {}
            regs.cr1().modify(|w| w.set_pe(true));
        }
    }
}

impl<'d, IM: MasterMode> I2c<'d, Async, IM> {
    async fn write_dma_internal(
        &mut self,
        address: Address,
        write: &[u8],
        first_slice: bool,
        last_slice: bool,
        send_stop: bool,
        restart: bool,
        timeout: Timeout,
    ) -> Result<(), Error> {
        if self.tx_dma.is_none() {
            return self
                .write_irq_internal(address, write, first_slice, last_slice, send_stop, restart, timeout)
                .await;
        }

        let total_len = write.len();

        // SAFETY: the DMA channel is not used for anything else until `dma_transfer` is dropped.
        let dma_transfer = unsafe {
            let regs = self.info.regs;
            regs.cr1().modify(|w| {
                w.set_txdmaen(true);
                if first_slice {
                    w.set_tcie(true);
                }
                w.set_nackie(true);
                w.set_errie(true);
            });
            let dst = regs.txdr().as_ptr() as *mut u8;

            self.tx_dma
                .as_ref()
                .unwrap()
                .clone_unchecked()
                .write(write, dst, Default::default())
                .unchecked_extend_lifetime()
        };

        let on_drop = DropGuard::new((), |()| {
            let regs = self.info.regs;
            let isr = regs.isr().read();
            regs.cr1().modify(|w| {
                if last_slice || isr.nackf() || isr.arlo() || isr.berr() || isr.ovr() {
                    w.set_txdmaen(false);
                }
                w.set_tcie(false);
                w.set_stopie(false);
                w.set_nackie(false);
                w.set_errie(false);
            });
            regs.icr().write(|w| {
                w.set_nackcf(true);
                w.set_berrcf(true);
                w.set_arlocf(true);
                w.set_ovrcf(true);
            });
            if isr.berr() || isr.arlo() {
                regs.cr1().modify(|w| w.set_pe(false));
                while regs.cr1().read().pe() {}
                regs.cr1().modify(|w| w.set_pe(true));
            }
        });

        // Surface any error left over from a previous transfer before initiating.
        Self::error_flags(&self.info.regs.isr().read())?;

        // Initiate the transfer before entering the interrupt-driven poll loop. The
        // wait for a previous START to clear yields to other tasks instead of
        // spinning (https://github.com/embassy-rs/embassy/issues/7052).
        if first_slice {
            Self::master_write_async(
                self.info,
                address,
                total_len.min(255),
                Stop::Software,
                (total_len > 255) || !last_slice,
                restart,
                timeout,
            )
            .await?;
            // Arm TCIE for the first chunk; `reload_async` re-arms itself on every
            // subsequent round (on_interrupt disables TCIE when it wakes us).
            self.info.regs.cr1().modify(|w| w.set_tcie(true));
        } else {
            self.reload_async(
                total_len.min(255),
                (total_len > 255) || !last_slice,
                Stop::Software,
                timeout,
            )
            .await?;
        }

        // Feed the peripheral the next chunk every time the previous one completes.
        // Each `reload_async` waits (interrupt-driven, via TCIE) for the previous
        // chunk to complete and is bounded by `timeout`.
        let mut remaining_len = total_len.saturating_sub(255);
        while remaining_len > 0 {
            self.reload_async(
                remaining_len.min(255),
                (remaining_len > 255) || !last_slice,
                Stop::Software,
                timeout,
            )
            .await?;
            remaining_len = remaining_len.saturating_sub(255);
        }

        // A NACK mid-transfer stalls the DMA, so watch error flags to surface the
        // real error instead of letting the outer timeout fire.
        self.dma_transfer_with_errors(dma_transfer, timeout).await?;

        // Always wait for TC after DMA completes - needed for consecutive buffers
        self.wait_tc_async(timeout).await?;

        if last_slice & send_stop {
            self.master_stop();
            poll_fn(|cx| {
                self.state.waker.register(cx.waker());

                let regs = self.info.regs;
                if regs.isr().read().stopf() {
                    regs.icr().write(|w| w.set_stopcf(true));
                    return Poll::Ready(());
                }

                // The interrupt handler disables STOPIE when it wakes us.
                regs.cr1().modify(|w| w.set_stopie(true));
                Poll::Pending
            })
            .await;
        }

        drop(on_drop);

        Ok(())
    }

    async fn read_dma_internal(
        &mut self,
        address: Address,
        buffer: &mut [u8],
        restart: bool,
        timeout: Timeout,
    ) -> Result<(), Error> {
        if self.rx_dma.is_none() {
            return self.read_irq_internal(address, buffer, restart, timeout).await;
        }

        let total_len = buffer.len();

        // SAFETY: the DMA channel is not used for anything else until `dma_transfer` is dropped.
        let dma_transfer = unsafe {
            let regs = self.info.regs;
            regs.cr1().modify(|w| {
                w.set_rxdmaen(true);
                w.set_tcie(true);
                w.set_nackie(true);
                w.set_errie(true);
            });
            let src = regs.rxdr().as_ptr() as *mut u8;

            self.rx_dma
                .as_ref()
                .unwrap()
                .clone_unchecked()
                .read(src, buffer, Default::default())
                .unchecked_extend_lifetime()
        };

        let on_drop = DropGuard::new((), |()| {
            let regs = self.info.regs;
            let isr = regs.isr().read();
            regs.cr1().modify(|w| {
                w.set_rxdmaen(false);
                w.set_tcie(false);
                w.set_nackie(false);
                w.set_errie(false);
            });
            regs.icr().write(|w| {
                w.set_nackcf(true);
                w.set_berrcf(true);
                w.set_arlocf(true);
                w.set_ovrcf(true);
            });
            if isr.berr() || isr.arlo() {
                regs.cr1().modify(|w| w.set_pe(false));
                while regs.cr1().read().pe() {}
                regs.cr1().modify(|w| w.set_pe(true));
            }
        });

        // Surface any error left over from a previous transfer before initiating.
        Self::error_flags(&self.info.regs.isr().read())?;

        // Initiate the transfer before entering the interrupt-driven poll loop. The
        // wait for a previous START to clear yields to other tasks instead of
        // spinning (https://github.com/embassy-rs/embassy/issues/7052).
        Self::master_read_async(
            self.info,
            address,
            total_len.min(255),
            Stop::Automatic,
            total_len > 255, // reload
            restart,
            timeout,
        )
        .await?;

        // Set up the next chunk every time the previous one completes. Each
        // `reload_async` waits (interrupt-driven, via TCIE) for the TCR of the
        // previous chunk and is bounded by `timeout`.
        let mut remaining_len = total_len;
        while remaining_len > 255 {
            let rest = remaining_len - 255;
            let last_piece = rest <= 255;
            self.reload_async(rest.min(255), !last_piece, Stop::Automatic, timeout)
                .await?;
            if last_piece {
                break;
            }
            remaining_len = rest;
        }

        // A NACK mid-transfer stalls the DMA, so watch error flags to surface the
        // real error instead of letting the outer timeout fire.
        self.dma_transfer_with_errors(dma_transfer, timeout).await?;

        // The DMA completes when the last byte is read from RXDR, but the peripheral
        // still has to send NACK + STOP. Wait for STOPF so the next transfer doesn't
        // rewrite CR2 mid-transfer (#2884), and leave no stale STOPF behind.
        self.wait_stop_async(timeout).await?;

        drop(on_drop);

        Ok(())
    }

    /// [`I2c::write_dma_internal`] for a driver without a TX DMA channel: the same chunking, but
    /// each byte is loaded on its TXIS interrupt.
    async fn write_irq_internal(
        &mut self,
        address: Address,
        write: &[u8],
        first_slice: bool,
        last_slice: bool,
        send_stop: bool,
        restart: bool,
        timeout: Timeout,
    ) -> Result<(), Error> {
        let regs = self.info.regs;
        let _on_drop = DropGuard::new((), |()| Self::finish_irq_transfer(regs));

        // Surface any error left over from a previous transfer before initiating.
        Self::error_flags(&regs.isr().read())?;

        let chunks = write.len().div_ceil(255);
        for (number, chunk) in write.chunks(255).enumerate() {
            let reload = number + 1 < chunks || !last_slice;
            if number == 0 && first_slice {
                Self::master_write_async(
                    self.info,
                    address,
                    chunk.len(),
                    Stop::Software,
                    reload,
                    restart,
                    timeout,
                )
                .await?;
            } else {
                self.reload_async(chunk.len(), reload, Stop::Software, timeout).await?;
            }
            self.write_chunk_async(chunk, timeout).await?;
        }

        self.wait_tc_async(timeout).await?;

        if last_slice && send_stop {
            self.master_stop();
            self.wait_stop_async(timeout).await?;
        }

        Ok(())
    }

    /// [`I2c::read_dma_internal`] for a driver without an RX DMA channel: the same chunking, but
    /// each byte is read on its RXNE interrupt.
    async fn read_irq_internal(
        &mut self,
        address: Address,
        buffer: &mut [u8],
        restart: bool,
        timeout: Timeout,
    ) -> Result<(), Error> {
        let regs = self.info.regs;
        let _on_drop = DropGuard::new((), |()| Self::finish_irq_transfer(regs));

        // Surface any error left over from a previous transfer before initiating.
        Self::error_flags(&regs.isr().read())?;

        let chunks = buffer.len().div_ceil(255);
        for (number, chunk) in buffer.chunks_mut(255).enumerate() {
            let reload = number + 1 < chunks;
            if number == 0 {
                Self::master_read_async(
                    self.info,
                    address,
                    chunk.len(),
                    Stop::Automatic,
                    reload,
                    restart,
                    timeout,
                )
                .await?;
            } else {
                self.reload_async(chunk.len(), reload, Stop::Automatic, timeout).await?;
            }
            self.read_chunk_async(chunk, timeout).await?;
        }

        // Leave no STOPF set for the next user of the peripheral.
        self.wait_stop_async(timeout).await
    }
    // =========================
    //  Async public API

    /// Write.
    pub async fn write(&mut self, address: impl Into<Address>, write: &[u8]) -> Result<(), Error> {
        let _scoped_wake_guard = WakeGuard::new(PowerMode::Sleep);
        let address = address.into();
        let timeout = self.timeout();
        if write.is_empty() {
            self.write_empty_async(address, true, timeout).await
        } else {
            timeout
                .with(self.write_dma_internal(address, write, true, true, true, false, timeout))
                .await
        }
    }

    /// Write multiple buffers.
    ///
    /// The buffers are concatenated in a single write transaction.
    pub async fn write_vectored(&mut self, address: Address, write: &[&[u8]]) -> Result<(), Error> {
        let _scoped_wake_guard = WakeGuard::new(PowerMode::Sleep);
        let timeout = self.timeout();

        if write.is_empty() {
            return self.write_empty_async(address, true, timeout).await;
        }

        let mut iter = write.iter();
        let mut first = true;
        let mut current = iter.next();

        while let Some(c) = current {
            let next = iter.next();
            let is_last = next.is_none();

            let fut = self.write_dma_internal(
                address, c, first,   // first_slice
                is_last, // last_slice
                is_last, // send_stop (only on last buffer)
                false,   // restart (false for all - they're one continuous write)
                timeout,
            );
            timeout.with(fut).await?;

            first = false;
            current = next;
        }
        Ok(())
    }

    /// Read.
    pub async fn read(&mut self, address: impl Into<Address>, buffer: &mut [u8]) -> Result<(), Error> {
        let _scoped_wake_guard = WakeGuard::new(PowerMode::Sleep);
        let address = address.into();
        let timeout = self.timeout();

        if buffer.is_empty() {
            self.read_empty_async(address, false, timeout).await
        } else {
            let fut = self.read_dma_internal(address, buffer, false, timeout);
            timeout.with(fut).await
        }
    }

    /// Write, restart, read.
    pub async fn write_read(
        &mut self,
        address: impl Into<Address>,
        write: &[u8],
        read: &mut [u8],
    ) -> Result<(), Error> {
        let _scoped_wake_guard = WakeGuard::new(PowerMode::Sleep);
        let address = address.into();
        let timeout = self.timeout();

        if write.is_empty() {
            self.write_empty_async(address, false, timeout).await?;
        } else {
            let fut = self.write_dma_internal(address, write, true, true, false, false, timeout);
            timeout.with(fut).await?;
        }

        if read.is_empty() {
            self.read_empty_async(address, true, timeout).await?;
        } else {
            let fut = self.read_dma_internal(address, read, true, timeout);
            timeout.with(fut).await?;
        }

        Ok(())
    }

    /// Transaction with operations.
    ///
    /// Consecutive operations of same type are merged. See [transaction contract] for details.
    ///
    /// [transaction contract]: embedded_hal_1::i2c::I2c::transaction
    pub async fn transaction(
        &mut self,
        addr: impl Into<Address>,
        operations: &mut [Operation<'_>],
    ) -> Result<(), Error> {
        let _scoped_wake_guard = WakeGuard::new(PowerMode::Sleep);

        let address = addr.into();
        let timeout = self.timeout();

        // Group consecutive operations of the same type
        let mut op_idx = 0;
        let mut is_first_group = true;

        while op_idx < operations.len() {
            // Determine the type of current group and find all consecutive operations of same type
            let is_read = matches!(operations[op_idx], Operation::Read(_));
            let group_start = op_idx;

            // Find end of this group (consecutive operations of same type)
            while op_idx < operations.len() && matches!(operations[op_idx], Operation::Read(_)) == is_read {
                op_idx += 1;
            }
            let group_end = op_idx;
            let is_last_group = op_idx >= operations.len();

            // Execute this group of operations
            if is_read {
                self.execute_read_group_async(
                    address,
                    &mut operations[group_start..group_end],
                    is_first_group,
                    is_last_group,
                    timeout,
                )
                .await?;
            } else {
                self.execute_write_group_async(
                    address,
                    &operations[group_start..group_end],
                    is_first_group,
                    is_last_group,
                    timeout,
                )
                .await?;
            }

            is_first_group = false;
        }

        Ok(())
    }

    async fn execute_write_group_async(
        &mut self,
        address: Address,
        operations: &[Operation<'_>],
        is_first_group: bool,
        is_last_group: bool,
        timeout: Timeout,
    ) -> Result<(), Error> {
        // Calculate total bytes across all operations in this group
        let total_bytes = Self::total_operation_bytes(operations);

        if total_bytes == 0 {
            // Handle empty write group
            Self::master_write_async(self.info, address, 0, Stop::Software, false, !is_first_group, timeout).await?;
            if is_last_group {
                self.wait_tc_async(timeout).await?;
                self.master_stop();
                self.wait_stop_async(timeout).await?;
            } else {
                self.wait_tc_async(timeout).await?;
            }
            return Ok(());
        }

        // Collect all write buffers
        let mut write_buffers: heapless::Vec<&[u8], 16> = heapless::Vec::new();
        for operation in operations {
            if let Operation::Write(buffer) = operation
                && !buffer.is_empty()
            {
                let _ = write_buffers.push(buffer);
            }
        }

        if write_buffers.is_empty() {
            return Ok(());
        }

        // Send each buffer using DMA
        let num_buffers = write_buffers.len();
        for (idx, buffer) in write_buffers.iter().enumerate() {
            let is_first_buffer = idx == 0;
            let is_last_buffer = idx == num_buffers - 1;

            let fut = self.write_dma_internal(
                address,
                buffer,
                is_first_buffer,                    // first_slice
                is_last_buffer,                     // last_slice
                is_last_buffer && is_last_group,    // send_stop
                is_first_buffer && !is_first_group, // restart (only for first buffer if not first group)
                timeout,
            );
            timeout.with(fut).await?;
        }

        Ok(())
    }

    async fn execute_read_group_async(
        &mut self,
        address: Address,
        operations: &mut [Operation<'_>],
        is_first_group: bool,
        is_last_group: bool,
        timeout: Timeout,
    ) -> Result<(), Error> {
        // Calculate total bytes across all operations in this group
        let total_bytes = Self::total_operation_bytes(operations);

        if total_bytes == 0 {
            // Handle empty read group
            Self::master_read_async(
                self.info,
                address,
                0,
                if is_last_group { Stop::Automatic } else { Stop::Software },
                false, // reload
                !is_first_group,
                timeout,
            )
            .await?;
            if is_last_group {
                self.wait_stop_async(timeout).await?;
            } else {
                self.wait_tc_async(timeout).await?;
            }
            return Ok(());
        }

        if self.rx_dma.is_none() {
            return timeout
                .with(self.read_group_irq(address, operations, is_first_group, is_last_group, timeout))
                .await;
        }

        // Use DMA for read operations - need to handle multiple buffers
        let restart = !is_first_group;
        let mut total_remaining = total_bytes;
        let mut is_first_in_group = true;

        for operation in operations {
            if let Operation::Read(buffer) = operation {
                if buffer.is_empty() {
                    // Skip empty buffers
                    continue;
                }

                let buf_len = buffer.len();
                total_remaining -= buf_len;
                let is_last_in_group = total_remaining == 0;

                // Perform DMA read
                if is_first_in_group {
                    // First buffer: use read_dma_internal which handles restart properly
                    // Only use Automatic stop if this is the last buffer in the last group
                    let stop_mode = if is_last_group && is_last_in_group {
                        Stop::Automatic
                    } else {
                        Stop::Software
                    };

                    // We need a custom DMA read that respects our stop mode
                    self.read_dma_group_internal(address, buffer, restart, stop_mode, timeout)
                        .await?;
                    is_first_in_group = false;
                } else {
                    // Subsequent buffers: need to reload and continue
                    let stop_mode = if is_last_group && is_last_in_group {
                        Stop::Automatic
                    } else {
                        Stop::Software
                    };

                    self.read_dma_group_internal(
                        address, buffer, false, // no restart for subsequent buffers in same group
                        stop_mode, timeout,
                    )
                    .await?;
                }
            }
        }

        // Wait for transfer to complete
        if is_last_group {
            self.wait_stop_async(timeout).await?;
        }

        Ok(())
    }

    /// Internal DMA read helper for transaction groups
    async fn read_dma_group_internal(
        &mut self,
        address: Address,
        buffer: &mut [u8],
        restart: bool,
        stop_mode: Stop,
        timeout: Timeout,
    ) -> Result<(), Error> {
        let total_len = buffer.len();

        // SAFETY: the DMA channel is not used for anything else until `dma_transfer` is dropped.
        let dma_transfer = unsafe {
            let regs = self.info.regs;
            regs.cr1().modify(|w| {
                w.set_rxdmaen(true);
                w.set_tcie(true);
                w.set_nackie(true);
                w.set_errie(true);
            });
            let src = regs.rxdr().as_ptr() as *mut u8;

            self.rx_dma
                .as_ref()
                .unwrap()
                .clone_unchecked()
                .read(src, buffer, Default::default())
                .unchecked_extend_lifetime()
        };

        let on_drop = DropGuard::new((), |()| {
            let regs = self.info.regs;
            let isr = regs.isr().read();
            regs.cr1().modify(|w| {
                w.set_rxdmaen(false);
                w.set_tcie(false);
                w.set_nackie(false);
                w.set_errie(false);
            });
            regs.icr().write(|w| {
                w.set_nackcf(true);
                w.set_berrcf(true);
                w.set_arlocf(true);
                w.set_ovrcf(true);
            });
            if isr.berr() || isr.arlo() {
                regs.cr1().modify(|w| w.set_pe(false));
                while regs.cr1().read().pe() {}
                regs.cr1().modify(|w| w.set_pe(true));
            }
        });

        // Surface any error left over from a previous transfer before initiating.
        Self::error_flags(&self.info.regs.isr().read())?;

        // Initiate the transfer before entering the interrupt-driven poll loop. The
        // wait for a previous START to clear yields to other tasks instead of
        // spinning (https://github.com/embassy-rs/embassy/issues/7052).
        Self::master_read_async(
            self.info,
            address,
            total_len.min(255),
            stop_mode,
            total_len > 255, // reload
            restart,
            timeout,
        )
        .await?;

        // Set up the next chunk every time the previous one completes. Each
        // `reload_async` waits (interrupt-driven, via TCIE) for the TCR of the
        // previous chunk and is bounded by `timeout`.
        let mut remaining_len = total_len;
        while remaining_len > 255 {
            let rest = remaining_len - 255;
            let last_piece = rest <= 255;
            self.reload_async(rest.min(255), !last_piece, stop_mode, timeout)
                .await?;
            if last_piece {
                break;
            }
            remaining_len = rest;
        }

        // A NACK mid-transfer stalls the DMA, so watch error flags to surface the
        // real error instead of letting the outer timeout fire.
        self.dma_transfer_with_errors(dma_transfer, timeout).await?;
        drop(on_drop);

        Ok(())
    }

    /// [`I2c::execute_read_group_async`] for a driver without an RX DMA channel, for a group with
    /// at least one byte to read. The group's buffers are one continuous read, as in
    /// [`I2c::execute_read_group`].
    async fn read_group_irq(
        &mut self,
        address: Address,
        operations: &mut [Operation<'_>],
        is_first_group: bool,
        is_last_group: bool,
        timeout: Timeout,
    ) -> Result<(), Error> {
        let regs = self.info.regs;
        let _on_drop = DropGuard::new((), |()| Self::finish_irq_transfer(regs));

        // Surface any error left over from a previous transfer before initiating.
        Self::error_flags(&regs.isr().read())?;

        let mut remaining = Self::total_operation_bytes(operations);
        let mut first_chunk = true;

        for operation in operations {
            let Operation::Read(buffer) = operation else {
                continue;
            };
            for chunk in buffer.chunks_mut(255) {
                remaining -= chunk.len();
                let last_chunk = remaining == 0;
                let stop = if is_last_group && last_chunk {
                    Stop::Automatic
                } else {
                    Stop::Software
                };

                if first_chunk {
                    // A group after the first starts with a repeated START.
                    Self::master_read_async(
                        self.info,
                        address,
                        chunk.len(),
                        stop,
                        !last_chunk,
                        !is_first_group,
                        timeout,
                    )
                    .await?;
                    first_chunk = false;
                } else {
                    self.reload_async(chunk.len(), !last_chunk, stop, timeout).await?;
                }
                self.read_chunk_async(chunk, timeout).await?;
            }
        }

        // A group that is not the last ends in a repeated START, which the next group issues.
        if is_last_group {
            self.wait_stop_async(timeout).await?;
        }

        Ok(())
    }
}

impl<'d, M: Mode> I2c<'d, M, Master> {
    /// Configure the I2C driver for slave operations, allowing for the driver to be used as a slave and a master (multimaster)
    pub fn into_slave_multimaster(self, slave_addr_config: SlaveAddrConfig) -> I2c<'d, M, MultiMaster> {
        let mut slave = I2c {
            info: self.info,
            state: self.state,
            kernel_clock: self.kernel_clock,
            tx_dma: self.tx_dma,
            rx_dma: self.rx_dma,
            #[cfg(feature = "time")]
            timeout: self.timeout,
            _marker: PhantomData,
            _marker2: PhantomData,
            _drop_guard: self._drop_guard,
        };
        slave.init_slave(slave_addr_config);
        slave
    }
}

impl<'d, M: Mode> I2c<'d, M, MultiMaster> {
    pub(crate) fn init_slave(&mut self, config: SlaveAddrConfig) {
        self.info.regs.cr1().modify(|reg| {
            reg.set_pe(false);
        });

        self.info.regs.cr1().modify(|reg| {
            reg.set_nostretch(false);
            reg.set_gcen(config.general_call);
            reg.set_sbc(true);
            reg.set_pe(true);
        });

        self.reconfigure_addresses(config.addr);
    }

    /// Configure the slave address.
    pub fn reconfigure_addresses(&mut self, addresses: OwnAddresses) {
        match addresses {
            OwnAddresses::OA1(oa1) => self.configure_oa1(oa1),
            OwnAddresses::OA2(oa2) => self.configure_oa2(oa2),
            OwnAddresses::Both { oa1, oa2 } => {
                self.configure_oa1(oa1);
                self.configure_oa2(oa2);
            }
        }
    }

    fn configure_oa1(&mut self, oa1: Address) {
        self.info.regs.oar1().write(|reg| reg.set_oa1en(false));
        match oa1 {
            Address::SevenBit(addr) => self.info.regs.oar1().write(|reg| {
                reg.set_oa1((addr << 1) as u16);
                reg.set_oa1mode(Addmode::Bit7);
                reg.set_oa1en(true);
            }),
            Address::TenBit(addr) => self.info.regs.oar1().write(|reg| {
                reg.set_oa1(addr);
                reg.set_oa1mode(Addmode::Bit10);
                reg.set_oa1en(true);
            }),
        }
    }

    fn configure_oa2(&mut self, oa2: OA2) {
        self.info.regs.oar2().write(|reg| reg.set_oa2en(false));
        self.info.regs.oar2().write(|reg| {
            reg.set_oa2msk(oa2.mask.into());
            reg.set_oa2(oa2.addr);
            reg.set_oa2en(true);
        });
    }

    fn determine_matched_address(&self) -> Result<Address, Error> {
        let matched = self.info.regs.isr().read().addcode();

        if matched >> 2 == 0b11110 {
            let address = self.info.regs.oar1().read().oa1();
            Ok(Address::TenBit(address))
        } else {
            Ok(Address::SevenBit(matched))
        }
    }
}

impl<'d, M: Mode> I2c<'d, M, MultiMaster> {
    /// # Safety
    /// This function will clear the address flag which will stop the clock stretching.
    /// This should only be done after the dma transfer has been set up.
    fn slave_start(info: &'static Info, length: usize, reload: bool) {
        assert!(length < 256);

        let reload = if reload {
            i2c::vals::Reload::NotCompleted
        } else {
            i2c::vals::Reload::Completed
        };

        info.regs.cr2().modify(|w| {
            w.set_nbytes(length as u8);
            w.set_reload(reload);
        });

        // clear the address flag, will stop the clock stretching.
        // this should only be done after the dma transfer has been set up.
        info.regs.icr().write(|reg| reg.set_addrcf(true));
        trace!("ADDRCF cleared (ADDR interrupt enabled, clock stretching ended)");
    }

    /// Drains excess bytes from RXDR until STOP is received.
    /// Returns the number of bytes discarded.
    fn drain_rxdr_until_stop(&self, timeout: Timeout) -> Result<usize, Error> {
        let mut discarded = 0;
        loop {
            let isr = self.info.regs.isr().read();

            // Check for errors first
            self.error_occurred(&isr, timeout)?;

            if isr.stopf() {
                self.info.regs.icr().write(|w| w.set_stopcf(true));
                if discarded > 0 {
                    trace!("Drained {} excess bytes", discarded);
                }
                return Ok(discarded);
            }

            if isr.addr() {
                // New START received (repeated start) - don't clear ADDR, let listen() handle it
                trace!("New START during drain, ending receive");
                return Ok(discarded);
            }

            if isr.rxne() {
                let _ = self.info.regs.rxdr().read().rxdata();
                discarded += 1;
            }

            timeout.check()?;
        }
    }

    // A blocking read operation for slave mode.
    // Receives data into the provided buffer. If the master sends more data than the buffer
    // can hold, excess bytes are acknowledged but discarded.
    fn slave_read_internal(&self, read: &mut [u8], timeout: Timeout) -> Result<usize, Error> {
        if read.is_empty() {
            // No chunks means the loop below never runs, so slave_start would never be
            // reached and ADDR would stay set — holding SCL low and wedging the bus for
            // every device on it. Clear it here, then let the drain wait out the frame.
            trace!("--- Slave RX zero-length, releasing clock stretch");
            Self::slave_start(self.info, 0, false);
            self.drain_rxdr_until_stop(timeout)?;
            return Ok(0);
        }

        let completed_chunks = read.len() / 255;
        let total_chunks = if completed_chunks * 255 == read.len() {
            completed_chunks
        } else {
            completed_chunks + 1
        };
        let last_chunk_idx = total_chunks.saturating_sub(1);
        let mut received = 0;
        let mut stop_received = false;

        'chunks: for (number, chunk) in read.chunks_mut(255).enumerate() {
            trace!(
                "--- Slave RX transmission start - chunk: {}, expected (max) size: {}",
                number,
                chunk.len()
            );

            // Check if STOP is pending before starting/reloading a new chunk
            if number != 0 && self.info.regs.isr().read().stopf() {
                trace!("STOP detected before chunk {}, ending receive", number);
                stop_received = true;
                break;
            }

            if number == 0 {
                Self::slave_start(self.info, chunk.len(), number != last_chunk_idx);
            } else {
                Self::reload(
                    self.info,
                    chunk.len(),
                    number != last_chunk_idx,
                    Stop::Software,
                    timeout,
                )?;
            }

            for (index, byte) in chunk.iter_mut().enumerate() {
                // Wait until we have received something
                match self.wait_rxne(timeout) {
                    Ok(ReceiveResult::StopReceived) => {
                        trace!("STOP received at byte {} of chunk {}", index, number);
                        stop_received = true;
                        break 'chunks;
                    }
                    Ok(ReceiveResult::NewStart) => {
                        trace!("--- Slave RX transmission end (new START)");
                        return Ok(received);
                    }
                    Ok(ReceiveResult::DataAvailable) => {
                        *byte = self.info.regs.rxdr().read().rxdata();
                        received += 1;
                        trace!("Slave RX data {}: {:#04x}", received - 1, byte);
                    }
                    Err(e) => return Err(e),
                };
            }
        }

        // If we haven't seen STOP yet, drain any excess bytes the master might send
        if !stop_received {
            self.drain_rxdr_until_stop(timeout)?;
        } else {
            // Clear the STOP flag if we detected it during receive
            self.info.regs.icr().write(|w| w.set_stopcf(true));
        }

        trace!("--- Slave RX transmission end, received {} bytes", received);
        Ok(received)
    }

    // A blocking write operation for slave mode.
    // Transmits data to the master. Returns SendStatus indicating whether all bytes were sent
    // or if the master terminated early (sent NACK before all data was transmitted).
    fn slave_write_internal(&mut self, write: &[u8], timeout: Timeout) -> Result<SendStatus, Error> {
        let total_len = write.len();
        let completed_chunks = total_len / 255;
        let total_chunks = if completed_chunks * 255 == total_len {
            completed_chunks
        } else {
            completed_chunks + 1
        };
        let last_chunk_idx = total_chunks.saturating_sub(1);
        let mut bytes_sent = 0;

        for (number, chunk) in write.chunks(255).enumerate() {
            trace!(
                "--- Slave TX transmission start - chunk: {}, size: {}",
                number,
                chunk.len()
            );
            if number == 0 {
                Self::slave_start(self.info, chunk.len(), number != last_chunk_idx);
            } else {
                Self::reload(
                    self.info,
                    chunk.len(),
                    number != last_chunk_idx,
                    Stop::Software,
                    timeout,
                )?;
            }

            for (index, byte) in chunk.iter().enumerate() {
                // Check for NACK before waiting - master may have terminated early
                let isr = self.info.regs.isr().read();
                if isr.nackf() {
                    trace!("NACK received at byte {} of chunk {}", index, number);
                    self.info.regs.icr().write(|reg| reg.set_nackcf(true));
                    self.flush_txdr();
                    self.wait_stop_or_err(timeout)?;
                    let leftover = total_len - bytes_sent;
                    trace!("--- Slave TX transmission end (early NACK), {} bytes unsent", leftover);
                    return Ok(SendStatus::LeftoverBytes(leftover));
                }

                // Wait until we are allowed to send data
                // (START has been ACKed or last byte went through)
                match self.wait_txis_or_nack(timeout) {
                    Ok(true) => {
                        // TXIS - ready to send
                        trace!("Slave TX data {}: {:#04x}", bytes_sent, byte);
                        self.info.regs.txdr().write(|w| w.set_txdata(*byte));
                        bytes_sent += 1;
                    }
                    Ok(false) => {
                        // NACK - master terminated early
                        self.flush_txdr();
                        self.wait_stop_or_err(timeout)?;
                        let leftover = total_len - bytes_sent;
                        trace!("--- Slave TX transmission end (early NACK), {} bytes unsent", leftover);
                        return Ok(SendStatus::LeftoverBytes(leftover));
                    }
                    Err(e) => return Err(e),
                }
            }
        }

        // All bytes sent, wait for final NACK from master
        self.wait_af(timeout)?;
        self.flush_txdr();
        self.wait_stop_or_err(timeout)?;

        trace!("--- Slave TX transmission end, all {} bytes sent", bytes_sent);
        Ok(SendStatus::Done)
    }

    /// Listen for incoming I2C messages.
    ///
    /// This method blocks until the slave address is matched by a master.
    pub fn blocking_listen(&mut self) -> Result<SlaveCommand, Error> {
        let timeout = self.timeout();

        loop {
            let isr = self.info.regs.isr().read();
            if isr.addr() {
                break;
            }
            timeout.check()?;
        }

        trace!("ADDR triggered (address match)");

        // we do not clear the address flag here as it will be cleared by the dma read/write
        // if we clear it here the clock stretching will stop and the master will read in data before the slave is ready to send it
        self.slave_command()
    }

    /// Determine the received slave command.
    fn slave_command(&self) -> Result<SlaveCommand, Error> {
        let isr = self.info.regs.isr().read();

        match isr.dir() {
            i2c::vals::Dir::Write => {
                trace!("DIR: write");
                Ok(SlaveCommand {
                    kind: SlaveCommandKind::Write,
                    address: self.determine_matched_address()?,
                })
            }
            i2c::vals::Dir::Read => {
                trace!("DIR: read");
                Ok(SlaveCommand {
                    kind: SlaveCommandKind::Read,
                    address: self.determine_matched_address()?,
                })
            }
        }
    }

    /// Respond to a write command by receiving data from the master.
    ///
    /// Receives up to `buffer.len()` bytes from the master into the provided buffer.
    /// If the master sends more data than the buffer can hold, excess bytes are
    /// acknowledged but discarded.
    ///
    /// An empty `buffer` accepts zero bytes: the address phase is acknowledged and the
    /// transfer ends at the master's STOP or repeated START. This is what a master's
    /// zero-length write (a bus-scan address probe) looks like from the slave side.
    ///
    /// Returns the number of bytes actually stored in `buffer`.
    pub fn blocking_respond_to_write(&self, buffer: &mut [u8]) -> Result<usize, Error> {
        let timeout = self.timeout();
        self.slave_read_internal(buffer, timeout)
    }

    /// Respond to a read command by transmitting data to the master.
    ///
    /// Transmits the provided data to the master. The master controls how many bytes
    /// it reads by sending a NACK after the last byte it wants.
    ///
    /// An empty `write` means "nothing to send", which I2C cannot express: having ACKed an
    /// address with R=1 the slave is the transmitter and must drive a byte. It therefore
    /// sends [`SLAVE_READ_FILLER`] and reports [`SendStatus::Done`]. See that constant for
    /// why the filler is `0xFF`.
    ///
    /// Returns [`SendStatus::Done`] if all bytes were sent, or [`SendStatus::LeftoverBytes`]
    /// if the master ended the transfer early (sent NACK before all data was transmitted).
    pub fn blocking_respond_to_read(&mut self, write: &[u8]) -> Result<SendStatus, Error> {
        let timeout = self.timeout();
        if write.is_empty() {
            // Untransmitted filler is not something the caller can act on, so normalise
            // whatever the master took to Done.
            return self
                .slave_write_internal(&SLAVE_READ_FILLER, timeout)
                .map(|_| SendStatus::Done);
        }
        self.slave_write_internal(write, timeout)
    }
}

impl<'d> I2c<'d, Async, MultiMaster> {
    /// Listen for incoming I2C messages.
    ///
    /// The listen method is an asynchronous method but it does not require DMA to be asynchronous.
    pub async fn listen(&mut self) -> Result<SlaveCommand, Error> {
        let _scoped_wake_guard = WakeGuard::new(PowerMode::Sleep);
        let state = self.state;
        self.info.regs.cr1().set_bits(|reg| {
            reg.set_addrie(true);
            trace!("Enable ADDRIE");
        });

        poll_fn(|cx| {
            state.waker.register(cx.waker());
            let isr = self.info.regs.isr().read();
            if !isr.addr() {
                Poll::Pending
            } else {
                trace!("ADDR triggered (address match)");
                // we do not clear the address flag here as it will be cleared by the dma read/write
                // if we clear it here the clock stretching will stop and the master will read in data before the slave is ready to send it
                Poll::Ready(self.slave_command())
            }
        })
        .await
    }

    /// Listen for incoming I2C messages in low power mode (STOP1 mode).
    ///
    /// The listen method is an asynchronous method but it does not require DMA to be asynchronous.
    /// I2C clock should be set to appropriate clock so it can be awaken (e.g. HSI).
    /// Some instances of I2C don't support this feature, refer to datasheet.
    /// If unsupported instance is used, it will panic or never wake up.
    #[cfg(feature = "low-power")]
    pub async fn listen_low_power(&mut self) -> Result<SlaveCommand, Error> {
        let state = self.state;
        let mode = self.info.rcc.active_mode();
        assert!(
            mode != PowerMode::Sleep,
            "this I2C instance can't wake the chip from Stop with its current kernel clock (use HSI)"
        );
        let _wake_guard = WakeGuard::new(mode);
        self.info.regs.cr1().set_bits(|reg| {
            reg.set_wupen(true);
            reg.set_addrie(true);
            trace!("Enable WUPEN & ADDRIE");
        });
        debug_assert!(
            // WUPEN of unsupported instance will read 0. or it was set to 0 by ISR.
            self.info.regs.cr1().read().wupen() || self.info.regs.isr().read().addr(),
            "this I2C instance does not support wakeup from Stop mode"
        );

        // Disarm the wake-up if the future is dropped before the address match.
        let info = self.info;
        let _on_drop = DropGuard::new((), move |()| {
            info.regs.cr1().modify(|w| {
                w.set_wupen(false);
                w.set_addrie(false);
            });
        });

        poll_fn(|cx| {
            state.waker.register(cx.waker());
            let isr = self.info.regs.isr().read();
            if !isr.addr() {
                Poll::Pending
            } else {
                trace!("ADDR triggered (address match)");
                Poll::Ready(self.slave_command())
            }
        })
        .await
    }

    /// Respond to a write command by receiving data from the master.
    ///
    /// Receives up to `buffer.len()` bytes from the master into the provided buffer.
    /// If the master sends more data than the buffer can hold, excess bytes are
    /// acknowledged but discarded.
    ///
    /// An empty `buffer` accepts zero bytes: the address phase is acknowledged and the
    /// transfer ends at the master's STOP or repeated START. This is what a master's
    /// zero-length write (a bus-scan address probe) looks like from the slave side.
    ///
    /// Returns the number of bytes actually stored in `buffer`.
    pub async fn respond_to_write(&mut self, buffer: &mut [u8]) -> Result<usize, Error> {
        let _scoped_wake_guard = WakeGuard::new(PowerMode::Sleep);
        let timeout = self.timeout();
        timeout.with(self.read_dma_internal_slave(buffer, timeout)).await
    }

    /// Respond to a read request from an I2C master.
    ///
    /// An empty `write` means "nothing to send", which I2C cannot express: having ACKed an
    /// address with R=1 the slave is the transmitter and must drive a byte. It therefore
    /// sends [`SLAVE_READ_FILLER`] and reports [`SendStatus::Done`]. See that constant for
    /// why the filler is `0xFF`.
    pub async fn respond_to_read(&mut self, write: &[u8]) -> Result<SendStatus, Error> {
        let _scoped_wake_guard = WakeGuard::new(PowerMode::Sleep);
        let timeout = self.timeout();
        if write.is_empty() {
            // Untransmitted filler is not something the caller can act on, so normalise
            // whatever the master took to Done.
            return timeout
                .with(self.write_dma_internal_slave(&SLAVE_READ_FILLER, timeout))
                .await
                .map(|_| SendStatus::Done);
        }
        timeout.with(self.write_dma_internal_slave(write, timeout)).await
    }

    // for data reception in slave mode
    //
    // returns the total number of bytes received (stored in buffer)
    // If master sends more data than buffer can hold, excess bytes are drained and discarded.
    async fn read_dma_internal_slave(&mut self, buffer: &mut [u8], timeout: Timeout) -> Result<usize, Error> {
        if self.rx_dma.is_none() {
            return self.read_irq_internal_slave(buffer, timeout).await;
        }

        let total_len = buffer.len();
        let mut remaining_len = total_len;

        let regs = self.info.regs;

        if total_len == 0 {
            // Nothing to receive, so no DMA — a zero-length transfer would trip
            // `assert!(mem_len > 0)` in the DMA layer. Clear ADDR to release the clock
            // stretch, then wait out the frame; leaving ADDR set would wedge the bus.
            trace!("--- Slave RX zero-length, releasing clock stretch");
            Self::slave_start(self.info, 0, false);

            let state = self.state;
            regs.cr1().modify(|w| {
                w.set_stopie(true);
                w.set_addrie(true);
            });
            let on_drop = DropGuard::new((), |()| {
                regs.cr1().modify(|w| {
                    w.set_stopie(false);
                    w.set_addrie(false);
                });
            });

            let result = poll_fn(|cx| {
                state.waker.register(cx.waker());

                let isr = regs.isr().read();
                if isr.stopf() {
                    regs.icr().write(|w| w.set_stopcf(true));
                    return Poll::Ready(Ok(0));
                }
                if isr.addr() {
                    // Repeated START — leave ADDR set for the next listen() to pick up.
                    return Poll::Ready(Ok(0));
                }
                if isr.rxne() {
                    // The caller asked for no data but the master sent some anyway. RXDR must
                    // be drained: while a received byte sits unread the hardware stretches SCL
                    // to avoid an overrun, so the master could never reach the STOP we are
                    // waiting for. Same reason blocking uses drain_rxdr_until_stop.
                    let _ = regs.rxdr().read().rxdata();
                    cx.waker().wake_by_ref();
                    return Poll::Pending;
                }
                // Re-enable in case the interrupt handler disabled them on a spurious wake.
                regs.cr1().modify(|w| {
                    w.set_stopie(true);
                    w.set_addrie(true);
                });
                Poll::Pending
            });

            let out = timeout.with(result).await;
            drop(on_drop);
            return out;
        }

        // SAFETY: the DMA channel is not used for anything else until `dma_transfer` is dropped.
        let mut dma_transfer = unsafe {
            regs.cr1().modify(|w| {
                w.set_rxdmaen(true);
                w.set_stopie(true);
                w.set_tcie(true);
                w.set_addrie(true); // Enable to detect RESTART condition
            });
            let src = regs.rxdr().as_ptr() as *mut u8;

            self.rx_dma
                .as_ref()
                .unwrap()
                .clone_unchecked()
                .read(src, buffer, Default::default())
                .unchecked_extend_lifetime()
        };

        let state = self.state;

        let on_drop = DropGuard::new((), |()| {
            regs.cr1().modify(|w| {
                w.set_rxdmaen(false);
                w.set_stopie(false);
                w.set_tcie(false);
                w.set_addrie(false);
            });
        });

        // Track whether STOP was received during DMA transfer
        let mut stop_received = false;

        let total_received = poll_fn(|cx| {
            state.waker.register(cx.waker());

            let isr = regs.isr().read();
            // Check for STOP first - master may have finished early
            if isr.stopf() {
                remaining_len = remaining_len.saturating_add(dma_transfer.get_remaining_transfers() as usize);
                regs.icr().write(|reg| reg.set_stopcf(true));
                stop_received = true;
                return Poll::Ready(Ok(total_len - remaining_len));
            }

            // Check for ADDR - indicates a RESTART condition (master sending new command)
            // This happens in write_read transactions where master writes, then RESTARTs to read
            // Don't clear ADDR flag - let listen() handle the new command
            if isr.addr() && remaining_len != total_len {
                // Only treat as RESTART if we've started receiving (remaining_len != total_len)
                trace!("RESTART detected during slave receive");
                remaining_len = remaining_len.saturating_add(dma_transfer.get_remaining_transfers() as usize);
                stop_received = true; // Prevent drain_rxdr_until_stop from running
                return Poll::Ready(Ok(total_len - remaining_len));
            }

            if remaining_len == total_len {
                Self::slave_start(self.info, total_len.min(255), total_len > 255);
                remaining_len = remaining_len.saturating_sub(255);
                // Re-enable interrupts that were disabled by the interrupt handler
                regs.cr1().modify(|w| {
                    w.set_tcie(true);
                    w.set_stopie(true);
                    w.set_addrie(true);
                });
                Poll::Pending
            } else if isr.tcr() {
                // Transfer Complete Reload - need to set up next chunk
                let is_last_slice = remaining_len <= 255;
                if let Err(e) = Self::reload(
                    self.info,
                    remaining_len.min(255),
                    !is_last_slice,
                    Stop::Software,
                    timeout,
                ) {
                    return Poll::Ready(Err(e));
                }
                remaining_len = remaining_len.saturating_sub(255);
                regs.cr1().modify(|w| {
                    w.set_tcie(true);
                    w.set_stopie(true);
                    w.set_addrie(true);
                });
                Poll::Pending
            } else if isr.tc() || dma_transfer.get_remaining_transfers() == 0 {
                // Buffer is full - either TC fired or DMA completed all transfers.
                // Note: TC is primarily a master mode flag; in slave mode we rely on DMA completion.
                // Master may still be sending more data; we'll drain excess after returning.
                Poll::Ready(Ok(total_len))
            } else {
                // No relevant flag set - re-enable interrupts in case they were
                // disabled by the interrupt handler during a spurious wake
                regs.cr1().modify(|w| {
                    w.set_tcie(true);
                    w.set_stopie(true);
                    w.set_addrie(true);
                });
                Poll::Pending
            }
        })
        .await?;

        dma_transfer.request_pause();
        dma_transfer.await;

        // Disable DMA before potentially draining
        regs.cr1().modify(|w| w.set_rxdmaen(false));

        drop(on_drop);

        // If STOP wasn't received during DMA, we need to drain any excess bytes
        // the master might be sending
        if !stop_received {
            self.drain_rxdr_until_stop_async(timeout).await?;
        }

        Ok(total_received)
    }

    async fn write_dma_internal_slave(&mut self, buffer: &[u8], timeout: Timeout) -> Result<SendStatus, Error> {
        if self.tx_dma.is_none() {
            return self.write_irq_internal_slave(buffer, timeout).await;
        }

        let total_len = buffer.len();
        let mut remaining_len = total_len;

        // SAFETY: the DMA channel is not used for anything else until `dma_transfer` is dropped.
        let mut dma_transfer = unsafe {
            let regs = self.info.regs;
            regs.cr1().modify(|w| {
                w.set_txdmaen(true);
                w.set_stopie(true);
                w.set_tcie(true);
                w.set_addrie(true); // Enable to detect RESTART condition
            });
            let dst = regs.txdr().as_ptr() as *mut u8;

            self.tx_dma
                .as_ref()
                .unwrap()
                .clone_unchecked()
                .write(buffer, dst, Default::default())
                .unchecked_extend_lifetime()
        };

        let on_drop = DropGuard::new((), |()| {
            let regs = self.info.regs;
            regs.cr1().modify(|w| {
                w.set_txdmaen(false);
                w.set_stopie(false);
                w.set_tcie(false);
                w.set_addrie(false);
            });
            regs.isr().write(|w| w.set_txe(true));
        });

        let state = self.state;

        let size = poll_fn(|cx| {
            state.waker.register(cx.waker());

            let isr = self.info.regs.isr().read();

            if remaining_len == total_len {
                Self::slave_start(self.info, total_len.min(255), total_len > 255);
                remaining_len = remaining_len.saturating_sub(255);
                self.info.regs.cr1().modify(|w| {
                    w.set_tcie(true);
                    w.set_stopie(true);
                    w.set_addrie(true);
                });
                Poll::Pending
            } else if isr.tcr() {
                let is_last_slice = remaining_len <= 255;
                if let Err(e) = Self::reload(
                    self.info,
                    remaining_len.min(255),
                    !is_last_slice,
                    Stop::Software,
                    timeout,
                ) {
                    return Poll::Ready(Err(e));
                }
                remaining_len = remaining_len.saturating_sub(255);
                self.info.regs.cr1().modify(|w| {
                    w.set_tcie(true);
                    w.set_stopie(true);
                    w.set_addrie(true);
                });
                Poll::Pending
            } else if isr.berr() {
                // BERR: misplaced START — the master issued a RESTART while we were
                // transmitting. ERRIE is not enabled on this path, so BERR does not wake us
                // by itself; we are woken by ADDR (which the hardware sets at the same time)
                // and clear BERR here so it does not leak into the next transaction.
                // Do NOT clear ADDR — listen() polls that flag to pick up the new address
                // that followed the RESTART.
                self.info.regs.icr().write(|w| w.set_berrcf(true));
                let mut leftover = dma_transfer.get_remaining_transfers() as usize;
                if !self.info.regs.isr().read().txe() {
                    leftover = leftover.saturating_add(1);
                }
                remaining_len = remaining_len.saturating_add(leftover);
                if remaining_len > 0 {
                    dma_transfer.request_pause();
                    Poll::Ready(Ok(SendStatus::LeftoverBytes(remaining_len)))
                } else {
                    Poll::Ready(Ok(SendStatus::Done))
                }
            } else if isr.addr() && remaining_len != total_len {
                // ADDR while transmitting: RESTART with a new address, on chips where BERR was
                // not also set. The remaining_len != total_len guard mirrors
                // read_dma_internal_slave: ADDR is still set from the listen() that got us here
                // until slave_start clears it, so this must not fire before the transfer starts.
                // Do NOT clear ADDR — let listen() handle the new transaction.
                let mut leftover = dma_transfer.get_remaining_transfers() as usize;
                if !self.info.regs.isr().read().txe() {
                    leftover = leftover.saturating_add(1);
                }
                remaining_len = remaining_len.saturating_add(leftover);
                if remaining_len > 0 {
                    dma_transfer.request_pause();
                    Poll::Ready(Ok(SendStatus::LeftoverBytes(remaining_len)))
                } else {
                    Poll::Ready(Ok(SendStatus::Done))
                }
            } else if isr.stopf() {
                let mut leftover_bytes = dma_transfer.get_remaining_transfers();
                if !self.info.regs.isr().read().txe() {
                    leftover_bytes = leftover_bytes.saturating_add(1);
                }
                remaining_len = remaining_len.saturating_add(leftover_bytes as usize);
                // Clear both STOP and NACK flags - NACK is expected when master ends read
                self.info.regs.icr().write(|reg| {
                    reg.set_stopcf(true);
                    reg.set_nackcf(true);
                });
                if remaining_len > 0 {
                    dma_transfer.request_pause();
                    Poll::Ready(Ok(SendStatus::LeftoverBytes(remaining_len)))
                } else {
                    Poll::Ready(Ok(SendStatus::Done))
                }
            } else {
                // Re-enable interrupts in case they were disabled by spurious wake
                self.info.regs.cr1().modify(|w| {
                    w.set_tcie(true);
                    w.set_stopie(true);
                    w.set_addrie(true);
                });
                Poll::Pending
            }
        })
        .await?;

        dma_transfer.request_pause();
        dma_transfer.await;

        drop(on_drop);

        Ok(size)
    }

    /// Slave receive: sleeps until a byte is in RXDR, the master ended the transfer (STOP) or
    /// started a new one (ADDR).
    async fn wait_slave_rxne_async(&self, timeout: Timeout) -> Result<ReceiveResult, Error> {
        let isr = self
            .wait_isr(
                |w| {
                    w.set_rxie(true);
                    w.set_stopie(true);
                    w.set_addrie(true);
                    w.set_nackie(true);
                    w.set_errie(true);
                },
                |isr| (isr.rxne() || isr.stopf() || isr.addr() || Self::error_flags(&isr).is_err()).then_some(isr),
            )
            .await;
        self.error_occurred(&isr, timeout)?;

        if isr.stopf() {
            if self.info.regs.isr().read().rxne() {
                trace!("Data received with STOP.");
                Ok(ReceiveResult::DataAvailable)
            } else {
                trace!("STOP triggered without data.");
                Ok(ReceiveResult::StopReceived)
            }
        } else if isr.rxne() {
            Ok(ReceiveResult::DataAvailable)
        } else {
            // ADDR: START was sent again. Leave it set so `listen` can catch it.
            trace!("START when waiting for RXNE. Ending receive loop.");
            Ok(ReceiveResult::NewStart)
        }
    }

    /// [`I2c::read_dma_internal_slave`] for a driver without an RX DMA channel: the logic of
    /// [`I2c::slave_read_internal`], with every wait on an interrupt.
    async fn read_irq_internal_slave(&mut self, buffer: &mut [u8], timeout: Timeout) -> Result<usize, Error> {
        let regs = self.info.regs;
        let _on_drop = DropGuard::new((), |()| {
            regs.cr1().modify(|w| {
                w.set_rxie(false);
                w.set_tcie(false);
                w.set_stopie(false);
                w.set_addrie(false);
                w.set_nackie(false);
                w.set_errie(false);
            });
        });

        if buffer.is_empty() {
            // Release the clock stretch ADDR holds, then wait out the frame.
            trace!("--- Slave RX zero-length, releasing clock stretch");
            Self::slave_start(self.info, 0, false);
            self.drain_rxdr_until_stop_async(timeout).await?;
            return Ok(0);
        }

        let chunks = buffer.len().div_ceil(255);
        let mut received = 0;
        let mut stop_received = false;

        'chunks: for (number, chunk) in buffer.chunks_mut(255).enumerate() {
            let reload = number + 1 < chunks;
            if number == 0 {
                Self::slave_start(self.info, chunk.len(), reload);
            } else {
                // The master may have ended the transfer instead of sending another chunk.
                if regs.isr().read().stopf() {
                    stop_received = true;
                    break;
                }
                self.reload_async(chunk.len(), reload, Stop::Software, timeout).await?;
            }

            for byte in chunk {
                match self.wait_slave_rxne_async(timeout).await? {
                    ReceiveResult::DataAvailable => {
                        *byte = regs.rxdr().read().rxdata();
                        received += 1;
                    }
                    ReceiveResult::StopReceived => {
                        stop_received = true;
                        break 'chunks;
                    }
                    ReceiveResult::NewStart => return Ok(received),
                }
            }
        }

        if stop_received {
            regs.icr().write(|w| w.set_stopcf(true));
        } else {
            // The buffer is full: acknowledge and discard whatever the master still sends.
            self.drain_rxdr_until_stop_async(timeout).await?;
        }

        Ok(received)
    }

    /// [`I2c::write_dma_internal_slave`] for a driver without a TX DMA channel: the logic of
    /// [`I2c::slave_write_internal`], with every wait on an interrupt, and the leftover count the
    /// DMA path reports: the bytes the master did not clock out, including a byte loaded into TXDR
    /// that it never took.
    async fn write_irq_internal_slave(&mut self, buffer: &[u8], timeout: Timeout) -> Result<SendStatus, Error> {
        let regs = self.info.regs;
        let total_len = buffer.len();
        let _on_drop = DropGuard::new((), |()| {
            regs.cr1().modify(|w| {
                w.set_txie(false);
                w.set_tcie(false);
                w.set_stopie(false);
                w.set_addrie(false);
                w.set_nackie(false);
                w.set_errie(false);
            });
            regs.isr().write(|w| w.set_txe(true));
        });

        // The bytes NBYTES covers so far, and how many of them are in TXDR or gone.
        let mut programmed = total_len.min(255);
        let mut sent = 0;
        // The master NACKed a byte: it wants no more, and the transfer ends at STOP or a new START.
        let mut nacked = false;

        Self::slave_start(self.info, programmed, total_len > programmed);

        loop {
            let want_txis = !nacked && sent < programmed;
            let want_tcr = programmed < total_len;
            let isr = self
                .wait_isr(
                    |w| {
                        w.set_txie(want_txis);
                        w.set_tcie(want_tcr);
                        w.set_stopie(true);
                        w.set_addrie(true);
                        w.set_nackie(true);
                        w.set_errie(true);
                    },
                    |isr| {
                        (isr.stopf()
                            || isr.addr()
                            || isr.nackf()
                            || isr.berr()
                            || isr.arlo()
                            || isr.ovr()
                            || (want_txis && isr.txis())
                            || (want_tcr && isr.tcr()))
                        .then_some(isr)
                    },
                )
                .await;

            if isr.arlo() || isr.ovr() {
                // A NACK is how a master ends a read, not an error: keep it from `error_occurred`.
                let mut errors = isr;
                errors.set_nackf(false);
                errors.set_berr(false);
                self.error_occurred(&errors, timeout)?;
            }

            if isr.berr() {
                // BERR: misplaced START, the master issued a repeated START while we were
                // transmitting. ADDR is set with it; leave that for `listen`.
                regs.icr().write(|w| w.set_berrcf(true));
                break;
            }

            if isr.nackf() {
                regs.icr().write(|w| w.set_nackcf(true));
                nacked = true;
            }

            if isr.stopf() || isr.addr() {
                // The master is done. A STOP is cleared here; an ADDR is left for `listen`.
                regs.icr().write(|w| {
                    w.set_stopcf(isr.stopf());
                    w.set_nackcf(true);
                });
                break;
            }

            if want_tcr && isr.tcr() {
                let length = (total_len - programmed).min(255);
                Self::program_reload(self.info, length, total_len - programmed > length, Stop::Software);
                programmed += length;
            } else if want_txis && !nacked && isr.txis() {
                regs.txdr().write(|w| w.set_txdata(buffer[sent]));
                sent += 1;
            }
        }

        // A byte still in TXDR was loaded, but never went out on the wire.
        let in_txdr = usize::from(!regs.isr().read().txe());
        let leftover = total_len - sent.saturating_sub(in_txdr);
        if leftover > 0 {
            Ok(SendStatus::LeftoverBytes(leftover))
        } else {
            Ok(SendStatus::Done)
        }
    }
}

/// I2C Stop Configuration
///
/// Peripheral options for generating the STOP condition
#[derive(Copy, Clone, PartialEq)]
enum Stop {
    /// Software end mode: Must write register to generate STOP condition
    Software,
    /// Automatic end mode: A STOP condition is automatically generated once the
    /// configured number of bytes have been transferred
    Automatic,
}

impl Stop {
    fn autoend(&self) -> i2c::vals::Autoend {
        match self {
            Stop::Software => i2c::vals::Autoend::Software,
            Stop::Automatic => i2c::vals::Autoend::Automatic,
        }
    }
}

struct Timings {
    prescale: u8,
    scll: u8,
    sclh: u8,
    sdadel: u8,
    scldel: u8,
}

impl Timings {
    fn new(i2cclk: Hertz, frequency: Hertz) -> Self {
        let i2cclk = i2cclk.0;
        let frequency = frequency.0;
        // Refer to RM0433 Rev 7 Figure 539 for setup and hold timing:
        //
        // t_I2CCLK = 1 / PCLK1
        // t_PRESC  = (PRESC + 1) * t_I2CCLK
        // t_SCLL   = (SCLL + 1) * t_PRESC
        // t_SCLH   = (SCLH + 1) * t_PRESC
        //
        // t_SYNC1 + t_SYNC2 > 4 * t_I2CCLK
        // t_SCL ~= t_SYNC1 + t_SYNC2 + t_SCLL + t_SCLH
        let ratio = i2cclk / frequency;

        // For the standard-mode configuration method, we must have a ratio of 4
        // or higher
        assert!(ratio >= 4, "The I2C PCLK must be at least 4 times the bus frequency!");

        // SCLDEL must cover the maximum rise time plus the minimum data setup time of
        // the I2C-bus specification: 1250 ns in Standard-mode, 400 ns in Fast-mode and
        // 170 ns in Fast-mode Plus (RM0440, I2C timings). It is a 4-bit field, so the
        // prescaler must be large enough for 16 prescaled clocks to last that long.
        // SDADEL is rounded up below, so a larger prescaler does not shorten the data
        // hold time either.
        let setup_ns: u64 = match frequency {
            ..=100_000 => 1250,
            ..=400_000 => 400,
            ..=1_000_000 => 170,
            _ => 0,
        };
        let setup_presc = (u64::from(i2cclk) * setup_ns).div_ceil(16_000_000_000) as u32;

        let (presc_reg, scll, sclh, sdadel, scldel) = if frequency > 100_000 {
            // Fast-mode (Fm) or Fast-mode Plus (Fm+)
            // here we pick SCLL + 1 = 2 * (SCLH + 1)

            // Prescaler, 384 ticks for sclh/scll. Round up then subtract 1
            let presc_reg = ((ratio - 1) / 384) as u8;
            // ratio < 1200 by pclk 120MHz max., therefore presc < 16

            // Actual precale value selected
            let presc = (presc_reg + 1) as u32;

            let sclh = ((ratio / presc) - 3) / 3;
            let scll = (2 * (sclh + 1)) - 1;

            let (presc, sclh, scll) = Self::raise_presc(presc, setup_presc, sclh, scll);
            let presc_reg = (presc - 1) as u8;

            let (sdadel, scldel) = if frequency > 400_000 {
                // Fast-mode Plus (Fm+)
                assert!(i2cclk >= 17_000_000); // See table in datsheet

                let sdadel = (i2cclk / 8_000_000).div_ceil(presc);
                let scldel = i2cclk / 4_000_000 / presc - 1;

                (sdadel, scldel)
            } else {
                // Fast-mode (Fm)
                assert!(i2cclk >= 8_000_000); // See table in datsheet

                let sdadel = (i2cclk / 4_000_000).div_ceil(presc);
                let scldel = i2cclk / 2_000_000 / presc - 1;

                (sdadel, scldel)
            };

            (presc_reg, scll as u8, sclh as u8, sdadel as u8, scldel as u8)
        } else {
            // Standard-mode (Sm)
            // here we pick SCLL = SCLH
            assert!(i2cclk >= 2_000_000); // See table in datsheet

            // Prescaler, 512 ticks for sclh/scll. Round up then
            // subtract 1
            let presc = (ratio - 1) / 512;
            let presc_reg = cmp::min(presc, 15) as u8;

            // Actual prescale value selected
            let presc = (presc_reg + 1) as u32;

            let sclh = ((ratio / presc) - 2) / 2;
            let scll = sclh;

            // Speed check
            assert!(sclh < 256, "The I2C PCLK is too fast for this bus frequency!");

            let (presc, sclh, scll) = Self::raise_presc(presc, setup_presc, sclh, scll);
            let presc_reg = (presc - 1) as u8;

            let sdadel = (i2cclk / 2_000_000).div_ceil(presc);
            let scldel = i2cclk / 500_000 / presc - 1;

            (presc_reg, scll as u8, sclh as u8, sdadel as u8, scldel as u8)
        };

        // Sanity check
        assert!(presc_reg < 16);

        // Keep values within reasonable limits for fast per_ck. SDADEL and SCLDEL
        // are 4-bit fields, so anything above 15 would be cut to its low 4 bits
        // when written, which can leave a data setup time below the I2C minimum.
        let sdadel = sdadel.clamp(2, 15);
        let scldel = scldel.clamp(4, 15);

        //(presc_reg, scll, sclh, sdadel, scldel)
        Self {
            prescale: presc_reg,
            scll,
            sclh,
            sdadel,
            scldel,
        }
    }

    /// Raises the prescaler to at least `min_presc`, capped at 16 (PRESC = 15). SCLH and
    /// SCLL are rounded up, so SCL does not run faster than with the prescaler `presc`
    /// they were computed for. In Fast-mode and Fast-mode Plus, SCLL + 1 can then be one
    /// count below 2 * (SCLH + 1).
    fn raise_presc(presc: u32, min_presc: u32, sclh: u32, scll: u32) -> (u32, u32, u32) {
        let new_presc = cmp::max(presc, cmp::min(min_presc, 16));
        let scale = |count: u32| ((count + 1) * presc).div_ceil(new_presc) - 1;
        (new_presc, scale(sclh), scale(scll))
    }
}

impl<'d, M: Mode> SetConfig for I2c<'d, M, Master> {
    type Config = Hertz;
    type ConfigError = ();
    fn set_config(&mut self, config: &Self::Config) -> Result<(), ()> {
        self.info.regs.cr1().modify(|reg| {
            reg.set_pe(false);
        });

        let timings = Timings::new(self.kernel_clock, *config);

        self.info.regs.timingr().write(|reg| {
            reg.set_presc(timings.prescale);
            reg.set_scll(timings.scll);
            reg.set_sclh(timings.sclh);
            reg.set_sdadel(timings.sdadel);
            reg.set_scldel(timings.scldel);
        });

        self.info.regs.cr1().modify(|reg| {
            reg.set_pe(true);
        });

        Ok(())
    }
}

impl<'d, M: Mode> SetConfig for I2c<'d, M, MultiMaster> {
    type Config = (Hertz, SlaveAddrConfig);
    type ConfigError = ();
    fn set_config(&mut self, (config, addr_config): &Self::Config) -> Result<(), ()> {
        let timings = Timings::new(self.kernel_clock, *config);
        self.info.regs.timingr().write(|reg| {
            reg.set_presc(timings.prescale);
            reg.set_scll(timings.scll);
            reg.set_sclh(timings.sclh);
            reg.set_sdadel(timings.sdadel);
            reg.set_scldel(timings.scldel);
        });
        self.init_slave(*addr_config);

        Ok(())
    }
}
