mod common;

use common::scripted::{click, dump, in_lobby, join_voice, sent_through, settle, wait_for};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, KeyDownEvent, KeyUpEvent, Keystroke, PlatformInput, TestAppContext,
};
use lobby_protocol::Presence;

fn keys(cx: &mut TestAppContext, o: &common::Opened, text: &str) {
    std::fs::write(o.custom_dir().join("keys.json"), text).unwrap();
    cx.update_window(o.window, |_, window, cx| {
        o.shell.update(cx, |s, cx| s.sync_custom(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
}

fn down(cx: &mut TestAppContext, o: &common::Opened, key: &str, held: bool) {
    cx.update_window(o.window, |_, window, cx| {
        let keystroke = Keystroke::parse_with_os(key, cx.platform_info().os).unwrap();
        window.dispatch_event(
            PlatformInput::KeyDown(KeyDownEvent {
                keystroke,
                is_held: held,
                prefer_character_input: false,
            }),
            cx,
        );
    })
    .unwrap();
    cx.run_until_parked();
}

fn up(cx: &mut TestAppContext, o: &common::Opened, key: &str) {
    cx.update_window(o.window, |_, window, cx| {
        let keystroke = Keystroke::parse_with_os(key, cx.platform_info().os).unwrap();
        window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_key_asks_before_changing_lobby_in_voice(cx: &mut TestAppContext) {
    let mut w = in_lobby(cx, &[]);
    keys(cx, &w.o, r#"{"ctrl-alt-l":"lobby.change"}"#);
    join_voice(cx, &mut w);
    down(cx, &w.o, "ctrl-alt-l", false);
    let model = dump(cx, &w.o);
    assert_eq!(model["route"], "Lobby");
    assert!(
        model["elements"].get("dialog").is_some(),
        "asks before leaving Voice"
    );
}

#[gpui_kit::test]
fn held_toggles_run_once_but_steps_repeat(cx: &mut TestAppContext) {
    let mut w = in_lobby(cx, &[("bob", Presence::Online)]);
    keys(
        cx,
        &w.o,
        r#"{"ctrl-shift-m":"voice.mute","ctrl-alt-d":"presence.dnd"}"#,
    );
    join_voice(cx, &mut w);
    down(cx, &w.o, "ctrl-shift-m", false);
    down(cx, &w.o, "ctrl-shift-m", true);
    settle(cx, &w.o);
    assert_eq!(dump(cx, &w.o)["lobby"]["voice"]["muted"], true);
    down(cx, &w.o, "ctrl-alt-d", false);
    let sent = sent_through(cx, &mut w.lobby, "PRESENCE_SET", |frame| {
        matches!(frame.msg, lobby_protocol::ClientMsg::PresenceSet(_))
    });
    assert_eq!(
        sent.iter()
            .filter(|frame| { matches!(frame.msg, lobby_protocol::ClientMsg::VoiceStateSet(_)) })
            .count(),
        1,
        "one mute reaches the Lobby"
    );
    up(cx, &w.o, "ctrl-shift-m");
    down(cx, &w.o, "ctrl-shift-m", false);
    settle(cx, &w.o);
    assert_eq!(dump(cx, &w.o)["lobby"]["voice"]["muted"], false);
    down(cx, &w.o, "ctrl-=", false);
    down(cx, &w.o, "ctrl-=", true);
    assert_eq!(dump(cx, &w.o)["settings"]["ui_scale"], 120);
}

#[gpui_kit::test]
fn keys_refuse_quietly_and_voice_keys_work_in_settings(cx: &mut TestAppContext) {
    let mut w = in_lobby(cx, &[]);
    keys(cx, &w.o, r#"{"ctrl-shift-m":"voice.mute"}"#);
    cx.update_window(w.o.window, |_, window, cx| window.press("ctrl-5", cx))
        .unwrap();
    assert_eq!(dump(cx, &w.o)["issues"].as_array().unwrap().len(), 0);
    join_voice(cx, &mut w);
    click(cx, &w.o, "settings-toggle");
    down(cx, &w.o, "ctrl-shift-m", false);
    wait_for(cx, "mute in Settings", |cx| {
        dump(cx, &w.o)["lobby"]["voice"]["muted"] == true
    });
    let before = cx.read(|cx| w.o.shell.read(cx).lobbies.read(cx).nodes_away().clone());
    down(cx, &w.o, "ctrl-alt-right", false);
    let after = cx.read(|cx| w.o.shell.read(cx).lobbies.read(cx).nodes_away().clone());
    let width = cx.read(|cx| w.o.shell.read(cx).lobbies.read(cx).node_sizes().clone());
    assert!(
        before != after || !width.is_empty(),
        "edge command works in Settings"
    );
}

#[gpui_kit::test]
fn controls_reach_the_shell_without_field_focus(cx: &mut TestAppContext) {
    let w = in_lobby(cx, &[]);
    click(cx, &w.o, "settings-toggle");
    cx.update_window(w.o.window, |_, window, cx| {
        lobby_desktop::automation::perform(
            &w.o.shell,
            &lobby_desktop::automation::WindowStep::Scroll {
                list: "settings-body".into(),
                to: "size-larger".into(),
            },
            window,
            cx,
        )
        .unwrap();
    })
    .unwrap();
    cx.update_window(w.o.window, |_, window, cx| window.blur(cx))
        .unwrap();
    click(cx, &w.o, "size-larger");
    assert_eq!(dump(cx, &w.o)["settings"]["ui_scale"], 110);
    cx.update_window(w.o.window, |_, window, cx| window.blur(cx))
        .unwrap();
    down(cx, &w.o, "ctrl-=", false);
    assert_eq!(dump(cx, &w.o)["settings"]["ui_scale"], 120);
}

#[gpui_kit::test]
fn member_commands_match_names_and_refuse_owner_actions_before_opening_a_card(
    cx: &mut TestAppContext,
) {
    let w = in_lobby(cx, &[("bob", Presence::Online)]);
    keys(
        cx,
        &w.o,
        r#"{
        "ctrl-alt-v":{"command":"member.volume","args":{"member":"BOB","percent":35}},
        "ctrl-alt-r":{"command":"member.remove","args":{"member":"alice"}},
        "ctrl-alt-t":{"command":"member.transfer","args":{"member":"alice"}},
        "ctrl-alt-b":{"command":"member.remove","args":{"member":"bob"}}
    }"#,
    );
    down(cx, &w.o, "ctrl-alt-r", false);
    down(cx, &w.o, "ctrl-alt-t", false);
    assert!(dump(cx, &w.o)["lobby"]["member_panel"].is_null());
    let mut info = lobby_client::testing::FakeLobby::lobby_info(lobby_protocol::PROTOCOL_VERSION);
    info.owner = Some(lobby_client::testing::frames::member("bob", Presence::Online).id);
    w.lobby
        .emit(lobby_protocol::ServerMsg::LobbyUpdate { lobby: info });
    wait_for(cx, "bob owns the Lobby", |cx| {
        dump(cx, &w.o)["lobby"]["members"]["bob"]["owner"] == true
    });
    down(cx, &w.o, "ctrl-alt-b", false);
    assert!(dump(cx, &w.o)["lobby"]["member_panel"].is_null());
    down(cx, &w.o, "ctrl-alt-v", false);
    cx.update_window(w.o.window, |_, window, cx| {
        lobby_desktop::automation::perform(
            &w.o.shell,
            &lobby_desktop::automation::WindowStep::RightClick("member-bob".into()),
            window,
            cx,
        )
        .unwrap();
    })
    .unwrap();
    assert_eq!(dump(cx, &w.o)["lobby"]["member_panel"]["volume"], 35);
}

#[cfg(windows)]
#[gpui_kit::test]
fn own_preview_unwatches_even_without_an_own_feed(cx: &mut TestAppContext) {
    use common::scripted::sent_until;
    use lobby_client::testing::frames;
    use lobby_protocol::ClientMsg;

    let mut w = in_lobby(cx, &[("bob", Presence::Online)]);
    keys(
        cx,
        &w.o,
        r#"{
        "ctrl-alt-p":"share.preview",
        "ctrl-alt-w":{"command":"watch.start","args":{"member":"bob"}},
        "ctrl-alt-s":"share.start"
    }"#,
    );
    down(cx, &w.o, "ctrl-alt-s", false);
    assert_eq!(dump(cx, &w.o)["window"]["dialog"], false);
    assert_eq!(dump(cx, &w.o)["issues"], serde_json::json!([]));
    join_voice(cx, &mut w);
    w.lobby.emit(frames::sharing("bob"));
    wait_for(cx, "bob sharing", |cx| {
        dump(cx, &w.o)["lobby"]["members"]["bob"]["sharing"] == true
    });
    down(cx, &w.o, "ctrl-alt-w", false);
    sent_until(cx, &mut w.lobby, "Watch", |f| {
        matches!(f.msg, ClientMsg::ScreenShareWatch(_))
    });
    down(cx, &w.o, "ctrl-alt-p", false);
    sent_until(cx, &mut w.lobby, "Unwatch", |f| {
        matches!(f.msg, ClientMsg::ScreenShareUnwatch)
    });
    assert_eq!(dump(cx, &w.o)["issues"], serde_json::json!([]));
}
