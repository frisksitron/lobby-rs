//! Standalone Pidgin 2.14 (`libpurple 2`) protocol plugin for Lobby Protocol v1.
//!
//! Built strictly against `spec/generated/openapi.json` and `spec/PROTOCOL.md` with zero
//! workspace dependencies. Connects to any compliant Lobby v1 server over REST + SSE.

pub mod format;
pub mod protocol;
pub mod purple;
pub mod tokens;
mod ui;
pub mod worker;

use std::{
    collections::HashMap,
    ffi::{c_char, c_int, c_void},
    panic::catch_unwind,
    path::PathBuf,
    ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use crate::{
    format::html_to_markdown,
    protocol::Member,
    purple::{
        Api, OPT_PROTO_CHAT_TOPIC, OPT_PROTO_NO_PASSWORD, OPT_PROTO_UNIQUE_CHATNAME,
        PURPLE_CONNECTING, PURPLE_MAJOR_VERSION, PURPLE_MINOR_VERSION, PURPLE_PLUGIN_MAGIC,
        PURPLE_PLUGIN_PROTOCOL, PURPLE_STATUS_AVAILABLE, PURPLE_STATUS_AWAY, PURPLE_STATUS_OFFLINE,
        PURPLE_STATUS_UNAVAILABLE, ProtoChatEntry, PurpleBuddyIconSpec, PurplePlugin,
        PurplePluginInfo, PurplePluginProtocolInfo, api, cancel_idle_sources_for, from_cstr,
        gboolean, mark_loaded, mark_unloading, run_on_main_thread,
    },
    tokens::TokenStore,
    ui::handle_ui_event,
    worker::{AccountConfig, UiEvent, WorkerCmd, WorkerHandle, active_worker_count},
};

pub(crate) const LOBBY_CHAT_ID: c_int = 1;
const SERVER_URL_OPT: &std::ffi::CStr = c"server_url";

pub(crate) struct ConnContext {
    pub(crate) alive: Arc<AtomicBool>,
    pub(crate) worker: Option<WorkerHandle>,
    pub(crate) lobby_name: String,
    pub(crate) me_id: String,
    pub(crate) me_username: String,
    pub(crate) manual_presence: String,
    pub(crate) members_by_id: HashMap<String, Member>,
}

static mut PRPL_INFO: PurplePluginProtocolInfo = PurplePluginProtocolInfo {
    options: OPT_PROTO_NO_PASSWORD | OPT_PROTO_UNIQUE_CHATNAME | OPT_PROTO_CHAT_TOPIC,
    user_splits: ptr::null_mut(),
    protocol_options: ptr::null_mut(),
    icon_spec: PurpleBuddyIconSpec {
        format: ptr::null_mut(),
        min_width: 0,
        min_height: 0,
        max_width: 0,
        max_height: 0,
        max_filesize: 0,
        scale_rules: 0,
    },
    list_icon: Some(cb_list_icon),
    list_emblem: ptr::null(),
    status_text: ptr::null(),
    tooltip_text: ptr::null(),
    status_types: Some(cb_status_types),
    blist_node_menu: ptr::null(),
    chat_info: Some(cb_chat_info),
    chat_info_defaults: Some(cb_chat_info_defaults),
    login: Some(cb_login),
    close: Some(cb_close),
    send_im: ptr::null(),
    set_info: ptr::null(),
    send_typing: ptr::null(),
    get_info: ptr::null(),
    set_status: Some(cb_set_status),
    set_idle: Some(cb_set_idle),
    change_passwd: ptr::null(),
    add_buddy: ptr::null(),
    add_buddies: ptr::null(),
    remove_buddy: ptr::null(),
    remove_buddies: ptr::null(),
    add_permit: ptr::null(),
    add_deny: ptr::null(),
    rem_permit: ptr::null(),
    rem_deny: ptr::null(),
    set_permit_deny: ptr::null(),
    join_chat: Some(cb_join_chat),
    reject_chat: ptr::null(),
    get_chat_name: Some(cb_get_chat_name),
    chat_invite: ptr::null(),
    chat_leave: Some(cb_chat_leave),
    chat_whisper: ptr::null(),
    chat_send: Some(cb_chat_send),
    keepalive: ptr::null(),
    register_user: ptr::null(),
    get_cb_info: ptr::null(),
    get_cb_away: ptr::null(),
    alias_buddy: ptr::null(),
    group_buddy: ptr::null(),
    rename_group: ptr::null(),
    buddy_free: ptr::null(),
    convo_closed: ptr::null(),
    normalize: ptr::null(),
    set_buddy_icon: ptr::null(),
    remove_group: ptr::null(),
    get_cb_real_name: ptr::null(),
    set_chat_topic: ptr::null(),
    find_blist_chat: ptr::null(),
    roomlist_get_list: ptr::null(),
    roomlist_cancel: ptr::null(),
    roomlist_expand_category: ptr::null(),
    can_receive_file: ptr::null(),
    send_file: ptr::null(),
    new_xfer: ptr::null(),
    offline_message: ptr::null(),
    whiteboard_prpl_ops: ptr::null(),
    send_raw: ptr::null(),
    roomlist_room_serialize: ptr::null(),
    unregister_user: ptr::null(),
    send_attention: ptr::null(),
    get_attention_types: ptr::null(),
    struct_size: std::mem::size_of::<PurplePluginProtocolInfo>(),
    get_account_text_table: ptr::null(),
    initiate_media: ptr::null(),
    get_media_caps: ptr::null(),
    get_moods: ptr::null(),
    set_public_alias: ptr::null(),
    get_public_alias: ptr::null(),
    add_buddy_with_invite: ptr::null(),
    add_buddies_with_invite: ptr::null(),
    get_cb_alias: ptr::null(),
    chat_can_receive_file: ptr::null(),
    chat_send_file: ptr::null(),
};

static mut PLUGIN_INFO: PurplePluginInfo = PurplePluginInfo {
    magic: PURPLE_PLUGIN_MAGIC,
    major_version: PURPLE_MAJOR_VERSION,
    minor_version: PURPLE_MINOR_VERSION,
    plugin_type: PURPLE_PLUGIN_PROTOCOL,
    ui_requirement: ptr::null(),
    flags: 0,
    dependencies: ptr::null_mut(),
    priority: 0,
    id: c"prpl-lobby".as_ptr(),
    name: c"Lobby".as_ptr(),
    version: c"0.1.0".as_ptr(),
    summary: c"Lobby Protocol v1 plugin for Pidgin".as_ptr(),
    description: c"Connects Pidgin to any Lobby Protocol v1 server over REST and SSE.".as_ptr(),
    author: c"Lobby contributors".as_ptr(),
    homepage: c"https://github.com/lobby-rs/lobby-rs".as_ptr(),
    load: Some(cb_plugin_load),
    unload: Some(cb_plugin_unload),
    destroy: None,
    ui_info: ptr::null_mut(),
    extra_info: ptr::null_mut(),
    prefs_info: ptr::null_mut(),
    actions: ptr::null(),
    reserved1: ptr::null(),
    reserved2: ptr::null(),
    reserved3: ptr::null(),
    reserved4: ptr::null(),
};

/// Standard libpurple 2 plugin entry point exported by the shared library.
///
/// # Safety
/// Called by `libpurple` during plugin discovery with a valid `PurplePlugin` pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn purple_init_plugin(plugin: *mut PurplePlugin) -> gboolean {
    let res = catch_unwind(|| {
        if plugin.is_null() {
            return 0;
        }
        let Some(api) = api() else {
            return 0;
        };
        unsafe {
            let prpl = &raw mut PRPL_INFO;
            if (*prpl).protocol_options.is_null() {
                let opt = (api.purple_account_option_string_new)(
                    c"Lobby Server URL".as_ptr(),
                    SERVER_URL_OPT.as_ptr(),
                    c"".as_ptr(),
                );
                (*prpl).protocol_options = (api.g_list_append)(ptr::null_mut(), opt);
            }
            let info = &raw mut PLUGIN_INFO;
            (*info).extra_info = prpl.cast::<c_void>();
            (*plugin).info = info;
            (api.purple_plugin_register)(plugin)
        }
    });
    res.unwrap_or(0)
}

unsafe extern "C" fn cb_plugin_load(_plugin: *mut PurplePlugin) -> gboolean {
    let _ = catch_unwind(mark_loaded);
    1
}

unsafe extern "C" fn cb_plugin_unload(_plugin: *mut PurplePlugin) -> gboolean {
    catch_unwind(|| {
        mark_unloading();
        // Wait up to 6 s (> SSE_READ_TIMEOUT) for any detached worker/SSE threads to exit so
        // libpurple never unmaps the shared library while plugin code is still executing.
        let deadline = Instant::now() + Duration::from_secs(6);
        while active_worker_count() > 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        if active_worker_count() > 0 {
            mark_loaded();
            0
        } else {
            1
        }
    })
    .unwrap_or(0)
}

unsafe extern "C" fn cb_list_icon(_account: *mut c_void, _buddy: *mut c_void) -> *const c_char {
    c"lobby".as_ptr()
}

unsafe extern "C" fn cb_status_types(_account: *mut c_void) -> *mut c_void {
    catch_unwind(|| {
        let Some(api) = api() else {
            return ptr::null_mut();
        };
        unsafe {
            let mut list = ptr::null_mut();
            for (kind, id, label) in [
                (PURPLE_STATUS_AVAILABLE, c"online", c"Online"),
                (PURPLE_STATUS_AWAY, c"idle", c"Away"),
                (PURPLE_STATUS_UNAVAILABLE, c"dnd", c"Do Not Disturb"),
                (PURPLE_STATUS_OFFLINE, c"offline", c"Offline"),
            ] {
                let st =
                    (api.purple_status_type_new_full)(kind, id.as_ptr(), label.as_ptr(), 1, 1, 0);
                list = (api.g_list_append)(list, st);
            }
            list
        }
    })
    .unwrap_or(ptr::null_mut())
}

unsafe extern "C" fn cb_chat_info(_gc: *mut c_void) -> *mut c_void {
    catch_unwind(|| {
        let Some(api) = api() else {
            return ptr::null_mut();
        };
        unsafe {
            let entry =
                (api.g_malloc0)(std::mem::size_of::<ProtoChatEntry>()).cast::<ProtoChatEntry>();
            if entry.is_null() {
                return ptr::null_mut();
            }
            (*entry).label = c"_Lobby:".as_ptr();
            (*entry).identifier = c"room".as_ptr();
            (*entry).required = 1;
            (api.g_list_append)(ptr::null_mut(), entry.cast::<c_void>())
        }
    })
    .unwrap_or(ptr::null_mut())
}

unsafe extern "C" fn cb_chat_info_defaults(
    _gc: *mut c_void,
    chat_name: *const c_char,
) -> *mut c_void {
    catch_unwind(|| {
        let Some(api) = api() else {
            return ptr::null_mut();
        };
        unsafe {
            let defaults = (api.g_hash_table_new_full)(
                api.g_str_hash,
                api.g_str_equal,
                ptr::null(),
                api.g_free as *const c_void,
            );
            let name = if chat_name.is_null() {
                c"Lobby".as_ptr()
            } else {
                chat_name
            };
            (api.g_hash_table_insert)(
                defaults,
                c"room".as_ptr().cast_mut().cast::<c_void>(),
                (api.g_strdup)(name).cast::<c_void>(),
            );
            defaults
        }
    })
    .unwrap_or(ptr::null_mut())
}

unsafe extern "C" fn cb_get_chat_name(components: *mut c_void) -> *mut c_char {
    catch_unwind(|| {
        let Some(api) = api() else {
            return ptr::null_mut();
        };
        unsafe {
            let found = if components.is_null() {
                ptr::null_mut()
            } else {
                (api.g_hash_table_lookup)(components, c"room".as_ptr().cast::<c_void>())
            };
            let ptr_name = if found.is_null() {
                c"Lobby".as_ptr()
            } else {
                found.cast::<c_char>()
            };
            (api.g_strdup)(ptr_name)
        }
    })
    .unwrap_or(ptr::null_mut())
}

unsafe extern "C" fn cb_login(account: *mut c_void) {
    let _ = catch_unwind(|| {
        if account.is_null() {
            return;
        }
        let Some(api) = api() else {
            return;
        };
        unsafe {
            let gc = (api.purple_account_get_connection)(account);
            if gc.is_null() {
                return;
            }
            (api.purple_connection_set_state)(gc, PURPLE_CONNECTING);

            let email = from_cstr((api.purple_account_get_username)(account));
            let origin = from_cstr((api.purple_account_get_string)(
                account,
                SERVER_URL_OPT.as_ptr(),
                c"".as_ptr(),
            ));
            let user_dir = from_cstr((api.purple_user_dir)());
            let token_path = if user_dir.is_empty() {
                PathBuf::from("lobby-tokens.json")
            } else {
                PathBuf::from(user_dir).join("lobby-tokens.json")
            };

            let active_status = (api.purple_account_get_active_status)(account);
            let initial_presence = if active_status.is_null() {
                "online".to_owned()
            } else {
                map_status_id(&from_cstr((api.purple_status_get_id)(active_status)))
                    .unwrap_or("online")
                    .to_owned()
            };

            let alive = Arc::new(AtomicBool::new(true));
            let alive_for_sink = alive.clone();
            let gc_addr = gc as usize;

            let sink = Arc::new(move |ev: UiEvent| {
                let alive_inner = alive_for_sink.clone();
                run_on_main_thread(gc_addr, move || {
                    if !alive_inner.load(Ordering::SeqCst) {
                        return;
                    }
                    handle_ui_event(gc_addr as *mut c_void, ev);
                });
            });

            let worker = WorkerHandle::spawn(
                AccountConfig {
                    origin,
                    email,
                    initial_presence: initial_presence.clone(),
                    token_store: TokenStore::new(token_path),
                },
                sink,
            );

            let ctx = Box::new(ConnContext {
                alive,
                worker: Some(worker),
                lobby_name: "Lobby".to_owned(),
                me_id: String::new(),
                me_username: String::new(),
                manual_presence: initial_presence,
                members_by_id: HashMap::new(),
            });
            (api.purple_connection_set_protocol_data)(gc, Box::into_raw(ctx).cast::<c_void>());
        }
    });
}

unsafe extern "C" fn cb_close(gc: *mut c_void) {
    let _ = catch_unwind(|| {
        if gc.is_null() {
            return;
        }
        let Some(api) = api() else {
            return;
        };
        unsafe {
            let raw = (api.purple_connection_get_protocol_data)(gc);
            (api.purple_connection_set_protocol_data)(gc, ptr::null_mut());
            let mut ctx = if raw.is_null() {
                None
            } else {
                Some(Box::from_raw(raw.cast::<ConnContext>()))
            };
            if let Some(c) = ctx.as_ref() {
                c.alive.store(false, Ordering::SeqCst);
            }
            cancel_idle_sources_for(gc as usize);
            (api.purple_request_close_with_handle)(gc);
            if let Some(mut c) = ctx.take()
                && let Some(mut worker) = c.worker.take()
            {
                worker.shutdown_bounded(Duration::from_millis(1500));
            }
        }
    });
}

unsafe extern "C" fn cb_set_status(account: *mut c_void, status: *mut c_void) {
    let _ = catch_unwind(|| {
        if account.is_null() || status.is_null() {
            return;
        }
        let Some(api) = api() else {
            return;
        };
        unsafe {
            let gc = (api.purple_account_get_connection)(account);
            if gc.is_null() {
                return;
            }
            let status_id = from_cstr((api.purple_status_get_id)(status));
            let Some(presence) = map_status_id(&status_id) else {
                // Ignore "offline": libpurple calls cb_close separately when disconnecting.
                return;
            };
            let raw = (api.purple_connection_get_protocol_data)(gc);
            if !raw.is_null() {
                let ctx = &mut *raw.cast::<ConnContext>();
                ctx.manual_presence = presence.to_owned();
                if let Some(worker) = ctx.worker.as_ref() {
                    worker.send(WorkerCmd::SetPresence(presence.to_owned()));
                }
            }
        }
    });
}

unsafe extern "C" fn cb_set_idle(gc: *mut c_void, idletime: c_int) {
    let _ = catch_unwind(|| {
        if gc.is_null() {
            return;
        }
        let Some(api) = api() else {
            return;
        };
        unsafe {
            let raw = (api.purple_connection_get_protocol_data)(gc);
            if raw.is_null() {
                return;
            }
            let ctx = &*raw.cast::<ConnContext>();
            // Never let Pidgin's idle timer clobber manual Do Not Disturb or manual Away.
            if ctx.manual_presence != "online" {
                return;
            }
            let presence = if idletime > 0 { "idle" } else { "online" };
            if let Some(worker) = ctx.worker.as_ref() {
                worker.send(WorkerCmd::SetPresence(presence.to_owned()));
            }
        }
    });
}

unsafe extern "C" fn cb_join_chat(gc: *mut c_void, _components: *mut c_void) {
    let _ = catch_unwind(|| {
        if gc.is_null() {
            return;
        }
        let Some(api) = api() else {
            return;
        };
        unsafe {
            with_worker(api, gc, |w| w.send(WorkerCmd::RejoinChat));
        }
    });
}

unsafe extern "C" fn cb_chat_leave(gc: *mut c_void, id: c_int) {
    let _ = catch_unwind(|| {
        if gc.is_null() {
            return;
        }
        let Some(api) = api() else {
            return;
        };
        unsafe {
            (api.serv_got_chat_left)(gc, id);
        }
    });
}

unsafe extern "C" fn cb_chat_send(
    gc: *mut c_void,
    _id: c_int,
    message: *const c_char,
    _flags: c_int,
) -> c_int {
    catch_unwind(|| {
        if gc.is_null() || message.is_null() {
            return -1;
        }
        let Some(api) = api() else {
            return -1;
        };
        let html = unsafe { from_cstr(message) };
        let markdown = html_to_markdown(&html);
        if markdown.trim().is_empty() {
            return 0;
        }
        let mut sent = false;
        unsafe {
            with_worker(api, gc, |w| {
                w.send(WorkerCmd::SendMessage(markdown));
                sent = true;
            });
        }
        if sent { 0 } else { -1 }
    })
    .unwrap_or(-1)
}

pub(crate) unsafe fn with_worker(api: &Api, gc: *mut c_void, f: impl FnOnce(&WorkerHandle)) {
    let raw = unsafe { (api.purple_connection_get_protocol_data)(gc) };
    if raw.is_null() {
        return;
    }
    let ctx = unsafe { &*raw.cast::<ConnContext>() };
    if let Some(worker) = ctx.worker.as_ref() {
        f(worker);
    }
}

fn map_status_id(status_id: &str) -> Option<&'static str> {
    match status_id {
        "offline" => None,
        "idle" | "away" => Some("idle"),
        "dnd" | "unavailable" => Some("dnd"),
        _ => Some("online"),
    }
}
