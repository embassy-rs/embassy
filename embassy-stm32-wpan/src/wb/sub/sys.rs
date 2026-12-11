use core::mem::offset_of;
use core::ptr;
use core::sync::atomic::{Ordering, compiler_fence};

use bt_hci::WriteHci;
use embassy_stm32::ipcc::{IpccRxChannel, IpccTxChannel};
use embedded_io::Write;
#[cfg(feature = "wb-mac")]
use stm32wb_hci::shci::Mac802154Init;
#[cfg(feature = "wb-thread")]
use stm32wb_hci::shci::ThreadInit;
#[cfg(feature = "wb-ble")]
use stm32wb_hci::shci::{BleInit, BleInitParams};
use stm32wb_hci::shci::{
    FusFwDelete, FusFwUpgrade, FusGetState, FusStartWs, FusState, ReadyResponse, ShciEvent, ShciStatus,
};
use stm32wb_hci::wire::{OrUnknown, SystemCommand};

use crate::sub::mm;
use crate::wb::cmd::{CmdPacket, CmdSerialStub, VolatileWriter};
use crate::wb::consts::TlPacketType;
use crate::wb::evt::{CcEvt, EvtBox, EvtStub};
use crate::wb::tables::{FusDeviceInfoTable, SysTable, WirelessFwInfoTable};
use crate::wb::unsafe_linked_list::LinkedListNode;
use crate::wb::{PacketHeader, SYS_CMD_BUF, SYSTEM_EVT_QUEUE, TL_DEVICE_INFO_TABLE, TL_SYS_TABLE};

const CC_EVT_OPCODE: u8 = 0x0E;

const fn decode_version(version: u32) -> (u8, u8, u8) {
    ((version >> 24) as u8, (version >> 16) as u8, (version >> 8) as u8)
}

/// Error returned when sending a system (SHCI) command or decoding a system event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SysError {
    /// Command parameters failed to encode into the mailbox command buffer.
    Encode,
    /// CPU2 returned a non-success SHCI status code.
    Status(ShciStatus),
    /// CPU2 returned an unrecognized SHCI status byte.
    UnknownStatus(u8),
    /// The Command Complete response or system event could not be decoded.
    Decode,
}

/// Read the Command Complete response payload (starting at `CcEvt::payload[0]`) from
/// `SYS_CMD_BUF` into `out`, returning its length.
///
/// The FUS writes `EvtSerial` directly at the start of `SYS_CMD_BUF` without a
/// `PacketHeader` (matching ST's `shci_tl.c`), whereas the wireless stack may write it
/// after `PacketHeader` in place of `CmdSerial`. Clearing the header stub before sending
/// lets us accept either layout cleanly by checking `TlPacketType::SysRsp`.
unsafe fn read_sys_cc_payload(
    cmd_buf: *const CmdPacket,
    _cmd_code: u16,
    out: &mut [u8; 255],
) -> Result<usize, SysError> {
    const CC_EVT_HEADER_LEN: usize = offset_of!(CcEvt, payload);

    compiler_fence(Ordering::Acquire);

    let base = cmd_buf as *const u8;
    let stub0 = ptr::read_unaligned(base as *const EvtStub);
    let (evt_base, stub) = if stub0.kind == TlPacketType::SysRsp as u8 {
        (base, stub0)
    } else {
        let shifted = base.add(size_of::<PacketHeader>());
        let stub8 = ptr::read_unaligned(shifted as *const EvtStub);
        if stub8.kind == TlPacketType::SysRsp as u8 {
            (shifted, stub8)
        } else {
            return Err(SysError::Decode);
        }
    };

    // The MAC firmware acknowledges a successful init with a header-only SysRsp instead of a
    // Command Complete event. The old parser read the zeroed status byte and accepted this
    // response, so retain that behavior without weakening validation for other commands.
    #[cfg(feature = "wb-mac")]
    if _cmd_code == Mac802154Init::OPCODE && stub.evt_code == 0 && stub.payload_len == 0 {
        out[0] = ShciStatus::Success as u8;
        return Ok(1);
    }

    if stub.evt_code != CC_EVT_OPCODE {
        return Err(SysError::Decode);
    }

    let payload_len = usize::from(stub.payload_len);
    if payload_len < CC_EVT_HEADER_LEN {
        return Err(SysError::Decode);
    }

    let rsp_len = payload_len - CC_EVT_HEADER_LEN;
    let p_evt_payload = evt_base.add(size_of::<EvtStub>());
    ptr::copy_nonoverlapping(p_evt_payload.add(CC_EVT_HEADER_LEN), out.as_mut_ptr(), rsp_len);
    Ok(rsp_len)
}

/// A guard that, once constructed, allows for sys commands to be sent to CPU2.
pub struct Sys<'a> {
    ipcc_system_cmd_rsp_channel: IpccTxChannel<'a>,
    ipcc_system_event_channel: IpccRxChannel<'a>,
}

impl<'a> Sys<'a> {
    /// TL_Sys_Init
    pub(crate) fn new(
        ipcc_system_cmd_rsp_channel: IpccTxChannel<'a>,
        ipcc_system_event_channel: IpccRxChannel<'a>,
    ) -> Self {
        unsafe {
            LinkedListNode::init_head(SYSTEM_EVT_QUEUE.as_mut_ptr());

            TL_SYS_TABLE.as_mut_ptr().write_volatile(SysTable {
                pcmd_buffer: SYS_CMD_BUF.as_mut_ptr(),
                sys_queue: SYSTEM_EVT_QUEUE.as_ptr(),
            });
        }

        Self {
            ipcc_system_cmd_rsp_channel,
            ipcc_system_event_channel,
        }
    }

    /// True when CPU2 is running the FUS (rather than the wireless firmware).
    ///
    /// The FUS rewrites the device info table handed over via the reference table with
    /// its own layout, marked by [`FUS_DEVICE_INFO_TABLE_VALIDITY_KEYWORD`].
    pub fn fus_running(&self) -> bool {
        // The FUS places its table at TL_DEVICE_INFO_TABLE, which is only
        // 4-byte aligned, so the whole struct must be read unaligned.
        let table = unsafe { (TL_DEVICE_INFO_TABLE.as_ptr() as *const FusDeviceInfoTable).read_unaligned() };
        table.is_valid()
    }

    /// Returns the device info table as rewritten by the running FUS.
    pub fn fus_info(&self) -> Option<FusDeviceInfoTable> {
        let table = unsafe { (TL_DEVICE_INFO_TABLE.as_ptr() as *const FusDeviceInfoTable).read_unaligned() };
        if table.is_valid() { Some(table) } else { None }
    }

    /// Returns CPU2 wireless firmware information (if present).
    ///
    /// The information is only valid while the wireless firmware is running on CPU2; when
    /// the FUS is running it rewrites the table (see [`Self::fus_info`]).
    pub fn wireless_fw_info(&self) -> Option<WirelessFwInfoTable> {
        if self.fus_running() {
            return None;
        }

        let info = unsafe { TL_DEVICE_INFO_TABLE.as_mut_ptr().read_volatile().wireless_fw_info_table };

        // Zero version indicates that CPU2 wasn't active and didn't fill the information table
        if info.version != 0 { Some(info) } else { None }
    }

    /// Returns the FUS version, if CPU2 is running (either FUS or the wireless stack).
    ///
    /// The FUS version lives in the FUS info table, whose location depends on which
    /// firmware runs on CPU2 (see ST's `SHCI_GetWirelessFwInfo` in `shci.c`, and AN5185,
    /// "FUS versioning and identification").
    pub fn fus_version(&self) -> Option<(u8, u8, u8)> {
        if self.fus_running() {
            Some(decode_version(self.fus_info().unwrap().fus_version))
        } else {
            let fus_info = unsafe { TL_DEVICE_INFO_TABLE.as_ptr().read_volatile().fus_info_table };
            if fus_info.version != 0 {
                Some(decode_version(fus_info.version))
            } else {
                None
            }
        }
    }

    /// Returns the wireless stack version, if installed
    pub fn wireless_stack_version(&self) -> Option<(u8, u8, u8)> {
        self.fus_info()
            .map(|fus| fus.wireless_stack_version)
            .filter(|v| *v != 0)
            .or_else(|| self.wireless_fw_info().map(|info| info.version))
            .map(decode_version)
    }

    /// Write a raw SHCI command (opcode and payload) to the system command buffer.
    pub async fn write(&mut self, opcode: u16, payload: &[u8]) {
        self.ipcc_system_cmd_rsp_channel
            .send(|| unsafe {
                let buf = SYS_CMD_BUF.as_mut_ptr();
                // Clear the header bytes so `read_sys_cc_payload` cannot see a stale
                // headerless `EvtStub` from a previous response.
                ptr::write_bytes(buf as *mut u8, 0, size_of::<PacketHeader>());
                VolatileWriter::with_stub(
                    buf,
                    CmdSerialStub {
                        ty: TlPacketType::SysCmd as u8,
                        cmd_code: opcode,
                        payload_len: payload.len().try_into().unwrap(),
                    },
                )
                .write_all(payload)
                .unwrap();
            })
            .await;
    }

    /// Send any [`SystemCommand`] and decode its full Command Complete response.
    ///
    /// Use this for commands whose Command Complete payload does not begin with
    /// [`ShciStatus`], such as [`FusGetState`]. For ordinary status-returning commands,
    /// prefer [`Self::command`].
    pub async fn command_raw<C: SystemCommand>(&mut self, command: &C) -> Result<C::Response, SysError> {
        let params = command.params();
        let mut payload = [0u8; 255];
        let len = params.size();
        if len > payload.len() {
            return Err(SysError::Encode);
        }
        params.write_hci(&mut payload[..len]).map_err(|_| SysError::Encode)?;

        self.write(C::OPCODE, &payload[..len]).await;
        self.ipcc_system_cmd_rsp_channel.flush().await;

        let rsp_len = unsafe { read_sys_cc_payload(SYS_CMD_BUF.as_ptr(), C::OPCODE, &mut payload) }?;
        C::decode_response(&payload[..rsp_len]).map_err(|_| SysError::Decode)
    }

    /// Send a status-returning [`SystemCommand`], check its [`ShciStatus`], and decode its
    /// return parameters.
    pub async fn command<R, C>(&mut self, command: &C) -> Result<R, SysError>
    where
        C: SystemCommand<Response = Result<R, OrUnknown<ShciStatus>>>,
    {
        match self.command_raw(command).await? {
            Ok(ret) => Ok(ret),
            Err(OrUnknown::Known(status)) => Err(SysError::Status(status)),
            Err(OrUnknown::Unknown(raw)) => Err(SysError::UnknownStatus(raw)),
        }
    }

    #[cfg(feature = "wb-mac")]
    pub async fn shci_c2_mac_802_15_4_init(&mut self) -> Result<(), SysError> {
        self.command(&Mac802154Init::new()).await
    }

    #[cfg(feature = "wb-thread")]
    pub async fn shci_c2_thread_init(&mut self) -> Result<(), SysError> {
        self.command(&ThreadInit::new()).await
    }

    /// Send a request to CPU2 to initialise the BLE stack.
    ///
    /// This must be called before any BLE commands are sent via the BLE channel (according to
    /// AN5289, Figures 65 and 66). It should only be called after CPU2 sends a system event, via
    /// `HW_IPCC_SYS_EvtNot`, aka `IoBusCallBackUserEvt` (as detailed in Figure 65), aka
    /// [crate::sub::sys::Sys::read].
    #[cfg(feature = "wb-ble")]
    pub async fn shci_c2_ble_init(&mut self, param: BleInitParams) -> Result<(), SysError> {
        self.command(&BleInit::from(param)).await
    }

    /// `SHCI_C2_FUS_GetState`, returning the raw FUS state value and optional last error code.
    pub async fn shci_c2_fus_get_state(&mut self) -> Result<FusState, SysError> {
        self.command_raw(&FusGetState::new()).await
    }

    /// Send a request to CPU2 to start the wireless stack.
    pub async fn shci_c2_fus_startws(&mut self) -> Result<(), SysError> {
        self.command(&FusStartWs::new()).await
    }

    /// Send a request to CPU2 to upgrade the firmware.
    pub async fn shci_c2_fus_fwupgrade(&mut self, fw_src_add: u32, fw_dst_add: u32) -> Result<(), SysError> {
        let (src, dst) = if fw_dst_add != 0 {
            (Some(fw_src_add), Some(fw_dst_add))
        } else if fw_src_add != 0 {
            (Some(fw_src_add), None)
        } else {
            (None, None)
        };
        let cmd = FusFwUpgrade::try_new(src, dst).map_err(|_| SysError::Encode)?;
        self.command(&cmd).await
    }

    /// Send a request to CPU2 to delete the wireless stack.
    ///
    /// Required before [`Self::shci_c2_fus_fwupgrade`] when the installed stack has a
    /// different type than the one being installed: the FUS refuses the upgrade
    /// while another wireless stack is present (see AN5185). The device must be
    /// reset after the delete completes.
    pub async fn shci_c2_fus_fwdelete(&mut self) -> Result<(), SysError> {
        self.command(&FusFwDelete::new()).await
    }

    /// Read and decode the next asynchronous system event from CPU2.
    pub async fn read_event(&mut self) -> Result<ShciEvent, SysError> {
        let evt = self.read().await;
        match ShciEvent::from_system_params(evt.payload()) {
            Some(Ok(event)) => Ok(event),
            _ => Err(SysError::Decode),
        }
    }

    /// Read the CPU2 ready event emitted after IPCC is enabled.
    pub async fn read_ready(&mut self) -> Result<OrUnknown<ReadyResponse>, SysError> {
        match self.read_event().await? {
            ShciEvent::Ready(ready) => Ok(ready.sysevt_ready_rsp),
            _ => Err(SysError::Decode),
        }
    }

    /// `HW_IPCC_SYS_EvtNot`
    ///
    /// This method takes the place of the `HW_IPCC_SYS_EvtNot`/`SysUserEvtRx`/`APPE_SysUserEvtRx`,
    /// as the embassy implementation avoids the need to call C public bindings, and instead
    /// handles the event channels directly.
    pub async fn read(&mut self) -> EvtBox<mm::MemoryManager<'_>> {
        self.ipcc_system_event_channel
            .receive(|| unsafe {
                if let Some(node_ptr) =
                    critical_section::with(|cs| LinkedListNode::remove_head(cs, SYSTEM_EVT_QUEUE.as_mut_ptr()))
                {
                    Some(EvtBox::new(node_ptr.cast()))
                } else {
                    None
                }
            })
            .await
    }
}
