mod common;

use common::scripted::{click, dump, in_lobby};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, KeyDownEvent, Keystroke, PlatformInput, TestAppContext};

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

#[gpui_kit::test]
fn held_step_shortcuts_repeat(cx: &mut TestAppContext) {
    let w = in_lobby(cx, &[]);
    down(cx, &w.o, "ctrl-=", false);
    down(cx, &w.o, "ctrl-=", true);
    assert_eq!(dump(cx, &w.o)["settings"]["ui_scale"], 120);
}

#[gpui_kit::test]
fn keys_refuse_quietly_and_edge_keys_work_in_settings(cx: &mut TestAppContext) {
    let w = in_lobby(cx, &[]);
    cx.update_window(w.o.window, |_, window, cx| window.press("ctrl-5", cx))
        .unwrap();
    assert_eq!(dump(cx, &w.o)["issues"].as_array().unwrap().len(), 0);
    click(cx, &w.o, "settings-toggle");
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
