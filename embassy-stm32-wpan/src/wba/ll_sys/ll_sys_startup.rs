#[cfg(feature = "wba-ble")]
use crate::wba::bindings::ble::{BleStack_Init, BleStack_init_t, tBleStatus};
#[cfg(feature = "wba-ble")]
use crate::wba::bindings::link_layer::{
    ble_buff_hdr_p, hci_dispatch_tbl, hst_cbk, hst_cbk_queue_full, ll_intf_init, ll_intf_rgstr_hst_cbk,
    ll_intf_rgstr_hst_cbk_ll_queue_full,
};
use crate::wba::bindings::link_layer::{
    ll_sys_assert, ll_sys_bg_process_init, ll_sys_config_params, ll_sys_dp_slp_init, ll_sys_status_t,
    ll_sys_status_t_LL_SYS_OK,
};

unsafe extern "C" {
    #[doc = " @brief  get a pointer to the HCI dispatch table.\n\n @param  p_p_dispatch_tbl : [out] pointer to be filled by the address of the HCI dispatch table."]
    pub fn hci_get_dis_tbl(p_p_dispatch_tbl: *mut *const hci_dispatch_tbl);
}

/// BLE status code for success
#[cfg(feature = "wba-ble")]
const BLE_STATUS_SUCCESS: tBleStatus = 0;
#[cfg(feature = "wba-mac")]
use crate::wba::bindings::mac::ST_MAC_preInit;
// /**
//   ******************************************************************************
//   * @file    ll_sys_startup.c
//   * @author  MCD Application Team
//   * @brief   Link Layer IP system interface startup module
//   ******************************************************************************
//   * @attention
//   *
//   * Copyright (c) 2022 STMicroelectronics.
//   * All rights reserved.
//   *
//   * This software is licensed under terms that can be found in the LICENSE file
//   * in the root directory of this software component.
//   * If no LICENSE file comes with this software, it is provided AS-IS.
//   *
//   ******************************************************************************
//   */
//
// #include "ll_fw_config.h"
// #include "ll_sys.h"
// #include "ll_intf.h"
// #include "ll_sys_startup.h"
// #include "common_types.h"
// #if defined(MAC)
// #ifndef OPENTHREAD_CONFIG_FILE
// /* Projects with MAC Layer (i.e. 15.4 except Thread) */
// #include "st_mac_802_15_4_sap.h"
// #endif /* OPENTHREAD_CONFIG_FILE */
// #endif /* MAC */
//

#[allow(dead_code)]
/**
 * @brief  Missed HCI event flag
 */
static mut MISSED_HCI_EVENT_FLAG: u8 = 0;

static mut IS_LL_INITIALIZED: u8 = 0;

// static void ll_sys_dependencies_init(void);
// #if SUPPORT_BLE

#[cfg(feature = "wba-ble")]
#[allow(dead_code)]
unsafe extern "C" fn ll_sys_event_missed_cb(_ptr_evnt_hdr: ble_buff_hdr_p) {
    MISSED_HCI_EVENT_FLAG = 1;
}

// ll_sys_ble_cntrl_init is called by BleStack_Init from the library.
// We must provide this function as it's expected as a callback.

#[cfg(feature = "wba-ble")]
/**
 * @brief  Initialize the Link Layer IP BLE controller
 *
 * This function is called by BleStack_Init internally.
 */
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ll_sys_ble_cntrl_init(
    host_callback: hst_cbk,
    event_missed_callback: hst_cbk_queue_full,
    num_sm_needed: u8,
    ll_memory_buffer: *mut i8,
    ll_memory_buffer_size: u16,
    supported_feature: u32,
) {
    trace!("ll_sys_ble_cntrl_init: starting");

    let p_hci_dis_tbl: *const hci_dispatch_tbl = core::ptr::null();

    hci_get_dis_tbl(&p_hci_dis_tbl as *const *const _ as *mut *const _);

    trace!("ll_sys_ble_cntrl_init: hci_get_dis_tbl done");

    ll_intf_init(
        p_hci_dis_tbl,
        num_sm_needed,
        ll_memory_buffer,
        ll_memory_buffer_size,
        supported_feature,
    );

    trace!("ll_sys_ble_cntrl_init: ll_intf_init done");

    ll_sys_dependencies_init();

    trace!("ll_sys_ble_cntrl_init: ll_sys_dependencies_init done");

    ll_intf_rgstr_hst_cbk(host_callback);

    trace!("ll_sys_ble_cntrl_init: ll_intf_rgstr_hst_cbk done");

    let missed_cb = event_missed_callback.or(Some(ll_sys_event_missed_cb));
    ll_intf_rgstr_hst_cbk_ll_queue_full(missed_cb);

    trace!("ll_sys_ble_cntrl_init: ll_intf_rgstr_hst_cbk_ll_queue_full done");
}

#[cfg(feature = "wba-ble")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ll_sys_handle_missed_event_cb(length: u16, _data: *mut u8) {
    warn!("ll_sys_handle_missed_event_cb: dropped event ({} bytes)", length);
}

// NOTE: init_ble_link_layer and init_ble_link_layer_minimal have been removed.
// Use init_ble_stack() instead, which uses BleStack_Init for proper initialization.

// ========================================================================
// BleStack_Init based initialization (recommended approach)
// ========================================================================

/// BLE stack configuration parameters
#[cfg(feature = "wba-ble")]
pub mod ble_config {
    /// Maximum number of simultaneous BLE connections
    pub const CFG_BLE_NUM_LINK: u8 = 2;
    /// Maximum number of simultaneous Link Layer state machines (`1..=20`, must be `>= CFG_BLE_NUM_LINK`).
    /// Needs one per ACL connection plus active advertising/scanning/initiating roles.
    pub const CFG_BLE_NUM_STATE_MACHINES: u8 = 4;
    /// Maximum ATT MTU size
    pub const CFG_BLE_ATT_MTU_MAX: u16 = 247;
    /// Number of GATT attributes
    pub const CFG_BLE_NUM_GATT_ATTRIBUTES: u16 = 68;
    /// Number of GATT services
    pub const CFG_BLE_NUM_GATT_SERVICES: u16 = 8;
    /// GATT attribute value array size
    pub const CFG_BLE_ATT_VALUE_ARRAY_SIZE: u16 = 1344;
    /// Prepare write list size (BLE_DEFAULT_PREP_WRITE_LIST_SIZE = BLE_PREP_WRITE_X_ATT(512) = DIVC(512,18)*2 = 58)
    pub const CFG_BLE_PREPARE_WRITE_LIST_SIZE: u8 = 58;
    /// Memory block count margin
    pub const CFG_BLE_MBLOCK_COUNT_MARGIN: u16 = 0x15; // 21
    /// Maximum COC number
    pub const CFG_BLE_COC_NBR_MAX: u8 = 0;
    /// Maximum COC MPS (CubeWBA 1.11.0 minimum is 23 when CoC is unused)
    pub const CFG_BLE_COC_MPS_MAX: u16 = 23;
    /// Maximum COC initiator number
    pub const CFG_BLE_COC_INITIATOR_NBR_MAX: u8 = 0;
    /// Number of EATT bearers per link
    pub const CFG_BLE_EATT_BEARER_PER_LINK: u8 = 0;
    /// NVM maximum size (in 64-bit words)
    pub const CFG_BLE_NVM_SIZE_MAX: u16 = 256;
    /// Host event FIFO size in bytes.
    ///
    /// The host stack queues its events here, and it is not optional: every ST
    /// application sets it (512 bytes at the low end, and 1536 in
    /// `BLE_p2pServer_Ext`, which this mirrors). Passing a null buffer leaves the
    /// host with nowhere to queue events, and the full stack then rejects
    /// `aci_gap_set_discoverable` with 0x0C (HCI_COMMAND_DISALLOWED).
    pub const CFG_BLE_HOST_EVENT_BUF_SIZE: usize = 1536;

    /// Host event FIFO length in `u16` units, which is how the stack counts it.
    pub const fn host_event_fifo_len() -> usize {
        divc(CFG_BLE_HOST_EVENT_BUF_SIZE, 2)
    }
    /// ST's `BLE_OPTIONS_*` flags for [`BleStack_init_t::options`] (ble_defs.h).
    #[allow(dead_code)]
    pub mod ble_options {
        /// Link Layer only: brings up no host stack, so GAP and GATT commands are
        /// all rejected with 0x0C. Never set this for a GAP application.
        pub const LL_ONLY: u32 = 0x0000_0001;
        pub const NO_SVC_CHANGE_DESC: u32 = 0x0000_0002;
        pub const DEV_NAME_READ_ONLY: u32 = 0x0000_0004;
        /// Switches the stack to extended advertising, which *disables* the legacy
        /// advertising commands. Do not set this: this crate only wraps the legacy
        /// ones (`aci_gap_set_discoverable` and
        /// `aci_gap_set_undirected_connectable`), and both are rejected with 0x0C
        /// while it is on. Enabling it would require wrapping
        /// `aci_gap_adv_set_configuration` / `aci_gap_adv_set_enable` instead.
        pub const EXTENDED_ADV: u32 = 0x0000_0008;
        pub const CS_ALGO_2: u32 = 0x0000_0010;
        pub const REDUCED_DB_IN_NVM: u32 = 0x0000_0020;
        pub const GATT_CACHING: u32 = 0x0000_0040;
        pub const POWER_CLASS_1: u32 = 0x0000_0080;
        pub const APPEARANCE_WRITABLE: u32 = 0x0000_0100;
        pub const ENHANCED_ATT: u32 = 0x0000_0200;
        pub const NO_NRPA_TIMEOUT: u32 = 0x0000_0400;
        pub const CIS: u32 = 0x0001_0000;
        pub const BIS: u32 = 0x0002_0000;
        pub const PAWR: u32 = 0x0004_0000;
        pub const CHAN_SOUNDING: u32 = 0x0008_0000;
    }

    /// BLE options.
    ///
    /// This was previously the literal `0x0D`, commented as
    /// "DEV_NAME_READ_ONLY | REDUCED_DB_IN_NVM | CS_ALGO_2" — but those three
    /// flags are `0x34`. `0x0D` actually decodes to `LL_ONLY | DEV_NAME_READ_ONLY
    /// | EXTENDED_ADV`, and both of those extra bits are wrong here: `LL_ONLY`
    /// asks for a build with no host stack, and `EXTENDED_ADV` disables the legacy
    /// advertising commands this crate is built on. Either one leaves every
    /// advertising attempt rejected with 0x0C (HCI_COMMAND_DISALLOWED).
    ///
    /// The basic stack library ignores both bits, which is why `0x0D` appeared to
    /// work; the full stack honours them. ST's own `BLE_Privacy_Peripheral`, which
    /// is the reference for the legacy + controller-privacy flow, ships
    /// `CFG_BLE_OPTIONS = 0`.
    ///
    /// When built with `ble-stack-llo` this flips to `LL_ONLY`: the library brings
    /// up the link layer but no ST host/security database, and the application
    /// owns GAP/GATT/SMP (Trouble). This is exactly what Zephyr's
    /// `hci_stm32wba.c` does (`options = BLE_OPTIONS_LL_ONLY`) against the same
    /// `libstm32wba_ble_stack_llo.a`.
    pub const CFG_BLE_OPTIONS: u32 = if cfg!(feature = "ble-stack-llo") {
        ble_options::LL_ONLY
    } else {
        ble_options::DEV_NAME_READ_ONLY
    };

    // Memory block size (from ble_bufsize.h)
    const BLE_MEM_BLOCK_SIZE: usize = 32;
    // Fixed buffer size for full stack (from ble_bufsize.h)
    const BLE_FIXED_BUFFER_SIZE_BYTES: usize = 516;
    // Per-link size for full stack (from ble_bufsize.h)
    const BLE_PER_LINK_SIZE_BYTES: usize = 192;

    /// Helper: divide and round up
    const fn divc(a: usize, b: usize) -> usize {
        (a + b - 1) / b
    }

    /// Calculate memory blocks for TX
    const fn mem_block_x_tx(mtu: usize) -> usize {
        divc(mtu + 4, BLE_MEM_BLOCK_SIZE) + 1
    }

    /// Calculate memory blocks for PTX (parallel TX)
    const fn mem_block_x_ptx(n_link: usize) -> usize {
        n_link // Full stack
    }

    /// Calculate memory blocks for RX
    const fn mem_block_x_rx(mtu: usize, n_link: usize) -> usize {
        (divc(mtu + 4, BLE_MEM_BLOCK_SIZE) + 2) * n_link + 1
    }

    /// Calculate total memory blocks needed
    const fn mem_block_x_mtu(mtu: usize, n_link: usize) -> usize {
        mem_block_x_tx(mtu) + mem_block_x_ptx(n_link) + mem_block_x_rx(mtu, n_link)
    }

    /// Calculate MBLOCK_COUNT based on ble_bufsize.h formula
    pub const fn mblock_count() -> usize {
        let pw = CFG_BLE_PREPARE_WRITE_LIST_SIZE as usize;
        let mtu = CFG_BLE_ATT_MTU_MAX as usize;
        let n_link = CFG_BLE_NUM_LINK as usize;
        let margin = CFG_BLE_MBLOCK_COUNT_MARGIN as usize;

        let mem_blocks = mem_block_x_mtu(mtu, n_link);
        let secure_conn_min = 4;
        let max_blocks = if mem_blocks > secure_conn_min {
            mem_blocks
        } else {
            secure_conn_min
        };

        pw + max_blocks + margin
    }

    /// Calculate GATT buffer size using BLE_TOTAL_BUFFER_SIZE_GATT macro formula
    /// Formula: ((((att_value_array_size) - 1) | 3) + 1) + (40 * num_gatt_attributes) + (48 * num_gatt_services)
    pub const fn gatt_buffer_size() -> usize {
        let att_val_size = CFG_BLE_ATT_VALUE_ARRAY_SIZE as usize;
        let num_attr = CFG_BLE_NUM_GATT_ATTRIBUTES as usize;
        let num_serv = CFG_BLE_NUM_GATT_SERVICES as usize;

        // Align att_value_array_size to 4-byte boundary
        let aligned_att_val = ((att_val_size - 1) | 3) + 1;

        aligned_att_val + (40 * num_attr) + (48 * num_serv)
    }

    /// Calculate dynamic allocation buffer size using BLE_TOTAL_BUFFER_SIZE macro formula
    /// Formula: 16 + BLE_FIXED_BUFFER_SIZE_BYTES + (BLE_PER_LINK_SIZE_BYTES * n_link) + ((BLE_MEM_BLOCK_SIZE + 8) * mblocks_count)
    pub const fn dyn_alloc_buffer_size() -> usize {
        let n_link = CFG_BLE_NUM_LINK as usize;
        let mblocks = mblock_count();

        16 + BLE_FIXED_BUFFER_SIZE_BYTES + (BLE_PER_LINK_SIZE_BYTES * n_link) + ((BLE_MEM_BLOCK_SIZE + 8) * mblocks)
    }

    /// Per-profile Link Layer buffer sizing constants (from CubeWBA 1.11.0 `ble_bufsize.h` for WBA5/WBA6).
    struct LlMemSizes {
        static_size: usize,
        per_sm_size: usize,
        ext_adv: usize,
        iso_common: usize,
        iso_cis: usize,
        iso_bis: usize,
    }

    impl LlMemSizes {
        const ZERO: Self = Self {
            static_size: 0,
            per_sm_size: 0,
            ext_adv: 0,
            iso_common: 0,
            iso_cis: 0,
            iso_bis: 0,
        };

        const FULL: Self = Self {
            static_size: 1872,
            per_sm_size: 928,
            ext_adv: 1236,
            iso_common: 5536,
            iso_cis: 96,
            iso_bis: 1512,
        };
    }

    const LL_MEM: LlMemSizes = if cfg!(feature = "linklayer-ble-full") {
        LlMemSizes::FULL
    } else if cfg!(feature = "linklayer-ble-basic-plus") {
        LlMemSizes {
            static_size: 1668,
            per_sm_size: 776,
            ext_adv: 1236,
            ..LlMemSizes::ZERO
        }
    } else if cfg!(feature = "linklayer-ble-basic") {
        LlMemSizes {
            static_size: 1376,
            per_sm_size: 668,
            ..LlMemSizes::ZERO
        }
    } else if cfg!(feature = "linklayer-ble-peripheral-only") {
        LlMemSizes {
            static_size: 1204,
            per_sm_size: 668,
            ..LlMemSizes::ZERO
        }
    } else {
        LlMemSizes::FULL
    };

    /// Calculate Link Layer RAM buffer size using `BLE_LL_BUFFER_SIZE` from `ble_bufsize.h`.
    pub const fn ll_buffer_size() -> usize {
        const STATIC_MARGIN: usize = 8;
        const PER_SM_MARGIN: usize = 8;

        let n_sm = CFG_BLE_NUM_STATE_MACHINES as usize;
        let opts = CFG_BLE_OPTIONS;

        (LL_MEM.static_size + STATIC_MARGIN)
            + ((LL_MEM.per_sm_size + PER_SM_MARGIN) * n_sm)
            + if (opts & ble_options::EXTENDED_ADV) != 0 {
                LL_MEM.ext_adv
            } else {
                0
            }
            + if (opts & ble_options::CIS) != 0 {
                LL_MEM.iso_cis
            } else {
                0
            }
            + if (opts & ble_options::BIS) != 0 {
                LL_MEM.iso_bis
            } else {
                0
            }
            + if (opts & (ble_options::CIS | ble_options::BIS)) != 0 {
                LL_MEM.iso_common
            } else {
                0
            }
    }
}

/// Static buffers for BLE stack
#[cfg(feature = "wba-ble")]
mod ble_buffers {
    use super::ble_config;

    /// Dynamic allocation buffer for BLE stack
    #[repr(align(4))]
    pub struct DynAllocBuffer(pub [u8; ble_config::dyn_alloc_buffer_size()]);

    /// GATT buffer
    #[repr(align(4))]
    pub struct GattBuffer(pub [u8; ble_config::gatt_buffer_size()]);

    /// NVM cache buffer — CFG_BLE_NVM_SIZE_MAX is in u64 word units, not bytes
    #[repr(align(8))]
    pub struct NvmCacheBuffer(pub [u64; ble_config::CFG_BLE_NVM_SIZE_MAX as usize]);

    /// Host event FIFO, in u16 units (see [`ble_config::host_event_fifo_len`]).
    #[repr(align(4))]
    pub struct HostEventBuffer(pub [u16; ble_config::host_event_fifo_len()]);

    /// Link Layer RAM buffer (CubeWBA 1.11.0 dynamic LL allocation; must be 32-bit aligned).
    #[repr(align(4))]
    pub struct LlBuffer(pub [u8; ble_config::ll_buffer_size()]);

    pub static mut DYN_ALLOC_BUFFER: DynAllocBuffer = DynAllocBuffer([0u8; ble_config::dyn_alloc_buffer_size()]);
    pub static mut GATT_BUFFER: GattBuffer = GattBuffer([0u8; ble_config::gatt_buffer_size()]);
    pub static mut NVM_CACHE_BUFFER: NvmCacheBuffer = NvmCacheBuffer([0u64; ble_config::CFG_BLE_NVM_SIZE_MAX as usize]);
    pub static mut HOST_EVENT_BUFFER: HostEventBuffer = HostEventBuffer([0u16; ble_config::host_event_fifo_len()]);
    pub static mut LL_BUFFER: LlBuffer = LlBuffer([0u8; ble_config::ll_buffer_size()]);
}

#[cfg(feature = "wba-ble")]
/// Initialize the BLE stack using the high-level BleStack_Init API
///
/// This is the recommended initialization method as it properly sets up
/// all memory management and internal state before calling ll_intf_init.
///
/// Returns Ok(()) on success, Err with status code on failure.
pub fn init_ble_stack() -> Result<(), u8> {
    use ble_config::*;

    use crate::wba::linklayer_plat::LINKLAYER_PLAT_ClockInit;

    info!("init_ble_stack: starting BLE stack initialization");

    {
        debug!("init_ble_stack: buffer sizes:");
        debug!("  DYN_ALLOC_BUFFER: {} bytes", dyn_alloc_buffer_size());
        debug!("  GATT_BUFFER: {} bytes", gatt_buffer_size());
        debug!("  LL_BUFFER: {} bytes", ll_buffer_size());
        debug!("  mblockCount: {}", mblock_count());
        debug!("  numOfLinks: {}", CFG_BLE_NUM_LINK);
        debug!("  llSmNum: {}", CFG_BLE_NUM_STATE_MACHINES);
        debug!("  attMtu: {}", CFG_BLE_ATT_MTU_MAX);
    }

    unsafe {
        // 1. Enable radio clock first
        LINKLAYER_PLAT_ClockInit();

        trace!("init_ble_stack: clock init done");

        // 1b. Pre-load any previously persisted bond data from flash into the
        // NVM cache so the BLE stack can restore bonds from a prior session.
        // Link-Layer-Only builds have no ST host/security database, so that blob
        // is meaningless there (Trouble owns bonds and resolving list) -- skip it
        // so the LL is not handed a full-stack host blob to parse.
        #[cfg(not(feature = "ble-stack-llo"))]
        {
            let cache_bytes = core::slice::from_raw_parts_mut(
                ble_buffers::NVM_CACHE_BUFFER.0.as_mut_ptr() as *mut u8,
                core::mem::size_of_val(&ble_buffers::NVM_CACHE_BUFFER),
            );
            let loaded = crate::wba::linklayer_plat::load_nvm_from_flash(cache_bytes);
            if loaded > 0 {
                info!("init_ble_stack: restored {} bytes of bond data from flash", loaded);
            }
        }

        // Register the NVM cache buffer so BLEPLAT_NvmStore writes the whole buffer.
        crate::wba::linklayer_plat::register_nvm_cache(
            ble_buffers::NVM_CACHE_BUFFER.0.as_mut_ptr(),
            ble_buffers::NVM_CACHE_BUFFER.0.len(),
        );

        // 2. Prepare BleStack_init_t structure
        let init_params = BleStack_init_t {
            bleStartRamAddress: ble_buffers::DYN_ALLOC_BUFFER.0.as_mut_ptr(),
            total_buffer_size: ble_buffers::DYN_ALLOC_BUFFER.0.len() as u32,
            nvm_cache_buffer: ble_buffers::NVM_CACHE_BUFFER.0.as_mut_ptr(),
            nvm_cache_size: CFG_BLE_NVM_SIZE_MAX - 1,
            nvm_cache_max_size: CFG_BLE_NVM_SIZE_MAX,
            bleStartRamAddress_GATT: ble_buffers::GATT_BUFFER.0.as_mut_ptr(),
            total_buffer_size_GATT: ble_buffers::GATT_BUFFER.0.len() as u32,
            gatt_long_write_buffer: core::ptr::null_mut(),
            extra_data_buffer: core::ptr::null_mut(),
            extra_data_buffer_size: 0,
            host_event_fifo_buffer: ble_buffers::HOST_EVENT_BUFFER.0.as_mut_ptr(),
            host_event_fifo_buffer_size: ble_config::host_event_fifo_len() as u16,
            ll_buffer: ble_buffers::LL_BUFFER.0.as_mut_ptr(),
            ll_buffer_size: ble_buffers::LL_BUFFER.0.len() as u16,
            ll_sm_num: CFG_BLE_NUM_STATE_MACHINES,
            numAttrRecord: CFG_BLE_NUM_GATT_ATTRIBUTES,
            numAttrServ: CFG_BLE_NUM_GATT_SERVICES,
            attrValueArrSize: CFG_BLE_ATT_VALUE_ARRAY_SIZE,
            numOfLinks: CFG_BLE_NUM_LINK,
            prWriteListSize: CFG_BLE_PREPARE_WRITE_LIST_SIZE,
            mblockCount: mblock_count() as u16,
            max_add_eatt_bearers: CFG_BLE_EATT_BEARER_PER_LINK * CFG_BLE_NUM_LINK,
            attMtu: CFG_BLE_ATT_MTU_MAX,
            max_coc_mps: CFG_BLE_COC_MPS_MAX,
            max_coc_nbr: CFG_BLE_COC_NBR_MAX,
            max_coc_initiator_nbr: CFG_BLE_COC_INITIATOR_NBR_MAX,
            options: CFG_BLE_OPTIONS,
            debug: 0x10, // BLE_DEBUG_RAND_ADDR_INIT - required for random address support
        };

        trace!("init_ble_stack: calling BleStack_Init");

        // 3. Initialize the BLE stack
        let status: tBleStatus = BleStack_Init(&init_params);

        if status != BLE_STATUS_SUCCESS {
            error!("init_ble_stack: BleStack_Init failed with status 0x{:02X}", status);
            return Err(status);
        }

        trace!("init_ble_stack: BleStack_Init succeeded");

        // Note: ll_sys_dependencies_init() is already called by ll_sys_ble_cntrl_init()
        // which is invoked internally by BleStack_Init(). No need to call it again here.

        info!("init_ble_stack: BLE stack initialized successfully");
    }

    Ok(())
}
// #endif /* SUPPORT_BLE */
// #if defined(MAC)
// #ifndef OPENTHREAD_CONFIG_FILE
#[cfg(feature = "wba-mac")]
/**
 * @brief  Initialize the Link Layer IP 802.15.4 MAC controller
 * @param  None
 * @retval None
 */
#[unsafe(no_mangle)]
unsafe extern "C" fn ll_sys_mac_cntrl_init() {
    ST_MAC_preInit();
    ll_sys_dependencies_init();
}
// #endif /* OPENTHREAD_CONFIG_FILE */
// #endif /* MAC */
/**
 * @brief  Start the Link Layer IP in OpenThread configuration
 * @param  None
 * @retval None
 */
#[unsafe(no_mangle)]
unsafe extern "C" fn ll_sys_thread_init() {
    ll_sys_dependencies_init();
}

/**
 * @brief  Initialize the Link Layer resources for startup.
 *         This includes: - Deep Sleep feature resources
 *                        - Link Layer background task
 * @param  None
 * @retval None
 */
unsafe fn ll_sys_dependencies_init() {
    let dp_slp_status: ll_sys_status_t;

    trace!("ll_sys_dependencies_init: starting");

    /* Ensure Link Layer resources are created only once */
    if IS_LL_INITIALIZED == 1 {
        trace!("ll_sys_dependencies_init: already initialized");
        return;
    }
    IS_LL_INITIALIZED = 1;

    /* Deep sleep feature initialization */
    trace!("ll_sys_dependencies_init: calling ll_sys_dp_slp_init");
    dp_slp_status = ll_sys_dp_slp_init();
    trace!(
        "ll_sys_dependencies_init: ll_sys_dp_slp_init done, status={}",
        dp_slp_status
    );
    ll_sys_assert((dp_slp_status == ll_sys_status_t_LL_SYS_OK) as u8);

    /* Background task initialization */

    trace!("ll_sys_dependencies_init: calling ll_sys_bg_process_init");
    ll_sys_bg_process_init();
    trace!("ll_sys_dependencies_init: ll_sys_bg_process_init done");

    /* Link Layer user parameters application */

    trace!("ll_sys_dependencies_init: calling ll_sys_config_params");
    ll_sys_config_params();
    trace!("ll_sys_dependencies_init: ll_sys_config_params done");

    crate::wba::linklayer_plat::enable_low_power_hooks();
}

/// Reset all BLE host stack state so that `init_ble_stack()` can safely run again.
///
/// Zeros the static memory buffers passed to `BleStack_Init()` and resets
/// `IS_LL_INITIALIZED` so `ll_sys_dependencies_init()` re-registers the link
/// layer background task on the next call. Must only be called after the BLE
/// controller has been reset via `HCI_Reset`.
#[cfg(feature = "wba-ble")]
pub fn reset_ble_stack() {
    crate::wba::linklayer_plat::disable_low_power_hooks();
    unsafe {
        IS_LL_INITIALIZED = 0;
        ble_buffers::DYN_ALLOC_BUFFER.0.fill(0);
        ble_buffers::GATT_BUFFER.0.fill(0);
        ble_buffers::NVM_CACHE_BUFFER.0.fill(0);
        ble_buffers::HOST_EVENT_BUFFER.0.fill(0);
        ble_buffers::LL_BUFFER.0.fill(0);
    }
}
