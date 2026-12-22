//! The part of VISE's C ABI (`sdk/include/vise.h`, ABI 1.10) this plugin uses. Field order and
//! sizes follow the header exactly; tables are only ever appended to, so a prefix is enough.
#![allow(dead_code)]

use std::ffi::c_void;

pub const ABI_MAJOR: u16 = 1;
pub const ABI_MINOR: u16 = 6; // hooks (1.6) and pause entries (1.5) are all this needs

pub type Status = i32;
pub const EMIT_DEFERRED: u32 = 1;
pub const EMIT_EXCLUDE_SELF: u32 = 2;
pub const OK: Status = 0;
pub const ERR_NOT_SUPPORTED: Status = 3;
pub const ERR_NOT_FOUND: Status = 6;
pub const ERR_UNAVAILABLE: Status = 7;

pub const LOG_INFO: i32 = 2;
pub const LOG_WARN: i32 = 3;
pub const LOG_ERROR: i32 = 4;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StrView {
    pub data: *const u8,
    pub len: usize,
}

impl StrView {
    pub fn of(s: &'static str) -> Self {
        Self { data: s.as_ptr(), len: s.len() }
    }
    pub fn tmp(s: &str) -> Self {
        Self { data: s.as_ptr(), len: s.len() }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Handle {
    pub id: u32,
    pub generation: u32,
}

pub type TickFn = unsafe extern "C" fn(*mut c_void, f64);
pub type KeyFn = unsafe extern "C" fn(*mut c_void, u32, i32, u32);
pub type EventFn = unsafe extern "C" fn(*mut c_void, StrView, StrView);
pub type PauseSelectFn = unsafe extern "C" fn(*mut c_void, Handle) -> i32;
pub type PauseCommandFn = unsafe extern "C" fn(*mut c_void, Handle, *const c_void) -> i32;
type Any = *const c_void;

#[repr(C)]
pub struct TargetImageInfo {
    pub size: u32,
    pub coff_timestamp: u32,
    pub base_address: u64,
    pub image_size: u64,
    pub build: StrView,
}

#[repr(C)]
pub struct PauseEntryDesc {
    pub size: u32,
    pub flags: u32,
    pub label: StrView,
    pub on_select: PauseSelectFn,
    pub on_command: Option<PauseCommandFn>,
    pub user: *mut c_void,
    pub icon_kind: u32,
    pub icon_index: u32,
    pub icon_key: u64,
}

#[repr(C)]
pub struct HookDesc {
    pub size: u32,
    pub flags: u32,
    pub target_rva: u64,
    pub detour: *const c_void,
    pub original: *mut *const c_void,
    pub expected: *const u8,
    pub expected_len: u32,
    pub reserved: u32,
}

#[repr(C)]
pub struct HostApi {
    pub size: u32,
    pub abi_major: u16,
    pub abi_minor: u16,
    pub ctx: *mut c_void,
    pub log: unsafe extern "C" fn(*mut c_void, i32, StrView),
    pub register_tick: unsafe extern "C" fn(*mut c_void, TickFn, *mut c_void, *mut Handle) -> Status,
    pub unregister_tick: Any,
    pub query_capability: unsafe extern "C" fn(*mut c_void, StrView, *mut i32) -> Status,
    pub register_ui: Any,
    pub unregister_ui: Any,
    pub invoke_native: Any,
    pub invoke_interface: Any,
    pub resolve_native_name: Any,
    pub is_menu_open: Any,
    pub target_image: unsafe extern "C" fn(*mut c_void, *mut TargetImageInfo) -> Status,
    pub subscribe_event: unsafe extern "C" fn(*mut c_void, StrView, EventFn, *mut c_void, *mut Handle) -> Status,
    pub unsubscribe_event: Any,
    pub emit_event: unsafe extern "C" fn(*mut c_void, StrView, StrView, u32) -> Status,
    pub register_script: Any,
    pub unregister_script: Any,
    pub script_wait: Any,
    pub register_hud: Any,
    pub unregister_hud: Any,
    pub register_key: unsafe extern "C" fn(*mut c_void, KeyFn, *mut c_void, *mut Handle) -> Status,
    pub unregister_key: Any,
    pub register_pause_entry: unsafe extern "C" fn(*mut c_void, *const PauseEntryDesc, *mut Handle) -> Status,
    pub unregister_pause_entry: unsafe extern "C" fn(*mut c_void, Handle) -> Status,
    pub set_pause_page_active: Any,
    pub return_to_pause_entry: Any,
    pub register_hook: unsafe extern "C" fn(*mut c_void, *const HookDesc, *mut Handle) -> Status,
    pub unregister_hook: Any,
}

#[repr(C)]
pub struct PluginInfo {
    pub size: u32,
    pub abi_major: u16,
    pub abi_minor: u16,
    pub name: StrView,
    pub version: StrView,
    pub author: StrView,
}

/// Offset of a host table field, to check the host is new enough to have it.
pub fn has(host: &HostApi, end: usize) -> bool {
    host.size as usize >= end
}
