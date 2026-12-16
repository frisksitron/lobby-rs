//! Standalone Pidgin 2.14 (`libpurple 2`) protocol plugin for Lobby Protocol v1.
//!
//! Built strictly against `spec/generated/openapi.json` and `spec/PROTOCOL.md` with zero
//! workspace dependencies. Connects to any compliant Lobby v1 server over REST + SSE.

pub mod format;
pub mod protocol;
pub mod purple;
pub mod tokens;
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
    time::Duration,
};

use crate::{
    format::{escape_html, html_to_markdown},
    protocol::{Member, now_unix_ms},
    purple::{
        Api, OPT_PROTO_CHAT_TOPIC, OPT_PROTO_NO_PASSWORD, OPT_PROTO_UNIQUE_CHATNAME,
        PURPLE_CBFLAGS_AWAY, PURPLE_CBFLAGS_NONE, PURPLE_CONNECTED, PURPLE_CONNECTING,
        PURPLE_CONNECTION_ERROR_AUTHENTICATION_FAILED, PURPLE_CONNECTION_ERROR_INVALID_SETTINGS,
        PURPLE_CONNECTION_ERROR_NAME_IN_USE, PURPLE_CONNECTION_ERROR_NETWORK_ERROR,
        PURPLE_MAJOR_VERSION, PURPLE_MESSAGE_DELAYED, PURPLE_MESSAGE_RECV, PURPLE_MESSAGE_SEND,
        PURPLE_MESSAGE_SYSTEM, PURPLE_MINOR_VERSION, PURPLE_PLUGIN_MAGIC, PURPLE_PLUGIN_PROTOCOL,
        PURPLE_STATUS_AVAILABLE, PURPLE_STATUS_AWAY, PURPLE_STATUS_OFFLINE,
        PURPLE_STATUS_UNAVAILABLE, ProtoChatEntry, PurpleBuddyIconSpec, PurplePlugin,
        PurplePluginInfo, PurplePluginProtocolInfo, PurpleRequestInputCb, api,
        cancel_all_idle_sources, cancel_idle_sources_for, from_cstr, gboolean, gpointer,
        run_on_main_thread, time_t_from_secs, to_cstring,
    },
    tokens::TokenStore,
    worker::{AccountConfig, DisconnectKind, UiEvent, WorkerCmd, WorkerHandle},
};

const LOBBY_CHAT_ID: c_int = 1;
const SERVER_URL_OPT: &std::ffi::CStr = c"server_url";

struct ConnContext {
    alive: Arc<AtomicBool>,
    worker: Option<WorkerHandle>,
    lobby_name: String,
    me_id: String,
    me_username: String,
    manual_presence: String,
    members_by_id: HashMap<String, Member>,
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
    1
}

unsafe extern "C" fn cb_plugin_unload(_plugin: *mut PurplePlugin) -> gboolean {
    let _ = catch_unwind(|| {
        cancel_all_idle_sources();
    });
    1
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
            let online = (api.purple_status_type_new_full)(
                PURPLE_STATUS_AVAILABLE,
                c"online".as_ptr(),
                c"Online".as_ptr(),
                1,
                1,
                0,
            );
            list = (api.g_list_append)(list, online);

            let idle = (api.purple_status_type_new_full)(
                PURPLE_STATUS_AWAY,
                c"idle".as_ptr(),
                c"Away".as_ptr(),
                1,
                1,
                0,
            );
            list = (api.g_list_append)(list, idle);

            let dnd = (api.purple_status_type_new_full)(
                PURPLE_STATUS_UNAVAILABLE,
                c"dnd".as_ptr(),
                c"Do Not Disturb".as_ptr(),
                1,
                1,
                0,
            );
            list = (api.g_list_append)(list, dnd);

            let offline = (api.purple_status_type_new_full)(
                PURPLE_STATUS_OFFLINE,
                c"offline".as_ptr(),
                c"Offline".as_ptr(),
                1,
                1,
                0,
            );
            (api.g_list_append)(list, offline)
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

unsafe extern "C" fn magic_code_ok_cb(user_data: gpointer, value: *const c_char) {
    let _ = catch_unwind(|| {
        if user_data.is_null() {
            return;
        }
        let Some(api) = api() else {
            return;
        };
        let code = unsafe { from_cstr(value) };
        unsafe {
            with_worker(api, user_data, |w| {
                w.send(WorkerCmd::SubmitMagicCode(Some(code)));
            });
        }
    });
}

unsafe extern "C" fn magic_code_cancel_cb(user_data: gpointer, _value: *const c_char) {
    let _ = catch_unwind(|| {
        if user_data.is_null() {
            return;
        }
        let Some(api) = api() else {
            return;
        };
        unsafe {
            with_worker(api, user_data, |w| {
                w.send(WorkerCmd::SubmitMagicCode(None));
            });
        }
    });
}

unsafe extern "C" fn username_ok_cb(user_data: gpointer, value: *const c_char) {
    let _ = catch_unwind(|| {
        if user_data.is_null() {
            return;
        }
        let Some(api) = api() else {
            return;
        };
        let name = unsafe { from_cstr(value) };
        unsafe {
            with_worker(api, user_data, |w| {
                w.send(WorkerCmd::SubmitUsername(Some(name)));
            });
        }
    });
}

unsafe extern "C" fn username_cancel_cb(user_data: gpointer, _value: *const c_char) {
    let _ = catch_unwind(|| {
        if user_data.is_null() {
            return;
        }
        let Some(api) = api() else {
            return;
        };
        unsafe {
            with_worker(api, user_data, |w| {
                w.send(WorkerCmd::SubmitUsername(None));
            });
        }
    });
}

unsafe fn with_worker(api: &Api, gc: *mut c_void, f: impl FnOnce(&WorkerHandle)) {
    let raw = unsafe { (api.purple_connection_get_protocol_data)(gc) };
    if raw.is_null() {
        return;
    }
    let ctx = unsafe { &*raw.cast::<ConnContext>() };
    if let Some(worker) = ctx.worker.as_ref() {
        f(worker);
    }
}

fn handle_ui_event(gc: *mut c_void, event: UiEvent) {
    let Some(api) = api() else {
        return;
    };
    // Never hold `&mut ConnContext` across libpurple FFI calls, which can synchronously re-enter
    // plugin callbacks (`cb_close`, `cb_set_status`, `cb_chat_leave`, etc.).
    let is_alive = unsafe {
        let raw = (api.purple_connection_get_protocol_data)(gc);
        !raw.is_null() && (*raw.cast::<ConnContext>()).alive.load(Ordering::SeqCst)
    };
    if !is_alive {
        return;
    }

    match event {
        UiEvent::StatusText(text) => {
            let msg = to_cstring(&text);
            unsafe {
                (api.purple_connection_update_progress)(gc, msg.as_ptr(), 1, 2);
            }
        }
        UiEvent::PromptMagicCode { label, error } => {
            let account = unsafe { (api.purple_connection_get_account)(gc) };
            let title = to_cstring("Lobby Sign In");
            let primary = to_cstring(&format!("Enter Magic Code ({label})"));
            let secondary_text = match error {
                Some(err) => format!(
                    "{err}\n\nCheck your email for the Magic Code matching the label above."
                ),
                None => "Check your email for the Magic Code matching the label above.".to_owned(),
            };
            let secondary = to_cstring(&secondary_text);
            let ok_cb: PurpleRequestInputCb = magic_code_ok_cb;
            let cancel_cb: PurpleRequestInputCb = magic_code_cancel_cb;
            unsafe {
                (api.purple_request_input)(
                    gc,
                    title.as_ptr(),
                    primary.as_ptr(),
                    secondary.as_ptr(),
                    c"".as_ptr(),
                    0,
                    0,
                    ptr::null_mut(),
                    c"Verify".as_ptr(),
                    ok_cb as *const c_void,
                    c"Cancel".as_ptr(),
                    cancel_cb as *const c_void,
                    account,
                    ptr::null(),
                    ptr::null_mut(),
                    gc,
                );
            }
        }
        UiEvent::PromptUsername { is_create, error } => {
            let account = unsafe { (api.purple_connection_get_account)(gc) };
            let title = to_cstring(if is_create {
                "Create Lobby"
            } else {
                "Ask to Join Lobby"
            });
            let primary = to_cstring("Choose your Lobby username");
            let base = if is_create {
                "You will be the first Member and owner of this Lobby."
            } else {
                "A current Member will need to Vouch for you before you can enter."
            };
            let secondary_text = match error {
                Some(err) => format!("{err}\n\n{base}"),
                None => base.to_owned(),
            };
            let secondary = to_cstring(&secondary_text);
            let ok_cb: PurpleRequestInputCb = username_ok_cb;
            let cancel_cb: PurpleRequestInputCb = username_cancel_cb;
            unsafe {
                (api.purple_request_input)(
                    gc,
                    title.as_ptr(),
                    primary.as_ptr(),
                    secondary.as_ptr(),
                    c"".as_ptr(),
                    0,
                    0,
                    ptr::null_mut(),
                    c"Continue".as_ptr(),
                    ok_cb as *const c_void,
                    c"Cancel".as_ptr(),
                    cancel_cb as *const c_void,
                    account,
                    ptr::null(),
                    ptr::null_mut(),
                    gc,
                );
            }
        }
        UiEvent::Connected {
            lobby_name,
            me_id,
            me_username,
            members,
        } => unsafe {
            let raw = (api.purple_connection_get_protocol_data)(gc);
            if raw.is_null() {
                return;
            }
            {
                let ctx = &mut *raw.cast::<ConnContext>();
                ctx.lobby_name = lobby_name.clone();
                ctx.me_id = me_id;
                ctx.me_username = me_username.clone();
                ctx.members_by_id.clear();
                for m in &members {
                    ctx.members_by_id.insert(m.id.clone(), m.clone());
                }
            }
            (api.purple_connection_set_state)(gc, PURPLE_CONNECTED);
            let conv = ensure_chat(api, gc, &lobby_name, &me_username, &members);
            if !conv.is_null() {
                let chat = (api.purple_conversation_get_chat_data)(conv);
                if !chat.is_null() {
                    populate_chat_users(api, chat, &members);
                }
            }
        },
        UiEvent::ChatMessage {
            who,
            html,
            timestamp_secs,
            is_self,
            delayed,
        } => unsafe {
            let (lobby_name, me_username, members) = {
                let raw = (api.purple_connection_get_protocol_data)(gc);
                if raw.is_null() {
                    return;
                }
                let ctx = &*raw.cast::<ConnContext>();
                (
                    ctx.lobby_name.clone(),
                    ctx.me_username.clone(),
                    ctx.members_by_id.values().cloned().collect::<Vec<_>>(),
                )
            };
            let _ = ensure_chat(api, gc, &lobby_name, &me_username, &members);
            let who_c = to_cstring(&who);
            let html_c = to_cstring(&html);
            let mut flags = if is_self {
                PURPLE_MESSAGE_SEND
            } else {
                PURPLE_MESSAGE_RECV
            };
            if delayed {
                flags |= PURPLE_MESSAGE_DELAYED;
            }
            (api.serv_got_chat_in)(
                gc,
                LOBBY_CHAT_ID,
                who_c.as_ptr(),
                flags,
                html_c.as_ptr(),
                time_t_from_secs(timestamp_secs),
            );
        },
        UiEvent::SystemNotice { html } => unsafe {
            // Only write system notices into an already-open chat tab so edits/reactions do not
            // force-reopen a window the user closed.
            let conv = (api.purple_find_chat)(gc, LOBBY_CHAT_ID);
            if !conv.is_null() {
                let html_c = to_cstring(&html);
                (api.purple_conversation_write)(
                    conv,
                    c"".as_ptr(),
                    html_c.as_ptr(),
                    PURPLE_MESSAGE_SYSTEM,
                    time_t_from_secs(now_unix_ms() / 1000),
                );
            }
        },
        UiEvent::MemberUpsert(member) => {
            upsert_member_in_chat(api, gc, member);
        }
        UiEvent::MemberRemoved { user_id } => {
            let old_name = unsafe {
                let raw = (api.purple_connection_get_protocol_data)(gc);
                if raw.is_null() {
                    None
                } else {
                    (*raw.cast::<ConnContext>())
                        .members_by_id
                        .remove(&user_id)
                        .map(|m| m.username)
                }
            };
            if let Some(old_name) = old_name {
                unsafe {
                    let conv = (api.purple_find_chat)(gc, LOBBY_CHAT_ID);
                    if !conv.is_null() {
                        let chat = (api.purple_conversation_get_chat_data)(conv);
                        if !chat.is_null() {
                            let name_c = to_cstring(&old_name);
                            if (api.purple_conv_chat_find_user)(chat, name_c.as_ptr()) != 0 {
                                (api.purple_conv_chat_remove_user)(
                                    chat,
                                    name_c.as_ptr(),
                                    ptr::null(),
                                );
                            }
                        }
                    }
                }
            }
        }
        UiEvent::LobbyRenamed(name) => unsafe {
            let raw = (api.purple_connection_get_protocol_data)(gc);
            if !raw.is_null() {
                (*raw.cast::<ConnContext>()).lobby_name = name.clone();
            }
            let conv = (api.purple_find_chat)(gc, LOBBY_CHAT_ID);
            if !conv.is_null() {
                let chat = (api.purple_conversation_get_chat_data)(conv);
                if !chat.is_null() {
                    let topic_c = to_cstring(&name);
                    (api.purple_conv_chat_set_topic)(chat, ptr::null(), topic_c.as_ptr());
                }
                let notice =
                    to_cstring(&format!("Lobby renamed to <b>{}</b>.", escape_html(&name)));
                (api.purple_conversation_write)(
                    conv,
                    c"".as_ptr(),
                    notice.as_ptr(),
                    PURPLE_MESSAGE_SYSTEM,
                    time_t_from_secs(now_unix_ms() / 1000),
                );
            }
        },
        UiEvent::Disconnect { kind, message } => {
            let reason = match kind {
                DisconnectKind::AuthFailed => PURPLE_CONNECTION_ERROR_AUTHENTICATION_FAILED,
                DisconnectKind::NameInUse => PURPLE_CONNECTION_ERROR_NAME_IN_USE,
                DisconnectKind::NetworkError => PURPLE_CONNECTION_ERROR_NETWORK_ERROR,
                DisconnectKind::InvalidSettings => PURPLE_CONNECTION_ERROR_INVALID_SETTINGS,
            };
            let msg = to_cstring(&message);
            unsafe {
                (api.purple_connection_error_reason)(gc, reason, msg.as_ptr());
            }
        }
    }
}

unsafe fn populate_chat_users(api: &Api, chat: *mut c_void, members: &[Member]) {
    unsafe {
        (api.purple_conv_chat_clear_users)(chat);
        for m in members {
            if m.presence == "offline" {
                continue;
            }
            let nick = to_cstring(&m.username);
            let flags = member_flags(&m.presence);
            (api.purple_conv_chat_add_user)(chat, nick.as_ptr(), ptr::null(), flags, 0);
        }
    }
}

unsafe fn ensure_chat(
    api: &Api,
    gc: *mut c_void,
    lobby_name: &str,
    me_username: &str,
    members: &[Member],
) -> *mut c_void {
    unsafe {
        let existing = (api.purple_find_chat)(gc, LOBBY_CHAT_ID);
        if !existing.is_null() {
            return existing;
        }
        let room = to_cstring(lobby_name);
        let conv = (api.serv_got_joined_chat)(gc, LOBBY_CHAT_ID, room.as_ptr());
        if !conv.is_null() {
            let chat = (api.purple_conversation_get_chat_data)(conv);
            if !chat.is_null() {
                if !me_username.is_empty() {
                    let nick = to_cstring(me_username);
                    (api.purple_conv_chat_set_nick)(chat, nick.as_ptr());
                }
                (api.purple_conv_chat_set_topic)(chat, ptr::null(), room.as_ptr());
                populate_chat_users(api, chat, members);
            }
        }
        conv
    }
}

fn upsert_member_in_chat(api: &Api, gc: *mut c_void, member: Member) {
    let (old_name, is_me) = unsafe {
        let raw = (api.purple_connection_get_protocol_data)(gc);
        if raw.is_null() {
            return;
        }
        let ctx = &mut *raw.cast::<ConnContext>();
        let is_me = ctx.me_id == member.id;
        if is_me {
            ctx.me_username = member.username.clone();
        }
        let old = ctx
            .members_by_id
            .insert(member.id.clone(), member.clone())
            .map(|m| m.username);
        (old, is_me)
    };
    unsafe {
        let conv = (api.purple_find_chat)(gc, LOBBY_CHAT_ID);
        if conv.is_null() {
            return;
        }
        let chat = (api.purple_conversation_get_chat_data)(conv);
        if chat.is_null() {
            return;
        }
        let new_c = to_cstring(&member.username);
        if is_me {
            (api.purple_conv_chat_set_nick)(chat, new_c.as_ptr());
        }
        if member.presence == "offline" {
            let target = old_name.as_deref().unwrap_or(&member.username);
            let target_c = to_cstring(target);
            if (api.purple_conv_chat_find_user)(chat, target_c.as_ptr()) != 0 {
                (api.purple_conv_chat_remove_user)(chat, target_c.as_ptr(), ptr::null());
            }
            if target != member.username
                && (api.purple_conv_chat_find_user)(chat, new_c.as_ptr()) != 0
            {
                (api.purple_conv_chat_remove_user)(chat, new_c.as_ptr(), ptr::null());
            }
            return;
        }
        let flags = member_flags(&member.presence);
        if let Some(prev) = old_name
            && prev != member.username
        {
            let prev_c = to_cstring(&prev);
            if (api.purple_conv_chat_find_user)(chat, prev_c.as_ptr()) != 0 {
                (api.purple_conv_chat_rename_user)(chat, prev_c.as_ptr(), new_c.as_ptr());
            } else if (api.purple_conv_chat_find_user)(chat, new_c.as_ptr()) == 0 {
                (api.purple_conv_chat_add_user)(chat, new_c.as_ptr(), ptr::null(), flags, 1);
            }
        } else if (api.purple_conv_chat_find_user)(chat, new_c.as_ptr()) == 0 {
            (api.purple_conv_chat_add_user)(chat, new_c.as_ptr(), ptr::null(), flags, 1);
        }
        (api.purple_conv_chat_user_set_flags)(chat, new_c.as_ptr(), flags);
    }
}

fn member_flags(presence: &str) -> c_int {
    match presence {
        "online" => PURPLE_CBFLAGS_NONE,
        _ => PURPLE_CBFLAGS_AWAY,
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
