// SPDX-License-Identifier: GPL-3.0-only
//! Minimal Windows ABI types shared by the xgameruntime COM-style classes.
#![allow(dead_code)]

use core::ffi::{c_char, c_void};

pub type HResult = i32;

pub const S_OK: HResult = 0;
pub const E_FAIL: HResult = 0x8000_4005_u32 as i32;
pub const E_POINTER: HResult = 0x8000_4003_u32 as i32;
pub const E_NOINTERFACE: HResult = 0x8000_4002_u32 as i32;
pub const E_NOTIMPL: HResult = 0x8000_4001_u32 as i32;
pub const E_ABORT: HResult = 0x8000_4004_u32 as i32;
pub const E_UNEXPECTED: HResult = 0x8000_FFFF_u32 as i32;
pub const E_OUTOFMEMORY: HResult = 0x8007_000E_u32 as i32;
pub const E_INVALIDARG: HResult = 0x8007_0057_u32 as i32;
pub const E_NOT_SUFFICIENT_BUFFER: HResult = 0x8007_007A_u32 as i32;
pub const E_PENDING: HResult = 0x8000_000A_u32 as i32;
pub const E_ILLEGAL_METHOD_CALL: HResult = 0x8000_000E_u32 as i32;
pub const REGDB_E_CLASSNOTREG: HResult = 0x8004_0154_u32 as i32;
pub const HRESULT_FROM_WIN32_NO_TASK_QUEUE: HResult = 0x8007_03E8_u32 as i32;
pub const ERROR_INVALID_HANDLE_HRESULT: HResult = 0x8007_0006_u32 as i32;

pub const E_GAMEUSER_SIGNED_OUT: HResult = 0x8924_5101_u32 as i32;
pub const E_GAMEUSER_DEFERRAL_NOT_AVAILABLE: HResult = 0x8924_5103_u32 as i32;
pub const E_GAMEUSER_USER_NOT_FOUND: HResult = 0x8924_5104_u32 as i32;

pub const XUSER_STATE_SIGNED_IN: u32 = 0;
pub const XUSER_STATE_SIGNING_OUT: u32 = 1;
pub const XUSER_STATE_SIGNED_OUT: u32 = 2;

pub const XUSER_AGE_GROUP_UNKNOWN: u32 = 0;
pub const XUSER_AGE_GROUP_CHILD: u32 = 1;
pub const XUSER_AGE_GROUP_TEEN: u32 = 2;
pub const XUSER_AGE_GROUP_ADULT: u32 = 3;

pub const XUSER_CHANGE_EVENT_SIGNED_IN_AGAIN: u32 = 0;
pub const XUSER_CHANGE_EVENT_SIGNING_OUT: u32 = 1;
pub const XUSER_CHANGE_EVENT_SIGNED_OUT: u32 = 2;
pub const XUSER_CHANGE_EVENT_GAMERTAG: u32 = 3;
pub const XUSER_CHANGE_EVENT_GAMER_PICTURE: u32 = 4;
pub const XUSER_CHANGE_EVENT_PRIVILEGES: u32 = 5;

pub const XTASKQUEUE_PORT_WORK: u32 = 0;
pub const XTASKQUEUE_PORT_COMPLETION: u32 = 1;

pub const XTASKQUEUE_DISPATCH_MODE_MANUAL: u32 = 0;
pub const XTASKQUEUE_DISPATCH_MODE_THREAD_POOL: u32 = 1;
pub const XTASKQUEUE_DISPATCH_MODE_SERIALIZED_THREAD_POOL: u32 = 2;
pub const XTASKQUEUE_DISPATCH_MODE_IMMEDIATE: u32 = 3;

#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Guid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

impl Guid {
    pub const fn new(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Self {
        Self {
            data1,
            data2,
            data3,
            data4,
        }
    }
}

pub const IID_IUNKNOWN: Guid = Guid::new(
    0x0000_0000,
    0x0000,
    0x0000,
    [0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
);
pub const IID_IAGILE_OBJECT: Guid = Guid::new(
    0x94ea_2c94,
    0x0b2a,
    0x4e40,
    [0x9d, 0x57, 0x12, 0x13, 0x19, 0x57, 0xa6, 0x8d],
);
pub const IID_IINSPECTABLE: Guid = Guid::new(
    0xaf86_e2e9,
    0xb4ec,
    0x47ed,
    [0x94, 0xb9, 0x9d, 0x0a, 0x3c, 0x1f, 0x4d, 0x2c],
);

pub const CLSID_XUSER_IMPL: Guid = Guid::new(
    0x01ac_d177,
    0x91f9,
    0x4763,
    [0xa3, 0x8e, 0xcc, 0xbb, 0x55, 0xce, 0x32, 0xe0],
);
pub const IID_IXUSER_BASE: Guid = CLSID_XUSER_IMPL;
pub const IID_IXUSER_ADD_WITH_UI: Guid = Guid::new(
    0xeb9b_f948,
    0x18dc,
    0x4d82,
    [0xbb, 0xcc, 0x40, 0xe0, 0xa8, 0x09, 0xc4, 0xc0],
);
pub const IID_IXUSER_MSA: Guid = Guid::new(
    0x1bf2_f8c5,
    0xd507,
    0x4e52,
    [0xbb, 0x05, 0xf7, 0x26, 0xd0, 0xe7, 0x11, 0x61],
);
pub const IID_IXUSER_STORE: Guid = Guid::new(
    0x0794_15e3,
    0x6727,
    0x437f,
    [0x8e, 0x9d, 0x8f, 0x8f, 0x9b, 0x24, 0x39, 0xf7],
);
pub const IID_IXUSER_PLATFORM: Guid = Guid::new(
    0x26f3_c674,
    0xa2fe,
    0x44fa,
    [0xb6, 0xc4, 0xa3, 0x23, 0xbc, 0x94, 0xff, 0x53],
);
pub const IID_IXUSER_SIGN_OUT: Guid = Guid::new(
    0x5131_d685,
    0x4394,
    0x4ee6,
    [0x8c, 0x18, 0xbf, 0xb5, 0xd4, 0xae, 0xf1, 0xff],
);
pub const IID_IXUSER_GAMERTAG: Guid = Guid::new(
    0xcef4_fac0,
    0x7676,
    0x4a94,
    [0xa1, 0x19, 0x4c, 0x43, 0xf9, 0xeb, 0x5b, 0x74],
);

pub const CLSID_XTHREADING_IMPL: Guid = Guid::new(
    0x073b_7dcb,
    0x1fcf,
    0x4030,
    [0x94, 0xbe, 0xe3, 0xc9, 0xeb, 0x62, 0x34, 0x28],
);
pub const IID_IXTHREADING_IMPL: Guid = CLSID_XTHREADING_IMPL;

pub const CLSID_XGAME_IMPL: Guid = Guid::new(
    0x973a_344e,
    0x24bf,
    0x4d0f,
    [0x84, 0x57, 0x56, 0xc5, 0x34, 0x89, 0x2b, 0x29],
);
pub const IID_IXGAME_IMPL: Guid = CLSID_XGAME_IMPL;
pub const IID_IXGAME_IMPL2: Guid = Guid::new(
    0x5084_9859,
    0x0ad8,
    0x4f81,
    [0x80, 0xe4, 0x5b, 0xc7, 0x86, 0x26, 0xf8, 0x52],
);
pub const IID_IXGAME_IMPL3: Guid = Guid::new(
    0x2549_f142,
    0x6419,
    0x4a06,
    [0x97, 0xb5, 0x93, 0x1a, 0xab, 0x7c, 0x2f, 0x34],
);

pub const CLSID_XSYSTEM_IMPL: Guid = Guid::new(
    0xe349_bd1a,
    0xfc20,
    0x4e40,
    [0xb9, 0x9c, 0x41, 0x78, 0xcc, 0x6b, 0x40, 0x9f],
);
pub const IID_IXSYSTEM_IMPL: Guid = CLSID_XSYSTEM_IMPL;
pub const IID_IXSYSTEM_IMPL2: Guid = Guid::new(
    0x6fd7_1f09,
    0x7513,
    0x49f0,
    [0x89, 0xbc, 0xbf, 0xaf, 0x5d, 0xf6, 0xf8, 0x52],
);
pub const IID_IXSYSTEM_IMPL3: Guid = Guid::new(
    0x67ce_4bfc,
    0xb1d1,
    0x4ac7,
    [0xbc, 0x3a, 0xcb, 0x92, 0x19, 0xa9, 0x7a, 0x85],
);
pub const IID_IXSYSTEM_IMPL4: Guid = Guid::new(
    0xdadc_2895,
    0x34b0,
    0x4ef5,
    [0xa8, 0x3e, 0x45, 0x11, 0x4d, 0x62, 0x9b, 0x80],
);
pub const IID_IXSYSTEM_IMPL5: Guid = Guid::new(
    0x1861_cf2e,
    0xe18b,
    0x4834,
    [0xa9, 0xf5, 0xb4, 0xa4, 0xe6, 0xef, 0xb4, 0xcf],
);

pub const CLSID_XSYSTEM_ANALYTICS_IMPL: Guid = Guid::new(
    0xb884_675d,
    0xb738,
    0x4a9c,
    [0x81, 0x5d, 0x9a, 0x9a, 0x1e, 0x0c, 0x6c, 0x9b],
);
pub const IID_IXSYSTEM_ANALYTICS_IMPL: Guid = CLSID_XSYSTEM_ANALYTICS_IMPL;

pub const CLSID_XGAMERUNTIME_FEATURE_IMPL: Guid = Guid::new(
    0x8836_fe87,
    0xedb9,
    0x4fe3,
    [0x8d, 0xad, 0x05, 0xf0, 0xd2, 0xcd, 0x5b, 0x40],
);
pub const IID_IXGAMERUNTIME_FEATURE_IMPL: Guid = CLSID_XGAMERUNTIME_FEATURE_IMPL;

pub const CLSID_XNETWORKING_IMPL: Guid = Guid::new(
    0x37e5_6907,
    0x2f10,
    0x41e8,
    [0xb7, 0x2f, 0x36, 0xed, 0xb1, 0x85, 0x33, 0x1a],
);
pub const IID_IXNETWORKING_IMPL: Guid = CLSID_XNETWORKING_IMPL;
pub const IID_IXNETWORKING_IMPL2: Guid = Guid::new(
    0xbf23_46b2,
    0x39af,
    0x4658,
    [0xb5, 0xea, 0x44, 0x71, 0x3c, 0x7e, 0x83, 0xb3],
);

pub const CLSID_XGAMESAVE_IMPL: Guid = Guid::new(
    0x704c_3f58,
    0xe629,
    0x4cc2,
    [0xb1, 0x97, 0x30, 0x51, 0x1b, 0x99, 0x6f, 0xe2],
);
pub const IID_IXGAMESAVE_IMPL: Guid = CLSID_XGAMESAVE_IMPL;
pub const IID_IXGAMESAVE_IMPL2: Guid = Guid::new(
    0x704c_3f58,
    0xe629,
    0x4cc2,
    [0xb1, 0x97, 0x30, 0x51, 0x1b, 0x99, 0x6e, 0xe2],
);
pub const IID_IXGAMESAVE_IMPL3: Guid = Guid::new(
    0x1bff_f3af,
    0xf14a,
    0x40a3,
    [0x8e, 0x35, 0x9a, 0xda, 0x90, 0x65, 0x93, 0xf9],
);

pub type QueryApiImplFn =
    unsafe extern "system" fn(*const Guid, *const Guid, *mut *mut c_void) -> HResult;

#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum XAsyncOp {
    Begin = 0,
    DoWork = 1,
    GetResult = 2,
    Cancel = 3,
    Cleanup = 4,
}

#[repr(C)]
pub struct XAsyncBlock {
    pub queue: *mut c_void,
    pub context: *mut c_void,
    pub callback: Option<unsafe extern "system" fn(*mut XAsyncBlock)>,
    pub internal: [usize; 4],
}

#[repr(C)]
pub struct XAsyncProviderData {
    pub async_block: *mut XAsyncBlock,
    pub buffer_size: usize,
    pub buffer: *mut c_void,
    pub context: *mut c_void,
}

pub type XAsyncProvider =
    unsafe extern "system" fn(XAsyncOp, *const XAsyncProviderData) -> HResult;

pub type XAsyncWork = unsafe extern "system" fn(*mut XAsyncBlock) -> HResult;

pub type XTaskQueueCallback =
    unsafe extern "system" fn(*mut c_void, u8);

pub type XTaskQueueTerminatedCallback =
    unsafe extern "system" fn(*mut c_void);

pub type XTaskQueueMonitorCallback = unsafe extern "system" fn(
    *mut c_void,
    *mut c_void,
    u32,
);

#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct XUserLocalId {
    pub value: u64,
}

pub type XUserHandle = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct XTaskQueueRegistrationToken {
    pub token: u64,
}

pub type XUserChangeEventCallback =
    unsafe extern "system" fn(*mut c_void, XUserLocalId, u32);

#[repr(C)]
pub struct TokenData {
    pub token_size: usize,
    pub signature_size: usize,
    pub token: *const c_char,
    pub signature: *const c_char,
}

#[repr(C)]
pub struct TokenHeader {
    pub name: *const c_char,
    pub value: *const c_char,
}

#[repr(C)]
pub struct TokenUtf16Data {
    pub token_count: usize,
    pub signature_count: usize,
    pub token: *const u16,
    pub signature: *const u16,
}

#[repr(C)]
pub struct TokenUtf16Header {
    pub name: *const u16,
    pub value: *const u16,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct XVersion {
    pub major: u16,
    pub minor: u16,
    pub build: u16,
    pub revision: u16,
}

impl XVersion {
    pub const fn new(major: u16, minor: u16, build: u16, revision: u16) -> Self {
        Self {
            major,
            minor,
            build,
            revision,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct XSystemAnalyticsInfo {
    pub os_version: XVersion,
    pub hosting_os_version: XVersion,
    pub family: [u8; 64],
    pub form: [u8; 64],
}

#[repr(C)]
pub struct XNetworkingConnectivityHint {
    pub connectivity_level: u32,
    pub connectivity_cost: u32,
    pub iana_interface_type: u32,
    pub network_initialized: u8,
    pub approaching_data_limit: u8,
    pub over_data_limit: u8,
    pub roaming: u8,
}

#[repr(C)]
pub struct XNetworkingSecurityInformation {
    pub enabled_http_security_protocol_flags: u32,
    pub thumbprint_count: usize,
    pub thumbprints: *mut c_void,
}

#[repr(C)]
pub struct XNetworkingStatisticsBuffer {
    pub raw: [u64; 5],
}

#[repr(C)]
pub struct XUserVtable {
    pub slots: [usize; 50],
}

#[repr(C)]
pub struct XUserGamertagVtable {
    pub slots: [usize; 4],
}

#[repr(C)]
pub struct XThreadingVtable {
    pub slots: [usize; 31],
}

#[repr(C)]
pub struct XGameVtable {
    pub slots: [usize; 6],
}

#[repr(C)]
pub struct XSystemVtable {
    pub slots: [usize; 9],
}

#[repr(C)]
pub struct XSystemAnalyticsVtable {
    pub slots: [usize; 4],
}

#[repr(C)]
pub struct XGameRuntimeFeatureVtable {
    pub slots: [usize; 4],
}

#[repr(C)]
pub struct XNetworkingVtable {
    pub slots: [usize; 21],
}

#[allow(dead_code)]
pub fn guid_eq(left: *const Guid, right: &Guid) -> bool {
    if left.is_null() {
        return false;
    }
    // SAFETY: callers pass COM GUID pointers backed by readable memory.
    unsafe { *left == *right }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vtable_sizes_match_windows_abi() {
        assert_eq!(core::mem::size_of::<XUserVtable>(), 50 * 8);
        assert_eq!(core::mem::size_of::<XUserGamertagVtable>(), 4 * 8);
        assert_eq!(core::mem::size_of::<XThreadingVtable>(), 31 * 8);
        assert_eq!(core::mem::size_of::<XAsyncBlock>(), 56);
        assert_eq!(core::mem::size_of::<XAsyncProviderData>(), 32);
    }
}
