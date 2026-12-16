//! GLib main-loop UI event handling, prompt dialogs, and chat roster reconciliation.

use std::{
    ffi::{c_char, c_int, c_void},
    panic::catch_unwind,
    ptr,
    sync::atomic::Ordering,
};

use crate::{
    ConnContext, LOBBY_CHAT_ID,
    format::escape_html,
    protocol::{Member, now_unix_ms},
    purple::{
        Api, PURPLE_CBFLAGS_AWAY, PURPLE_CBFLAGS_NONE, PURPLE_CONNECTED,
        PURPLE_CONNECTION_ERROR_AUTHENTICATION_FAILED, PURPLE_CONNECTION_ERROR_INVALID_SETTINGS,
        PURPLE_CONNECTION_ERROR_NAME_IN_USE, PURPLE_CONNECTION_ERROR_NETWORK_ERROR,
        PURPLE_MESSAGE_DELAYED, PURPLE_MESSAGE_RECV, PURPLE_MESSAGE_SEND, PURPLE_MESSAGE_SYSTEM,
        PurpleRequestInputCb, api, from_cstr, gpointer, time_t_from_secs, to_cstring,
    },
    with_worker,
    worker::{DisconnectKind, UiEvent, WorkerCmd},
};

pub(crate) fn handle_ui_event(gc: *mut c_void, event: UiEvent) {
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
            let base = "Check your email for the Magic Code matching the label above.";
            let secondary = match error {
                Some(err) => format!("{err}\n\n{base}"),
                None => base.to_owned(),
            };
            show_input_prompt(
                api,
                gc,
                &InputPrompt {
                    title: "Lobby Sign In",
                    primary: &format!("Enter Magic Code ({label})"),
                    secondary: &secondary,
                    ok_label: "Verify",
                    ok_cb: magic_code_ok_cb,
                    cancel_cb: magic_code_cancel_cb,
                },
            );
        }
        UiEvent::PromptUsername { is_create, error } => {
            let title = if is_create {
                "Create Lobby"
            } else {
                "Ask to Join Lobby"
            };
            let base = if is_create {
                "You will be the first Member and owner of this Lobby."
            } else {
                "A current Member will need to Vouch for you before you can enter."
            };
            let secondary = match error {
                Some(err) => format!("{err}\n\n{base}"),
                None => base.to_owned(),
            };
            show_input_prompt(
                api,
                gc,
                &InputPrompt {
                    title,
                    primary: "Choose your Lobby username",
                    secondary: &secondary,
                    ok_label: "Continue",
                    ok_cb: username_ok_cb,
                    cancel_cb: username_cancel_cb,
                },
            );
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

struct InputPrompt<'a> {
    title: &'a str,
    primary: &'a str,
    secondary: &'a str,
    ok_label: &'a str,
    ok_cb: PurpleRequestInputCb,
    cancel_cb: PurpleRequestInputCb,
}

fn show_input_prompt(api: &Api, gc: *mut c_void, prompt: &InputPrompt<'_>) {
    let account = unsafe { (api.purple_connection_get_account)(gc) };
    let title_c = to_cstring(prompt.title);
    let primary_c = to_cstring(prompt.primary);
    let secondary_c = to_cstring(prompt.secondary);
    let ok_c = to_cstring(prompt.ok_label);
    unsafe {
        (api.purple_request_input)(
            gc,
            title_c.as_ptr(),
            primary_c.as_ptr(),
            secondary_c.as_ptr(),
            c"".as_ptr(),
            0,
            0,
            ptr::null_mut(),
            ok_c.as_ptr(),
            prompt.ok_cb as *const c_void,
            c"Cancel".as_ptr(),
            prompt.cancel_cb as *const c_void,
            account,
            ptr::null(),
            ptr::null_mut(),
            gc,
        );
    }
}

fn dispatch_prompt_reply(user_data: gpointer, cmd: WorkerCmd) {
    let _ = catch_unwind(|| {
        if user_data.is_null() {
            return;
        }
        let Some(api) = api() else {
            return;
        };
        unsafe {
            with_worker(api, user_data, |w| w.send(cmd));
        }
    });
}

unsafe extern "C" fn magic_code_ok_cb(user_data: gpointer, value: *const c_char) {
    let code = unsafe { from_cstr(value) };
    dispatch_prompt_reply(user_data, WorkerCmd::SubmitMagicCode(Some(code)));
}

unsafe extern "C" fn magic_code_cancel_cb(user_data: gpointer, _value: *const c_char) {
    dispatch_prompt_reply(user_data, WorkerCmd::SubmitMagicCode(None));
}

unsafe extern "C" fn username_ok_cb(user_data: gpointer, value: *const c_char) {
    let name = unsafe { from_cstr(value) };
    dispatch_prompt_reply(user_data, WorkerCmd::SubmitUsername(Some(name)));
}

unsafe extern "C" fn username_cancel_cb(user_data: gpointer, _value: *const c_char) {
    dispatch_prompt_reply(user_data, WorkerCmd::SubmitUsername(None));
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
