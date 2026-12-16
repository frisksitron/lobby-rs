//! Exact Pidgin 2.14 (`libpurple 2`) + GLib 2 C ABI definitions and runtime symbol resolution.
//!
//! Resolves symbols directly from the host process (`libpurple.dll` / `libglib-2.0-0.dll` on
//! Windows, `RTLD_DEFAULT` on Unix) so the plugin builds without needing link-time `.lib` or
//! `libpurple-dev` packages.

#![allow(non_camel_case_types, dead_code)]

use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_char, c_int, c_uint, c_ulong, c_void},
    ptr,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

pub const PURPLE_PLUGIN_MAGIC: c_uint = 5;
pub const PURPLE_MAJOR_VERSION: c_uint = 2;
pub const PURPLE_MINOR_VERSION: c_uint = 14;
pub const PURPLE_PLUGIN_PROTOCOL: c_int = 2;

pub const OPT_PROTO_UNIQUE_CHATNAME: c_int = 0x0000_0004;
pub const OPT_PROTO_CHAT_TOPIC: c_int = 0x0000_0008;
pub const OPT_PROTO_NO_PASSWORD: c_int = 0x0000_0010;

pub const PURPLE_DISCONNECTED: c_int = 0;
pub const PURPLE_CONNECTED: c_int = 1;
pub const PURPLE_CONNECTING: c_int = 2;

pub const PURPLE_CONNECTION_ERROR_NETWORK_ERROR: c_int = 0;
pub const PURPLE_CONNECTION_ERROR_AUTHENTICATION_FAILED: c_int = 2;
pub const PURPLE_CONNECTION_ERROR_NAME_IN_USE: c_int = 6;
pub const PURPLE_CONNECTION_ERROR_INVALID_SETTINGS: c_int = 7;

pub const PURPLE_STATUS_OFFLINE: c_int = 1;
pub const PURPLE_STATUS_AVAILABLE: c_int = 2;
pub const PURPLE_STATUS_UNAVAILABLE: c_int = 3;
pub const PURPLE_STATUS_AWAY: c_int = 5;

pub const PURPLE_MESSAGE_SEND: c_int = 0x0001;
pub const PURPLE_MESSAGE_RECV: c_int = 0x0002;
pub const PURPLE_MESSAGE_SYSTEM: c_int = 0x0004;
pub const PURPLE_MESSAGE_DELAYED: c_int = 0x0400;

pub const PURPLE_CBFLAGS_NONE: c_int = 0x0000;
pub const PURPLE_CBFLAGS_VOICE: c_int = 0x0001;
pub const PURPLE_CBFLAGS_AWAY: c_int = 0x0020;

/// Pidgin 2.14.14 on Windows is built with 32-bit MinGW (`SIZEOF_TIME_T == 4`).
#[cfg(all(windows, target_pointer_width = "32"))]
pub type PurpleTimeT = i32;
#[cfg(not(all(windows, target_pointer_width = "32")))]
pub type PurpleTimeT = i64;

pub type gboolean = c_int;
pub type gpointer = *mut c_void;
pub type GSourceFunc = unsafe extern "C" fn(gpointer) -> gboolean;
pub type GDestroyNotify = unsafe extern "C" fn(gpointer);
pub type PurpleRequestInputCb = unsafe extern "C" fn(gpointer, *const c_char);

pub const G_PRIORITY_DEFAULT_IDLE: c_int = 200;

#[repr(C)]
pub struct PurpleBuddyIconSpec {
    pub format: *mut c_char,
    pub min_width: c_int,
    pub min_height: c_int,
    pub max_width: c_int,
    pub max_height: c_int,
    pub max_filesize: usize,
    pub scale_rules: c_int,
}

#[repr(C)]
pub struct ProtoChatEntry {
    pub label: *const c_char,
    pub identifier: *const c_char,
    pub required: gboolean,
    pub is_int: gboolean,
    pub min: c_int,
    pub max: c_int,
    pub secret: gboolean,
}

#[repr(C)]
pub struct PurplePluginProtocolInfo {
    pub options: c_int,
    pub user_splits: *mut c_void,
    pub protocol_options: *mut c_void,
    pub icon_spec: PurpleBuddyIconSpec,
    pub list_icon: Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> *const c_char>,
    pub list_emblem: *const c_void,
    pub status_text: *const c_void,
    pub tooltip_text: *const c_void,
    pub status_types: Option<unsafe extern "C" fn(*mut c_void) -> *mut c_void>,
    pub blist_node_menu: *const c_void,
    pub chat_info: Option<unsafe extern "C" fn(*mut c_void) -> *mut c_void>,
    pub chat_info_defaults: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void>,
    pub login: Option<unsafe extern "C" fn(*mut c_void)>,
    pub close: Option<unsafe extern "C" fn(*mut c_void)>,
    pub send_im: *const c_void,
    pub set_info: *const c_void,
    pub send_typing: *const c_void,
    pub get_info: *const c_void,
    pub set_status: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
    pub set_idle: Option<unsafe extern "C" fn(*mut c_void, c_int)>,
    pub change_passwd: *const c_void,
    pub add_buddy: *const c_void,
    pub add_buddies: *const c_void,
    pub remove_buddy: *const c_void,
    pub remove_buddies: *const c_void,
    pub add_permit: *const c_void,
    pub add_deny: *const c_void,
    pub rem_permit: *const c_void,
    pub rem_deny: *const c_void,
    pub set_permit_deny: *const c_void,
    pub join_chat: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
    pub reject_chat: *const c_void,
    pub get_chat_name: Option<unsafe extern "C" fn(*mut c_void) -> *mut c_char>,
    pub chat_invite: *const c_void,
    pub chat_leave: Option<unsafe extern "C" fn(*mut c_void, c_int)>,
    pub chat_whisper: *const c_void,
    pub chat_send: Option<unsafe extern "C" fn(*mut c_void, c_int, *const c_char, c_int) -> c_int>,
    pub keepalive: *const c_void,
    pub register_user: *const c_void,
    pub get_cb_info: *const c_void,
    pub get_cb_away: *const c_void,
    pub alias_buddy: *const c_void,
    pub group_buddy: *const c_void,
    pub rename_group: *const c_void,
    pub buddy_free: *const c_void,
    pub convo_closed: *const c_void,
    pub normalize: *const c_void,
    pub set_buddy_icon: *const c_void,
    pub remove_group: *const c_void,
    pub get_cb_real_name: *const c_void,
    pub set_chat_topic: *const c_void,
    pub find_blist_chat: *const c_void,
    pub roomlist_get_list: *const c_void,
    pub roomlist_cancel: *const c_void,
    pub roomlist_expand_category: *const c_void,
    pub can_receive_file: *const c_void,
    pub send_file: *const c_void,
    pub new_xfer: *const c_void,
    pub offline_message: *const c_void,
    pub whiteboard_prpl_ops: *const c_void,
    pub send_raw: *const c_void,
    pub roomlist_room_serialize: *const c_void,
    pub unregister_user: *const c_void,
    pub send_attention: *const c_void,
    pub get_attention_types: *const c_void,
    pub struct_size: usize,
    pub get_account_text_table: *const c_void,
    pub initiate_media: *const c_void,
    pub get_media_caps: *const c_void,
    pub get_moods: *const c_void,
    pub set_public_alias: *const c_void,
    pub get_public_alias: *const c_void,
    pub add_buddy_with_invite: *const c_void,
    pub add_buddies_with_invite: *const c_void,
    pub get_cb_alias: *const c_void,
    pub chat_can_receive_file: *const c_void,
    pub chat_send_file: *const c_void,
}

unsafe impl Sync for PurplePluginProtocolInfo {}

#[repr(C)]
pub struct PurplePluginInfo {
    pub magic: c_uint,
    pub major_version: c_uint,
    pub minor_version: c_uint,
    pub plugin_type: c_int,
    pub ui_requirement: *const c_char,
    pub flags: c_ulong,
    pub dependencies: *mut c_void,
    pub priority: c_int,
    pub id: *const c_char,
    pub name: *const c_char,
    pub version: *const c_char,
    pub summary: *const c_char,
    pub description: *const c_char,
    pub author: *const c_char,
    pub homepage: *const c_char,
    pub load: Option<unsafe extern "C" fn(*mut PurplePlugin) -> gboolean>,
    pub unload: Option<unsafe extern "C" fn(*mut PurplePlugin) -> gboolean>,
    pub destroy: Option<unsafe extern "C" fn(*mut PurplePlugin)>,
    pub ui_info: *mut c_void,
    pub extra_info: *mut c_void,
    pub prefs_info: *mut c_void,
    pub actions: *const c_void,
    pub reserved1: *const c_void,
    pub reserved2: *const c_void,
    pub reserved3: *const c_void,
    pub reserved4: *const c_void,
}

unsafe impl Sync for PurplePluginInfo {}

#[repr(C)]
pub struct PurplePlugin {
    pub native_plugin: gboolean,
    pub loaded: gboolean,
    pub handle: *mut c_void,
    pub path: *mut c_char,
    pub info: *mut PurplePluginInfo,
    pub error: *mut c_char,
    pub ipc_data: *mut c_void,
    pub extra: *mut c_void,
    pub unloadable: gboolean,
    pub dependent_plugins: *mut c_void,
    pub reserved1: *const c_void,
    pub reserved2: *const c_void,
    pub reserved3: *const c_void,
    pub reserved4: *const c_void,
}

/// Resolved runtime function pointers into libpurple + GLib.
pub struct Api {
    pub purple_plugin_register: unsafe extern "C" fn(*mut PurplePlugin) -> gboolean,
    pub purple_account_option_string_new:
        unsafe extern "C" fn(*const c_char, *const c_char, *const c_char) -> *mut c_void,
    pub purple_account_get_username: unsafe extern "C" fn(*const c_void) -> *const c_char,
    pub purple_account_get_string:
        unsafe extern "C" fn(*const c_void, *const c_char, *const c_char) -> *const c_char,
    pub purple_account_get_connection: unsafe extern "C" fn(*const c_void) -> *mut c_void,
    pub purple_account_get_active_status: unsafe extern "C" fn(*const c_void) -> *mut c_void,
    pub purple_connection_set_state: unsafe extern "C" fn(*mut c_void, c_int),
    pub purple_connection_update_progress:
        unsafe extern "C" fn(*mut c_void, *const c_char, usize, usize),
    pub purple_connection_error_reason: unsafe extern "C" fn(*mut c_void, c_int, *const c_char),
    pub purple_connection_get_account: unsafe extern "C" fn(*const c_void) -> *mut c_void,
    pub purple_connection_get_protocol_data: unsafe extern "C" fn(*const c_void) -> *mut c_void,
    pub purple_connection_set_protocol_data: unsafe extern "C" fn(*mut c_void, *mut c_void),
    pub purple_status_type_new_full: unsafe extern "C" fn(
        c_int,
        *const c_char,
        *const c_char,
        gboolean,
        gboolean,
        gboolean,
    ) -> *mut c_void,
    pub purple_status_get_id: unsafe extern "C" fn(*const c_void) -> *const c_char,
    pub purple_request_input: unsafe extern "C" fn(
        *mut c_void,
        *const c_char,
        *const c_char,
        *const c_char,
        *const c_char,
        gboolean,
        gboolean,
        *mut c_char,
        *const c_char,
        *const c_void,
        *const c_char,
        *const c_void,
        *mut c_void,
        *const c_char,
        *mut c_void,
        *mut c_void,
    ) -> *mut c_void,
    pub purple_request_close_with_handle: unsafe extern "C" fn(*mut c_void),
    pub serv_got_joined_chat:
        unsafe extern "C" fn(*mut c_void, c_int, *const c_char) -> *mut c_void,
    pub serv_got_chat_in:
        unsafe extern "C" fn(*mut c_void, c_int, *const c_char, c_int, *const c_char, PurpleTimeT),
    pub serv_got_chat_left: unsafe extern "C" fn(*mut c_void, c_int),
    pub purple_find_chat: unsafe extern "C" fn(*const c_void, c_int) -> *mut c_void,
    pub purple_conversation_get_chat_data: unsafe extern "C" fn(*const c_void) -> *mut c_void,
    pub purple_conversation_write:
        unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, c_int, PurpleTimeT),
    pub purple_conv_chat_set_nick: unsafe extern "C" fn(*mut c_void, *const c_char),
    pub purple_conv_chat_add_user:
        unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, c_int, gboolean),
    pub purple_conv_chat_remove_user:
        unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char),
    pub purple_conv_chat_rename_user:
        unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char),
    pub purple_conv_chat_user_set_flags: unsafe extern "C" fn(*mut c_void, *const c_char, c_int),
    pub purple_conv_chat_find_user: unsafe extern "C" fn(*mut c_void, *const c_char) -> gboolean,
    pub purple_conv_chat_clear_users: unsafe extern "C" fn(*mut c_void),
    pub purple_conv_chat_set_topic: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char),
    pub purple_user_dir: unsafe extern "C" fn() -> *const c_char,
    pub g_list_append: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void,
    pub g_idle_add_full:
        unsafe extern "C" fn(c_int, GSourceFunc, gpointer, Option<GDestroyNotify>) -> c_uint,
    pub g_source_remove: unsafe extern "C" fn(c_uint) -> gboolean,
    pub g_malloc0: unsafe extern "C" fn(usize) -> *mut c_void,
    pub g_strdup: unsafe extern "C" fn(*const c_char) -> *mut c_char,
    pub g_free: unsafe extern "C" fn(*mut c_void),
    pub g_hash_table_new_full: unsafe extern "C" fn(
        *const c_void,
        *const c_void,
        *const c_void,
        *const c_void,
    ) -> *mut c_void,
    pub g_hash_table_insert: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void),
    pub g_hash_table_lookup: unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void,
    pub g_str_hash: *const c_void,
    pub g_str_equal: *const c_void,
}

unsafe impl Sync for Api {}
unsafe impl Send for Api {}

static API: OnceLock<Option<Api>> = OnceLock::new();

#[cfg(windows)]
unsafe extern "system" {
    fn GetModuleHandleA(lp_module_name: *const c_char) -> *mut c_void;
    fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const c_char) -> *const c_void;
}

#[cfg(windows)]
unsafe fn lookup_in(module: *mut c_void, name: &CStr) -> Option<*const c_void> {
    if module.is_null() {
        return None;
    }
    let p = unsafe { GetProcAddress(module, name.as_ptr()) };
    (!p.is_null()).then_some(p)
}

#[cfg(unix)]
unsafe fn lookup_default(name: &CStr) -> Option<*const c_void> {
    let p = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
    (!p.is_null()).then_some(p.cast_const())
}

unsafe fn load_api() -> Option<Api> {
    #[cfg(windows)]
    let (h_purple, h_glib) = unsafe {
        let hp = GetModuleHandleA(c"libpurple.dll".as_ptr());
        let hg = GetModuleHandleA(c"libglib-2.0-0.dll".as_ptr());
        if hp.is_null() || hg.is_null() {
            return None;
        }
        (hp, hg)
    };

    macro_rules! p_sym {
        ($name:literal) => {{
            #[cfg(windows)]
            let ptr = unsafe {
                lookup_in(
                    h_purple,
                    CStr::from_bytes_with_nul(concat!($name, "\0").as_bytes()).unwrap(),
                )?
            };
            #[cfg(unix)]
            let ptr = unsafe {
                lookup_default(CStr::from_bytes_with_nul(concat!($name, "\0").as_bytes()).unwrap())?
            };
            unsafe { std::mem::transmute_copy(&ptr) }
        }};
    }

    macro_rules! g_sym {
        ($name:literal) => {{
            #[cfg(windows)]
            let ptr = unsafe {
                lookup_in(
                    h_glib,
                    CStr::from_bytes_with_nul(concat!($name, "\0").as_bytes()).unwrap(),
                )?
            };
            #[cfg(unix)]
            let ptr = unsafe {
                lookup_default(CStr::from_bytes_with_nul(concat!($name, "\0").as_bytes()).unwrap())?
            };
            unsafe { std::mem::transmute_copy(&ptr) }
        }};
    }

    macro_rules! g_raw {
        ($name:literal) => {{
            #[cfg(windows)]
            {
                unsafe {
                    lookup_in(
                        h_glib,
                        CStr::from_bytes_with_nul(concat!($name, "\0").as_bytes()).unwrap(),
                    )?
                }
            }
            #[cfg(unix)]
            {
                unsafe {
                    lookup_default(
                        CStr::from_bytes_with_nul(concat!($name, "\0").as_bytes()).unwrap(),
                    )?
                }
            }
        }};
    }

    Some(Api {
        purple_plugin_register: p_sym!("purple_plugin_register"),
        purple_account_option_string_new: p_sym!("purple_account_option_string_new"),
        purple_account_get_username: p_sym!("purple_account_get_username"),
        purple_account_get_string: p_sym!("purple_account_get_string"),
        purple_account_get_connection: p_sym!("purple_account_get_connection"),
        purple_account_get_active_status: p_sym!("purple_account_get_active_status"),
        purple_connection_set_state: p_sym!("purple_connection_set_state"),
        purple_connection_update_progress: p_sym!("purple_connection_update_progress"),
        purple_connection_error_reason: p_sym!("purple_connection_error_reason"),
        purple_connection_get_account: p_sym!("purple_connection_get_account"),
        purple_connection_get_protocol_data: p_sym!("purple_connection_get_protocol_data"),
        purple_connection_set_protocol_data: p_sym!("purple_connection_set_protocol_data"),
        purple_status_type_new_full: p_sym!("purple_status_type_new_full"),
        purple_status_get_id: p_sym!("purple_status_get_id"),
        purple_request_input: p_sym!("purple_request_input"),
        purple_request_close_with_handle: p_sym!("purple_request_close_with_handle"),
        serv_got_joined_chat: p_sym!("serv_got_joined_chat"),
        serv_got_chat_in: p_sym!("serv_got_chat_in"),
        serv_got_chat_left: p_sym!("serv_got_chat_left"),
        purple_find_chat: p_sym!("purple_find_chat"),
        purple_conversation_get_chat_data: p_sym!("purple_conversation_get_chat_data"),
        purple_conversation_write: p_sym!("purple_conversation_write"),
        purple_conv_chat_set_nick: p_sym!("purple_conv_chat_set_nick"),
        purple_conv_chat_add_user: p_sym!("purple_conv_chat_add_user"),
        purple_conv_chat_remove_user: p_sym!("purple_conv_chat_remove_user"),
        purple_conv_chat_rename_user: p_sym!("purple_conv_chat_rename_user"),
        purple_conv_chat_user_set_flags: p_sym!("purple_conv_chat_user_set_flags"),
        purple_conv_chat_find_user: p_sym!("purple_conv_chat_find_user"),
        purple_conv_chat_clear_users: p_sym!("purple_conv_chat_clear_users"),
        purple_conv_chat_set_topic: p_sym!("purple_conv_chat_set_topic"),
        purple_user_dir: p_sym!("purple_user_dir"),
        g_list_append: g_sym!("g_list_append"),
        g_idle_add_full: g_sym!("g_idle_add_full"),
        g_source_remove: g_sym!("g_source_remove"),
        g_malloc0: g_sym!("g_malloc0"),
        g_strdup: g_sym!("g_strdup"),
        g_free: g_sym!("g_free"),
        g_hash_table_new_full: g_sym!("g_hash_table_new_full"),
        g_hash_table_insert: g_sym!("g_hash_table_insert"),
        g_hash_table_lookup: g_sym!("g_hash_table_lookup"),
        g_str_hash: g_raw!("g_str_hash"),
        g_str_equal: g_raw!("g_str_equal"),
    })
}

pub fn api() -> Option<&'static Api> {
    API.get_or_init(|| unsafe { load_api() }).as_ref()
}

pub fn to_cstring(s: &str) -> CString {
    let clean = s.replace('\0', "");
    CString::new(clean).unwrap_or_else(|_| CString::new("").unwrap())
}

/// Converts a nullable C string pointer into an owned UTF-8 `String`.
///
/// # Safety
/// If `p` is non-null, it must point to a valid NUL-terminated C string.
pub unsafe fn from_cstr(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(p).to_string_lossy().into_owned() }
    }
}

struct IdleTask {
    source_id: c_uint,
    task: Option<Box<dyn FnOnce() + Send + 'static>>,
}

static PENDING_IDLES: OnceLock<Mutex<HashMap<c_uint, usize>>> = OnceLock::new();
static UNLOADING: AtomicBool = AtomicBool::new(false);

fn pending_idles() -> &'static Mutex<HashMap<c_uint, usize>> {
    PENDING_IDLES.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn mark_loaded() {
    let _guard = pending_idles().lock().unwrap_or_else(|e| e.into_inner());
    UNLOADING.store(false, Ordering::SeqCst);
}

/// Marks the plugin as unloading and cancels all queued GLib idle callbacks so no new idle
/// callbacks can be scheduled after this returns.
pub fn mark_unloading() {
    let Some(api) = api() else {
        UNLOADING.store(true, Ordering::SeqCst);
        return;
    };
    let ids: Vec<c_uint> = {
        let mut guard = pending_idles().lock().unwrap_or_else(|e| e.into_inner());
        UNLOADING.store(true, Ordering::SeqCst);
        guard.drain().map(|(id, _)| id).collect()
    };
    for id in ids {
        unsafe {
            (api.g_source_remove)(id);
        }
    }
}

/// Schedules a closure to run once on GLib's main loop thread (safe to call from any thread),
/// associated with `owner` so pending sources can be removed on connection close or plugin unload.
pub fn run_on_main_thread(owner: usize, f: impl FnOnce() + Send + 'static) {
    if UNLOADING.load(Ordering::SeqCst) {
        return;
    }
    let Some(api) = api() else {
        return;
    };
    let mut guard = pending_idles().lock().unwrap_or_else(|e| e.into_inner());
    if UNLOADING.load(Ordering::SeqCst) {
        return;
    }
    let boxed = Box::new(IdleTask {
        source_id: 0,
        task: Some(Box::new(f)),
    });
    let raw = Box::into_raw(boxed);
    // Hold the map lock across `g_idle_add_full` so `source_id` is written before the main loop
    // can invoke `idle_trampoline` / `idle_destroy`.
    let id = unsafe {
        let id = (api.g_idle_add_full)(
            G_PRIORITY_DEFAULT_IDLE,
            idle_trampoline,
            raw.cast::<c_void>(),
            Some(idle_destroy),
        );
        if id != 0 {
            (*raw).source_id = id;
        }
        id
    };
    if id != 0 {
        guard.insert(id, owner);
    } else {
        unsafe {
            drop(Box::from_raw(raw));
        }
    }
}

/// Cancels every queued GLib idle callback belonging to `owner` (must be called on GLib main loop).
pub fn cancel_idle_sources_for(owner: usize) {
    let Some(api) = api() else {
        return;
    };
    let ids: Vec<c_uint> = {
        let mut guard = pending_idles().lock().unwrap_or_else(|e| e.into_inner());
        let matching: Vec<c_uint> = guard
            .iter()
            .filter_map(|(&id, &o)| (o == owner).then_some(id))
            .collect();
        for id in &matching {
            guard.remove(id);
        }
        matching
    };
    for id in ids {
        unsafe {
            (api.g_source_remove)(id);
        }
    }
}

/// Cancels all queued GLib idle callbacks across all connections (for plugin unload).
pub fn cancel_all_idle_sources() {
    let Some(api) = api() else {
        return;
    };
    let ids: Vec<c_uint> = {
        let mut guard = pending_idles().lock().unwrap_or_else(|e| e.into_inner());
        guard.drain().map(|(id, _)| id).collect()
    };
    for id in ids {
        unsafe {
            (api.g_source_remove)(id);
        }
    }
}

unsafe extern "C" fn idle_trampoline(data: gpointer) -> gboolean {
    let _ = std::panic::catch_unwind(|| {
        if !data.is_null() {
            let task = {
                // Synchronize with `run_on_main_thread` before reading `source_id`.
                let mut guard = pending_idles().lock().unwrap_or_else(|e| e.into_inner());
                let slot = unsafe { &mut *data.cast::<IdleTask>() };
                if slot.source_id != 0 {
                    guard.remove(&slot.source_id);
                }
                slot.task.take()
            };
            if let Some(task) = task {
                task();
            }
        }
    });
    // Return FALSE (0) so GLib removes the one-shot idle source and calls `idle_destroy`.
    0
}

unsafe extern "C" fn idle_destroy(data: gpointer) {
    let _ = std::panic::catch_unwind(|| {
        if !data.is_null() {
            let slot = {
                let mut guard = pending_idles().lock().unwrap_or_else(|e| e.into_inner());
                let slot = unsafe { Box::from_raw(data.cast::<IdleTask>()) };
                if slot.source_id != 0 {
                    guard.remove(&slot.source_id);
                }
                slot
            };
            drop(slot);
        }
    });
}

pub fn time_t_from_secs(secs: i64) -> PurpleTimeT {
    secs as PurpleTimeT
}

pub fn null_ptr<T>() -> *mut T {
    ptr::null_mut()
}
