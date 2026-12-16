mod common;

use common::{
    Opened,
    scripted::{
        Scripted, admit, click, dump, in_lobby, input, leave_voice as leave, sent_until,
        settle_until, wait_for,
    },
    tokio_rt,
};
use gpui::{
    AppContext as _, Bounds, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, PlatformInput,
    TestAppContext, VisualTestContext, px, size,
};
use lobby_client::{
    ConnCommand, LiveEvent,
    testing::{FakeBehavior, FakeLobby, frames},
};
use lobby_desktop::{
    automation::{self, WindowStep},
    components::{BAR_CONTROL_H, ISLAND_GAP, TITLE_BAR_HEIGHT},
    lobby_view::{self, NARROW_BELOW, SIDE_ID},
    ui::{Root, Theme, test_probe::TestWindowExt as _},
};
use lobby_protocol::{PROTOCOL_VERSION, Presence};

/// Alice, with bob and dave online and Carol offline.
fn in_layout_lobby(cx: &mut TestAppContext) -> Scripted {
    in_lobby(
        cx,
        &[
            ("bob", Presence::Online),
            ("Carol", Presence::Offline),
            ("dave", Presence::Online),
        ],
    )
}

fn bounds(cx: &mut TestAppContext, o: &Opened, names: &[&'static str]) -> Vec<Bounds<Pixels>> {
    cx.update_window(o.window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    let mut vcx = VisualTestContext::from_window(o.window, cx);
    names
        .iter()
        .map(|n| {
            vcx.debug_bounds(n)
                .unwrap_or_else(|| panic!("{n} is not drawn"))
        })
        .collect()
}

fn one(cx: &mut TestAppContext, o: &Opened, name: &'static str) -> Bounds<Pixels> {
    bounds(cx, o, &[name])[0]
}

/// A source's picture box is reserved from the first frame: the thumbnail that arrives later fills
/// it, and no tile, row or the list around them moves or changes size.
#[gpui::test]
fn picker_boxes_are_reserved_so_thumbnails_move_nothing(cx: &mut TestAppContext) {
    use lobby_client::{ScreenSource, SourceId, synthetic_thumbnail};
    use lobby_desktop::components::{PickerModel, PickerView};

    cx.update(lobby_desktop::ui::init);
    let source = |id, name: &str| ScreenSource {
        id,
        name: name.to_owned(),
        detail: String::new(),
        blocked: false,
    };
    let sources = vec![
        source(SourceId::Monitor { hmonitor: 1 }, "Display 1"),
        source(SourceId::Monitor { hmonitor: 2 }, "Display 2"),
        source(SourceId::Window { hwnd: 1 }, "Editor"),
        source(SourceId::Window { hwnd: 2 }, "Terminal"),
    ];
    let window = cx.add_window(|window, cx| {
        PickerView::new(
            std::rc::Rc::new(|_, _, _, _, _| {}),
            lobby_protocol::Quality::UpTo2160,
            true,
            window,
            cx,
        )
    });
    let view = window.root(cx).unwrap();
    view.update(cx, |v, cx| {
        v.set_model(PickerModel::Sources(sources.clone()), cx)
    });
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let layout = [
        "picker-screen-0",
        "picker-screen-1",
        "picker-window-0",
        "picker-window-1",
    ];
    let find = |cx: &mut VisualTestContext, id: &str| {
        cx.update(|window, _| automation::element_bounds(window, id))
    };
    let measure = |cx: &mut VisualTestContext| -> Vec<Bounds<Pixels>> {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        layout
            .iter()
            .map(|n| find(cx, n).unwrap_or_else(|| panic!("{n} is not drawn")))
            .collect()
    };
    let before = measure(cx);
    assert!(find(cx, "picker-screen-thumbnail-0").is_none());
    for id in [&sources[0].id, &sources[2].id] {
        let thumbnail = synthetic_thumbnail(id);
        view.update(cx, |v, cx| v.set_thumbnail(id, thumbnail, cx));
    }
    let after = measure(cx);
    assert_eq!(before, after, "no tile or row moved");
    for (thumb, host) in [
        ("picker-screen-thumbnail-0", "picker-screen-0"),
        ("picker-window-thumbnail-0", "picker-window-0"),
    ] {
        let thumb = find(cx, thumb).unwrap();
        let host = find(cx, host).unwrap();
        assert!(
            host.contains(&thumb.origin),
            "the picture sits inside its source"
        );
    }
    let thumb = find(cx, "picker-screen-thumbnail-0").unwrap();
    cx.update(|window, _| {
        let scale = window.scale_factor();
        let expected_radii = gpui::Corners::all(px(4.).scale(scale));
        let quads = window.painted_quads();
        // GPUI splits a rounded quad with a background into a square interior fill and rounded
        // corner strips, all sharing the element's bounds.
        assert!(
            quads.iter().any(
                |quad| quad.bounds == thumb.scale(scale) && quad.corner_radii == expected_radii
            ),
            "the visible thumbnail's rounded backplate is painted"
        );
    });
    assert!(
        find(cx, "picker-screen-thumbnail-1").is_none(),
        "a source with no thumbnail keeps its icon"
    );
    let stale = SourceId::Window { hwnd: 99 };
    view.update(cx, |v, cx| {
        v.set_thumbnail(&stale, synthetic_thumbnail(&stale), cx)
    });
    assert!(!view.read_with(cx, |v, _| v.has_thumbnail(&stale)));
}

fn drawn(cx: &mut TestAppContext, o: &Opened, name: &'static str) -> bool {
    cx.update_window(o.window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    VisualTestContext::from_window(o.window, cx)
        .debug_bounds(name)
        .is_some()
}

fn controls(cx: &mut TestAppContext, o: &Opened) -> String {
    dump(cx, o)["lobby"]["voice"]["controls"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn resize(cx: &mut TestAppContext, o: &Opened, w: f32, h: f32) {
    cx.simulate_window_resize(o.window, size(px(w), px(h)));
    cx.run_until_parked();
}

fn inside(inner: Bounds<Pixels>, outer: Bounds<Pixels>) -> bool {
    inner.origin.x >= outer.origin.x
        && inner.origin.y >= outer.origin.y
        && inner.origin.x + inner.size.width <= outer.origin.x + outer.size.width
        && inner.origin.y + inner.size.height <= outer.origin.y + outer.size.height
}

fn bob_is_in_voice(cx: &mut TestAppContext, w: &Scripted) {
    w.lobby.emit(frames::in_voice("bob", false, false, false));
    settle_until(cx, &w.o, "bob In Voice", |m| {
        m["lobby"]["members"]["bob"]["in_voice"] == true
    });
}

#[gpui::test]
fn joining_voice_keeps_controls_in_the_box_and_shifts_nothing_below(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    for (width, height, key) in [(680., 480., "enter"), (480., 400., "space")] {
        let mut w = in_layout_lobby(cx);
        resize(cx, &w.o, width, height);
        bob_is_in_voice(cx, &w);
        let small = width < NARROW_BELOW;
        if small {
            sidebar_step(cx, &w.o, WindowStep::Click("members-toggle".into()));
            assert!(drawn(cx, &w.o, "member-list"), "opened Members at {width}");
        }
        let areas = ["member-list", "feed", "composer"];
        let body = bounds(cx, &w.o, &areas);
        let box_before = one(cx, &w.o, "voice-section");
        let before = bounds(cx, &w.o, &ROWS);
        let join_key = one(cx, &w.o, "voice-join");
        let row_stride = before[2].top() - before[0].top();
        let mut box_joined = box_before;
        box_joined.size.height += row_stride;
        let joined = vec![before[1], before[0], before[2], before[3]];
        let assert_joined = |cx: &mut TestAppContext, o: &Opened, phase: &str| {
            assert_eq!(bounds(cx, o, &areas), body, "{phase} at {width}");
            assert_eq!(
                one(cx, o, "voice-section"),
                box_joined,
                "{phase} at {width}"
            );
            assert_eq!(one(cx, o, "voice-controls"), join_key, "{phase} at {width}");
            assert_eq!(bounds(cx, o, &ROWS), joined, "{phase} at {width}");
            assert!(!drawn(cx, o, "voice-join"), "{phase} at {width}");
            assert_eq!(dump(cx, o)["lobby"]["members"]["alice"]["section"], "voice");
        };
        assert!(inside(join_key, box_before));
        assert!(!inside(before[0], box_before));
        assert_eq!(
            dump(cx, &w.o)["lobby"]["members"]["alice"]["section"],
            "online"
        );
        let join_focused = |cx: &mut TestAppContext| {
            cx.update_window(w.o.window, |_, window, cx| {
                window.render_frame(cx);
                window.find("voice-join").focused() == Some(true)
            })
            .unwrap()
        };
        for _ in 0..16 {
            if join_focused(cx) {
                break;
            }
            press(cx, &w.o, "tab");
        }
        assert!(join_focused(cx), "Join Voice is a tab stop at {width}");
        press(cx, &w.o, key);
        sent_until(cx, &mut w.lobby, "POST /voice", |c| {
            matches!(c, ConnCommand::VoiceJoin(_))
        });
        assert_eq!(controls(cx, &w.o), "connecting");
        assert_joined(cx, &w.o, "connecting");
        let strip = one(cx, &w.o, "voice-controls");
        let model = dump(cx, &w.o);
        for key in ["voice-mute", "voice-deafen", "share-screen"] {
            assert_eq!(model["elements"][key]["disabled"], true);
            assert!(inside(one(cx, &w.o, key), strip));
        }
        assert!(inside(one(cx, &w.o, "voice-leave"), strip));
        admit(cx, &w);
        assert_eq!(one(cx, &w.o, "voice-controls"), strip);
        assert_joined(cx, &w.o, "joined");
        click(cx, &w.o, "voice-mute");
        settle_until(cx, &w.o, "muted", |m| m["lobby"]["voice"]["muted"] == true);
        assert_joined(cx, &w.o, "muted");
        click(cx, &w.o, "voice-deafen");
        settle_until(cx, &w.o, "deafened", |m| {
            m["lobby"]["voice"]["deafened"] == true
        });
        assert_joined(cx, &w.o, "deafened");
        leave(cx, &mut w);
        assert_eq!(bounds(cx, &w.o, &areas), body, "left at {width}");
        assert_eq!(
            one(cx, &w.o, "voice-section"),
            box_before,
            "left at {width}"
        );
        assert_eq!(bounds(cx, &w.o, &ROWS), before, "left at {width}");
        assert_eq!(
            dump(cx, &w.o)["lobby"]["members"]["alice"]["section"],
            "online"
        );
        assert_eq!(one(cx, &w.o, "voice-join"), join_key);
        assert!(!drawn(cx, &w.o, "voice-controls"));
        assert!(!drawn(cx, &w.o, "voice-leave"));
    }
}

#[gpui::test]
fn every_member_row_has_one_height_and_its_name_stays_put_through_joining_voice(
    cx: &mut TestAppContext,
) {
    let w = in_layout_lobby(cx);
    let row = px(42.);
    let [me, bob, carol] = bounds(
        cx,
        &w.o,
        &["member-row-alice", "member-row-bob", "member-row-Carol"],
    )[..] else {
        unreachable!()
    };
    assert_eq!(
        (me.size.height, bob.size.height, carol.size.height),
        (row, row, row)
    );
    w.lobby.emit(frames::in_voice("dave", true, false, false));
    settle_until(cx, &w.o, "dave joining", |m| {
        m["lobby"]["members"]["dave"]["joining"] == true
    });
    assert_eq!(one(cx, &w.o, "member-row-dave").size.height, row);
    let joining = one(cx, &w.o, "member-name-dave");
    w.lobby.emit(frames::in_voice("dave", false, false, false));
    settle_until(cx, &w.o, "dave connected", |m| {
        m["lobby"]["members"]["dave"]["in_voice"] == true
            && m["lobby"]["members"]["dave"]["joining"] == false
    });
    assert_eq!(one(cx, &w.o, "member-name-dave"), joining, "connected");
    w.lobby.emit(frames::in_voice("dave", false, true, false));
    settle_until(cx, &w.o, "dave muted", |m| {
        m["lobby"]["members"]["dave"]["muted"] == true
    });
    assert_eq!(one(cx, &w.o, "member-row-dave").size.height, row, "muted");
    let muted = one(cx, &w.o, "member-name-dave");
    assert_eq!(muted.origin, joining.origin, "the name still starts here");
    assert_eq!(
        one(cx, &w.o, "member-muted-dave").right(),
        // 15 px trailing inset + 6 px status-pill padding inside the banner card.
        one(cx, &w.o, "member-list").right() - px(21.)
    );
}

#[gpui::test]
fn nothing_moves_through_a_lost_connection_a_failed_send_and_the_return(cx: &mut TestAppContext) {
    let mut w = in_layout_lobby(cx);
    const SURFACES: [&str; 5] = [
        "feed",
        "composer",
        "member-list",
        "voice-section",
        "voice-join",
    ];
    let before = bounds(cx, &w.o, &SURFACES);

    w.lobby.refuse_sse(true);
    w.lobby.drop_socket();
    settle_until(cx, &w.o, "the connection given up on", |m| {
        m["lobby"]["phase"] == "unavailable"
    });
    assert_eq!(bounds(cx, &w.o, &SURFACES), before, "lost");

    w.lobby.refuse_sse(false);
    click(cx, &w.o, "notification-bell");
    click(cx, &w.o, "connection-try-now");
    settle_until(cx, &w.o, "back online", |m| {
        m["lobby"]["phase"] == "connected"
    });
    click(cx, &w.o, "notification-bell");
    assert_eq!(bounds(cx, &w.o, &SURFACES), before, "back online");
    cx.update_window(w.o.window, |_, window, cx| {
        let type_it = WindowStep::Type {
            text: "refused".into(),
            into: Some("composer".into()),
        };
        automation::perform(&w.o.shell, &type_it, window, cx).unwrap();
        window.press("enter", cx);
    })
    .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(250));
    sent_until(cx, &mut w.lobby, "POST /messages", |c| {
        matches!(c, ConnCommand::MessageSend(_))
    });
    w.lobby.reply_message_send(
        429,
        br#"{"error":{"code":"RATE_LIMITED","message":"You are sending Messages too quickly"}}"#
            .to_vec(),
    );
    settle_until(cx, &w.o, "the refusal said", |m| {
        m["lobby"]["notifications"].as_array().unwrap().len() == 1
    });
    let toasts = cx
        .update_window(w.o.window, |_, window, cx| {
            Root::read(window, cx).map_or(0, Root::toast_count)
        })
        .unwrap();
    assert_eq!(toasts, 1, "said as a toast");
    assert_eq!(bounds(cx, &w.o, &SURFACES), before, "failed send");
    cx.executor().advance_clock(lobby_view::RESTORE_AFTER_PAUSE);
    cx.run_until_parked();
    assert_eq!(bounds(cx, &w.o, &SURFACES), before, "the draft back");
}

/// Every auth screen fits the small window under the title bar, its rail, question and field on
/// one left edge.
#[gpui::test]
fn every_auth_screen_fits_the_small_window_on_one_left_edge(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let rt = tokio_rt();
    let lobby = rt.block_on(FakeLobby::start(FakeBehavior::default()));
    let o = common::open_shell(cx, &rt);
    let check = |cx: &mut TestAppContext, screen: &str, field: &'static str| {
        for (w, h) in [(680., 480.), (480., 400.)] {
            resize(cx, &o, w, h);
            let names = ["auth", "auth-column", "auth-rail", "auth-title", field];
            let [area, column, rail, title, field] = bounds(cx, &o, &names)[..] else {
                unreachable!()
            };
            assert!(
                area.origin.y >= px(TITLE_BAR_HEIGHT),
                "{screen} {w}Ã—{h}: the area starts under the title bar"
            );
            assert!(
                inside(column, area),
                "{screen} {w}Ã—{h}: the whole column shows, {column:?} in {area:?}"
            );
            for (what, b) in [("question", title), ("field", field)] {
                assert_eq!(
                    b.origin.x, rail.origin.x,
                    "{screen} {w}Ã—{h}: the {what} starts at the rail's left edge"
                );
            }
        }
    };
    check(cx, "Connect", "lobby-url");
    input(
        cx,
        &o,
        WindowStep::Type {
            text: lobby.origin().to_string(),
            into: Some("lobby-url".into()),
        },
    );
    click(cx, &o, "connect");
    settle_until(cx, &o, "the Email step", |m| m["auth"]["step"] == "Email");
    check(cx, "Email", "email");
}

/// The feed's bubbles stand on the composer's edges.
fn assert_page_insets(cx: &mut TestAppContext, o: &Opened, at: &str) {
    let [composer, other, own] =
        bounds(cx, o, &["composer", "message-text-m1", "message-text-m2"])[..]
    else {
        unreachable!()
    };
    assert_eq!(
        other.left(),
        composer.left(),
        "{at}: the other bubble's left edge"
    );
    assert_eq!(
        own.right(),
        composer.right(),
        "{at}: the own bubble's right edge"
    );
}

#[gpui::test]
fn join_voice_stays_inside_the_member_list_across_sidebar_and_sheet(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let w = in_layout_lobby(cx);
    for (seq, who, text, nonce) in [
        (1, "bob", "Hello from bob", "n1"),
        (2, "alice", "Hello from alice", "n2"),
    ] {
        w.lobby.emit(frames::message(seq, who, text, nonce));
    }
    wait_for(cx, "the Messages", |cx| {
        dump(cx, &w.o)["lobby"]["feed"].as_array().unwrap().len() == 2
    });
    resize(cx, &w.o, 680., 480.);
    assert!(
        drawn(cx, &w.o, "member-list"),
        "the member list at the default size"
    );
    assert_page_insets(cx, &w.o, "680x480");
    let page = one(cx, &w.o, "lobby-page");
    let sidebar = element(cx, &w.o, "members").expect("docked");
    assert_eq!(page.left(), px(lobby_view::SIDEBAR_SLIM_W));
    assert_eq!(page.top(), px(TITLE_BAR_HEIGHT));
    assert_eq!(page.right(), px(673.));
    assert_eq!(bottom(page), px(473.));
    assert_eq!(sidebar.left(), px(0.));
    assert_eq!(sidebar.right(), page.left());
    assert_eq!(sidebar.top(), page.top());
    assert_eq!(bottom(sidebar), bottom(page));
    let composer = one(cx, &w.o, "composer");
    assert_eq!(composer.left() - page.left(), px(17.));
    assert_eq!(page.right() - composer.right(), px(17.));
    assert_eq!(bottom(page) - bottom(composer), px(17.));
    assert_eq!(composer.size.height, px(40.));
    let dot = one(cx, &w.o, "member-avatar-alice");
    assert_eq!(dot.left() - sidebar.left(), px(18.));
    #[cfg(target_os = "windows")]
    {
        assert_eq!(
            one(cx, &w.o, "lobby-switcher-name").left(),
            dot.left(),
            "the Lobby title aligns with the member list's leading edge"
        );
    }
    let list = one(cx, &w.o, "member-list");
    assert_eq!(bottom(list), bottom(sidebar));
    assert!(inside(
        one(cx, &w.o, "voice-join"),
        one(cx, &w.o, "voice-section")
    ));

    resize(cx, &w.o, NARROW_BELOW - 120., 400.);
    assert!(!drawn(cx, &w.o, "member-list"), "folded");
    let page = one(cx, &w.o, "lobby-page");
    let composer = one(cx, &w.o, "composer");
    assert_eq!(px(400.) - bottom(page), px(7.));
    assert_eq!(bottom(page) - bottom(composer), px(17.));
    assert_eq!(composer.size.height, px(40.));
    assert_page_insets(cx, &w.o, "480x400");
    assert!(!drawn(cx, &w.o, "voice-join"));
    let switcher = one(cx, &w.o, "lobby-switcher-trigger");
    let members_at = element(cx, &w.o, "members-toggle").expect("Members is in the title bar");
    assert!(
        members_at.left() >= switcher.right(),
        "the sidebar toggle sits beside the Lobby switcher"
    );
    sidebar_step(cx, &w.o, WindowStep::Click("members-toggle".into()));
    let sheet = element(cx, &w.o, "members").expect("the sheet is open");
    assert_eq!(element(cx, &w.o, "members-toggle"), Some(members_at));
    assert_eq!(
        sheet.left(),
        px(ISLAND_GAP),
        "the unfolded sheet opens on the left"
    );
    assert!(inside(
        one(cx, &w.o, "voice-join"),
        one(cx, &w.o, "voice-section")
    ));
    assert_eq!(
        px(400.) - bottom(sheet),
        px(ISLAND_GAP),
        "the unfolded sheet keeps its air below"
    );
    press(cx, &w.o, "escape");
    assert!(!drawn(cx, &w.o, "member-list"), "the sheet is folded again");
    assert!(!drawn(cx, &w.o, "voice-join"));

    resize(cx, &w.o, 1440., 900.);
    assert_page_insets(cx, &w.o, "1440x900");
    let [feed_box, composer] = bounds(cx, &w.o, &["feed", "composer"])[..] else {
        unreachable!()
    };
    assert_eq!(
        feed_box.size.width - composer.size.width,
        px(32.),
        "the composer keeps its page insets"
    );
    assert_eq!(px(900.) - bottom(composer), px(24.));
    assert_eq!(
        composer.origin.x - feed_box.origin.x,
        feed_box.origin.x + feed_box.size.width - (composer.origin.x + composer.size.width),
        "centred in the main column"
    );
}

const ROWS: [&str; 4] = [
    "member-row-alice",
    "member-row-bob",
    "member-row-dave",
    "member-row-Carol",
];

fn bottom(b: Bounds<Pixels>) -> Pixels {
    b.origin.y + b.size.height
}

#[gpui::test]
fn the_voice_box_grows_one_row_when_a_peer_joins(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let w = in_layout_lobby(cx);
    let rows = bounds(cx, &w.o, &ROWS);
    let gap = px(4.);
    let stride = px(42.) + gap;
    for pair in rows.windows(2) {
        assert_eq!(pair[0].size.height, px(42.));
        assert_eq!(pair[1].top() - pair[0].top(), stride);
    }
    let box_one = one(cx, &w.o, "voice-section");
    assert_eq!(box_one, one(cx, &w.o, "voice-join"));
    assert_eq!(
        box_one.top(),
        one(cx, &w.o, "lobby-page").top(),
        "Join Voice aligns with the top of the chat box"
    );
    assert_eq!(bottom(box_one) + gap, rows[0].top());

    bob_is_in_voice(cx, &w);
    let box_two = one(cx, &w.o, "voice-section");
    assert_eq!(
        bounds(cx, &w.o, &ROWS),
        [rows[1], rows[0], rows[2], rows[3]]
    );
    let outset = px(2.);
    assert_eq!(box_two.top(), box_one.top(), "top stays aligned");
    assert!(inside(box_one, box_two) && inside(rows[0], box_two));
    assert_eq!(box_two.size.height - box_one.size.height, stride + outset);
    assert_eq!(
        bottom(box_two) + (gap - outset),
        rows[1].top(),
        "it stops clear of alice's row"
    );
}

#[gpui::test]
fn going_idle_and_becoming_owner_move_no_row(cx: &mut TestAppContext) {
    let w = in_layout_lobby(cx);
    let rows = bounds(cx, &w.o, &ROWS);
    for (name, presence, word) in [
        ("bob", Presence::Idle, "idle"),
        ("dave", Presence::Dnd, "dnd"),
        ("alice", Presence::Idle, "idle"),
    ] {
        w.lobby
            .emit(LiveEvent::MemberUpsert(frames::member(name, presence)));
        settle_until(cx, &w.o, name, |m| {
            m["lobby"]["members"][name]["presence"] == word
        });
        assert_eq!(bounds(cx, &w.o, &ROWS), rows, "{name} {presence:?}");
    }
    for owner in ["alice", "bob"] {
        let mut lobby = FakeLobby::lobby_info(PROTOCOL_VERSION);
        lobby.owner = Some(frames::member(owner, Presence::Online).id);
        w.lobby.emit(LiveEvent::LobbyUpdate(Box::new(lobby)));
        settle_until(cx, &w.o, owner, |m| {
            m["lobby"]["members"][owner]["owner"] == true
        });
        assert_eq!(bounds(cx, &w.o, &ROWS), rows, "{owner} owns the Lobby");
    }
}

#[gpui::test]
fn the_title_bar_controls_line_up(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let w = in_layout_lobby(cx);
    let o = &w.o;
    cx.update(|cx| {
        let lobbies = o.shell.read(cx).lobbies.clone();
        lobbies.update(cx, |l, cx| l.set_node_away(SIDE_ID, true, cx));
    });
    cx.run_until_parked();
    for (width, h) in [(680., 480.), (480., 400.), (1100., 720.)] {
        resize(cx, o, width, h);
        cx.update_window(o.window, |_, window, cx| {
            window.render_frame(cx);
            let ids = [
                "lobby-switcher",
                "members-toggle",
                "notification-bell",
                "settings-toggle",
            ];
            for id in ids {
                let b = window.find(id).bounds();
                assert_eq!(b.size.height, px(BAR_CONTROL_H), "{width}: {id} {b:?}");
                let middle = b.origin.y + b.size.height / 2.;
                assert!(
                    (middle - px(TITLE_BAR_HEIGHT / 2.)).abs() <= px(0.5),
                    "{width}: {id} sits off the bar's middle: {b:?}"
                );
            }
            let switcher = window.find("lobby-switcher").bounds();
            let toggle = window.find("members-toggle").bounds();
            assert_eq!(toggle.size.width, px(BAR_CONTROL_H), "toggle is square");
            assert!(
                toggle.left() >= switcher.right(),
                "{width}: sidebar toggle sits right of the switcher"
            );
            let bell = window.find("notification-bell").bounds();
            assert_eq!(bell.size.width, px(BAR_CONTROL_H), "the bell is square");
            assert!(
                bell.left() > toggle.right(),
                "{width}: sidebar toggle stays on the left side"
            );
            let cog = window.find("settings-toggle").bounds();
            assert_eq!(cog.size.width, px(BAR_CONTROL_H), "the cog is square");
            assert!(
                cog.origin.x >= bell.origin.x + bell.size.width,
                "{width}: the cog is right of the bell"
            );
        })
        .unwrap();
    }
}

#[gpui::test]
fn a_long_lobby_name_never_pushes_the_bell_or_the_cog(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let w = in_layout_lobby(cx);
    cx.update(|cx| {
        let lobbies = w.o.shell.read(cx).lobbies.clone();
        lobbies.update(cx, |l, cx| l.set_node_away(SIDE_ID, true, cx));
    });
    cx.run_until_parked();
    for name in ["The Den".into(), "W".repeat(40)] {
        let mut lobby = FakeLobby::lobby_info(PROTOCOL_VERSION);
        lobby.name = name.clone().into();
        w.lobby.emit(LiveEvent::LobbyUpdate(Box::new(lobby)));
        settle_until(cx, &w.o, "the long name", |m| {
            m["lobby"]["name"] == name.as_str()
        });
        for width in [480., 600., 680., 1440.] {
            resize(cx, &w.o, width, 480.);
            let [left, toggle, right] = bounds(
                cx,
                &w.o,
                &[
                    "lobby-switcher-trigger",
                    "members-toggle",
                    "title-bar-right",
                ],
            )[..] else {
                unreachable!()
            };
            assert!(
                toggle.left() >= left.right(),
                "{width} {name}: {left:?} {toggle:?}"
            );
            assert!(
                right.left() >= toggle.right(),
                "{width} {name}: {toggle:?} {right:?}"
            );
            assert!(right.right() <= px(width));
        }
    }
}

fn sidebar_step(cx: &mut TestAppContext, o: &Opened, step: WindowStep) {
    cx.update_window(o.window, |_, window, cx| {
        automation::perform(&o.shell, &step, window, cx).unwrap();
    })
    .unwrap();
    cx.run_until_parked();
}

fn drag_edge(cx: &mut TestAppContext, o: &Opened, dx: f32) {
    let id = "sidebar-edge".to_owned();
    sidebar_step(cx, o, WindowStep::Drag { id, by: (dx, 0.) });
}

fn double_click_edge(cx: &mut TestAppContext, o: &Opened) {
    cx.update_window(o.window, |_, window, cx| {
        window.render_frame(cx);
        let at = automation::element_bounds(window, "sidebar-edge")
            .expect("the edge is drawn")
            .center();
        let modifiers = window.modifiers();
        for click_count in [1, 2] {
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: at,
                    modifiers,
                    click_count,
                    first_mouse: false,
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position: at,
                    modifiers,
                    click_count,
                }),
                cx,
            );
            window.render_frame(cx);
        }
    })
    .unwrap();
    cx.run_until_parked();
}

fn press(cx: &mut TestAppContext, o: &Opened, key: &str) {
    cx.update_window(o.window, |_, window, cx| window.press(key, cx))
        .unwrap();
    cx.run_until_parked();
}

fn element(cx: &mut TestAppContext, o: &Opened, id: &str) -> Option<Bounds<Pixels>> {
    cx.update_window(o.window, |_, window, cx| {
        window.render_frame(cx);
        automation::element_bounds(window, id)
    })
    .unwrap()
}

fn sidebar_w(cx: &mut TestAppContext, o: &Opened) -> f32 {
    f32::from(element(cx, o, "members").expect("docked").size.width)
}

/// The width this device keeps for the node Lobby's own layout holds the member list in.
fn saved_width(cx: &mut TestAppContext, o: &Opened) -> Option<f32> {
    cx.read(|cx| o.shell.read(cx).lobbies.read(cx).node_size(SIDE_ID))
}

#[gpui::test]
fn the_sidebar_is_dragged_within_the_window(cx: &mut TestAppContext) {
    let w = in_layout_lobby(cx);
    let o = &w.o;
    resize(cx, o, 680., 480.);
    let members = element(cx, o, "members").unwrap();
    let edge = element(cx, o, "sidebar-edge").unwrap();
    let feed = one(cx, o, "feed");
    assert_eq!(members.size.width, px(lobby_view::SIDEBAR_SLIM_W));
    assert!(inside(edge, members), "the band lies in the sidebar");
    assert!(
        edge.right() <= feed.origin.x,
        "and none of it over the feed"
    );
    assert_eq!(saved_width(cx, o), None);

    let after_drag = lobby_view::SIDEBAR_SLIM_W + 80.;
    drag_edge(cx, o, 80.);
    assert_eq!(sidebar_w(cx, o), after_drag);
    let wider = one(cx, o, "feed");
    assert_eq!(
        wider.size.width,
        feed.size.width - px(80.),
        "the feed gives way"
    );
    assert_eq!(saved_width(cx, o), Some(after_drag));
    let toasts = cx.read(|cx| Theme::global(cx).notification.margins.right);
    assert_eq!(toasts, px(8.), "toasts stay at the page's right edge");

    drag_edge(cx, o, 200.);
    assert_eq!(
        sidebar_w(cx, o),
        680. - lobby_view::MAIN_MIN - 9.,
        "the chat keeps its measure"
    );
    resize(cx, o, 1100., 700.);
    drag_edge(cx, o, 200.);
    assert_eq!(sidebar_w(cx, o), lobby_view::SIDEBAR_MAX);
    drag_edge(cx, o, -220.);
    assert_eq!(sidebar_w(cx, o), lobby_view::SIDEBAR_MIN);
    drag_edge(cx, o, 200.);
    assert_eq!(sidebar_w(cx, o), 400.);

    resize(cx, o, 650., 480.);
    assert_eq!(
        sidebar_w(cx, o),
        650. - lobby_view::MAIN_MIN - 9.,
        "clamped to the window"
    );
    resize(cx, o, NARROW_BELOW - 10., 480.);
    assert!(
        !drawn(cx, o, "member-list") && element(cx, o, "sidebar-edge").is_none(),
        "folded"
    );
    resize(cx, o, 1100., 700.);
    assert_eq!(sidebar_w(cx, o), 400., "the chosen width comes back");

    press(cx, o, "ctrl-alt-left");
    assert_eq!(sidebar_w(cx, o), 400. - lobby_view::SIDEBAR_STEP);
    press(cx, o, "ctrl-alt-right");
    press(cx, o, "ctrl-alt-right");
    assert_eq!(sidebar_w(cx, o), 400. + lobby_view::SIDEBAR_STEP);
    assert_eq!(saved_width(cx, o), Some(416.));

    double_click_edge(cx, o);
    assert_eq!(sidebar_w(cx, o), lobby_view::SIDEBAR_W, "the default again");
    assert_eq!(saved_width(cx, o), None);
}

fn set_scale(cx: &mut TestAppContext, o: &Opened, percent: u16) {
    let lobbies = cx.read(|cx| o.shell.read(cx).lobbies.clone());
    cx.update(|cx| lobbies.update(cx, |l, cx| l.update_settings(|s| s.ui_scale = percent, cx)));
    cx.run_until_parked();
}

fn ui_scale(cx: &mut TestAppContext, o: &Opened) -> u16 {
    cx.read(|cx| o.shell.read(cx).lobbies.read(cx).settings().ui_scale)
}

#[gpui::test]
fn the_size_keys_step_the_scale_to_its_ends_and_back_to_100(cx: &mut TestAppContext) {
    let w = in_layout_lobby(cx);
    let o = &w.o;
    assert_eq!(ui_scale(cx, o), 100);
    for (key, percent) in [
        ("ctrl-=", 110),
        ("ctrl-=", 120),
        ("ctrl--", 110),
        ("ctrl-0", 100),
        ("ctrl-+", 110),
        ("ctrl-shift-=", 120),
        ("ctrl-0", 100),
    ] {
        press(cx, o, key);
        assert_eq!(ui_scale(cx, o), percent, "{key}");
    }
    for _ in 0..9 {
        press(cx, o, "ctrl-=");
    }
    assert_eq!(ui_scale(cx, o), 150, "the top stops");
    for _ in 0..9 {
        press(cx, o, "ctrl--");
    }
    assert_eq!(ui_scale(cx, o), 80, "and so does the bottom");
    let font = cx.read(|cx| Theme::global(cx).font_size);
    assert_eq!(
        font,
        px(12.8),
        "the theme's font size is the rem size every length follows"
    );
}

#[gpui::test]
fn a_bigger_scale_folds_the_sidebar_sooner(cx: &mut TestAppContext) {
    let w = in_layout_lobby(cx);
    let o = &w.o;
    // The rule is in design pixels: the window's width over the scale.
    let slim = lobby_view::SIDEBAR_SLIM_W;
    let wide = lobby_view::SIDEBAR_W;
    for (window_w, percent, sidebar) in [
        (680., 100, Some(slim)),
        (680., 125, None),
        (680., 80, Some(slim * 0.8)),
        (900., 150, Some(slim * 1.5)),
        (899., 150, None),
        (1100., 150, Some(slim * 1.5)),
        (1400., 150, Some(wide * 1.5)),
        (1400., 100, Some(wide)),
        (480., 80, Some(slim * 0.8)),
        (480., 100, None),
    ] {
        set_scale(cx, o, percent);
        resize(cx, o, window_w, 480.);
        let shown = drawn(cx, o, "member-list").then(|| sidebar_w(cx, o));
        match (shown, sidebar) {
            (Some(got), Some(want)) => {
                assert!(
                    (got - want).abs() < 0.5,
                    "{window_w} at {percent}%: {got} not {want}"
                )
            }
            (got, want) => assert_eq!(got, want, "{window_w} at {percent}%"),
        }
        let feed = one(cx, o, "feed");
        let window = f32::from(feed.origin.x + feed.size.width);
        assert!(
            window <= window_w,
            "{window_w} at {percent}%: the feed leaves the window"
        );
    }
}

#[gpui::test]
fn the_lobby_surfaces_stay_inside_the_window_at_both_heights(cx: &mut TestAppContext) {
    let w = in_layout_lobby(cx);
    for (seq, who, text, nonce) in [
        (1, "bob", "First from bob", "n1"),
        (2, "bob", "Second from bob", "n2"),
        (3, "alice", "Alice answers", "n3"),
    ] {
        w.lobby.emit(frames::message(seq, who, text, nonce));
    }
    wait_for(cx, "the Messages", |cx| {
        dump(cx, &w.o)["lobby"]["feed"].as_array().unwrap().len() == 3
    });
    for window_h in [480., 400.] {
        resize(cx, &w.o, 680., window_h);
        for id in ["feed", "composer", "member-list", "voice-section"] {
            assert!(
                inside(
                    one(cx, &w.o, id),
                    Bounds::new(gpui::point(px(0.), px(0.)), size(px(680.), px(window_h)))
                ),
                "{id} stays inside at {window_h}"
            );
        }
    }
}

fn collapsed(cx: &mut TestAppContext, o: &Opened) -> bool {
    cx.read(|cx| {
        let lobbies = o.shell.read(cx).lobbies.read(cx);
        lobbies.nodes_away().contains(SIDE_ID)
    })
}

#[gpui::test]
fn the_sidebar_is_put_away_past_its_minimum_and_comes_back_at_its_last_width(
    cx: &mut TestAppContext,
) {
    let w = in_layout_lobby(cx);
    let o = &w.o;
    let click_toggle = |cx: &mut TestAppContext| {
        cx.update_window(o.window, |_, window, cx| {
            let step = WindowStep::Click("members-toggle".into());
            automation::perform(&o.shell, &step, window, cx).unwrap();
        })
        .unwrap();
        cx.run_until_parked();
    };
    resize(cx, o, 1100., 700.);
    drag_edge(cx, o, 60.);
    assert_eq!(sidebar_w(cx, o), 324.);
    assert!(
        element(cx, o, "members-toggle").is_none(),
        "docked: the list already says who is here"
    );
    let feed = one(cx, o, "feed");

    // A drag that overshoots the minimum keeps the sidebar until dragged past collapse slack.
    drag_edge(cx, o, -124.);
    assert_eq!(sidebar_w(cx, o), lobby_view::SIDEBAR_MIN);
    assert!(!collapsed(cx, o));
    drag_edge(cx, o, -50.);
    assert_eq!(
        sidebar_w(cx, o),
        lobby_view::SIDEBAR_MIN,
        "within the slack"
    );
    drag_edge(cx, o, 124.);
    assert_eq!(sidebar_w(cx, o), 324.);

    drag_edge(cx, o, -210.);
    assert!(collapsed(cx, o));
    assert_eq!(
        saved_width(cx, o),
        Some(lobby_view::SIDEBAR_MIN),
        "the width it had at the edge of the minimum is kept"
    );
    assert!(!drawn(cx, o, "members"), "nothing is left of it");
    assert!(element(cx, o, "members-toggle").is_some());
    assert!(
        one(cx, o, "feed").size.width > feed.size.width,
        "the feed has the room"
    );
    resize(cx, o, 900., 700.);
    assert!(collapsed(cx, o), "narrower, still put away");
    resize(cx, o, 1100., 700.);

    click_toggle(cx);
    assert!(!collapsed(cx, o));
    assert_eq!(sidebar_w(cx, o), lobby_view::SIDEBAR_MIN, "its last width");
    assert!(
        element(cx, o, "members-toggle").is_none(),
        "docked again: the button goes"
    );

    // The keyboard: stepping past the minimum puts it away, widening brings it back.
    press(cx, o, "ctrl-alt-left");
    assert!(collapsed(cx, o), "one step past the minimum");
    press(cx, o, "ctrl-alt-left");
    assert!(collapsed(cx, o));
    press(cx, o, "ctrl-alt-right");
    assert!(!collapsed(cx, o));
    assert_eq!(
        sidebar_w(cx, o),
        lobby_view::SIDEBAR_MIN,
        "at the width it left"
    );

    // A window too narrow to dock folds it into the sheet, put away or not.
    press(cx, o, "ctrl-alt-left");
    resize(cx, o, NARROW_BELOW - 10., 480.);
    assert!(element(cx, o, "members-toggle").is_some() && !drawn(cx, o, "member-list"));
    click_toggle(cx);
    assert!(
        drawn(cx, o, "member-list"),
        "narrow: the button opens the sheet"
    );
    assert!(collapsed(cx, o), "and what was put away stays put away");
}

/// The deepest focused element's leaf id and accessible label (from `test_support`).
fn focused_info(cx: &mut TestAppContext, o: &Opened) -> Option<(String, Option<String>)> {
    cx.update_window(o.window, |_, window, cx| {
        window.render_frame(cx);
        lobby_desktop::ui::test_probe::snapshots(window)
            .into_iter()
            .filter(|s| s.focused() == Some(true))
            .max_by_key(|s| s.path().len())
            .and_then(|s| {
                let id = s.path().last()?.to_string();
                let label = s.label().map(ToString::to_string);
                Some((id, label))
            })
    })
    .unwrap()
}

/// Walks Tab `steps` times and records every focused `(id, label)` seen along the way.
fn tab_walk(
    cx: &mut TestAppContext,
    o: &Opened,
    steps: usize,
) -> Vec<Option<(String, Option<String>)>> {
    let mut seen = Vec::with_capacity(steps);
    for _ in 0..steps {
        press(cx, o, "tab");
        seen.push(focused_info(cx, o));
    }
    seen
}

/// Tabs until `predicate` matches the focused `(id, label)`, panicking with visited stops.
fn tab_until(
    cx: &mut TestAppContext,
    o: &Opened,
    what: &str,
    max_steps: usize,
    predicate: impl Fn(&str, Option<&str>) -> bool,
) {
    let mut visited = Vec::new();
    for _ in 0..max_steps {
        let now = focused_info(cx, o);
        if let Some((ref id, ref label)) = now
            && predicate(id, label.as_deref())
        {
            return;
        }
        visited.push(now);
        press(cx, o, "tab");
    }
    panic!("Tab never reached {what}; visited: {visited:?}");
}

fn tab_to(cx: &mut TestAppContext, o: &Opened, target: &str, max_steps: usize) {
    tab_until(cx, o, target, max_steps, |id, _| id == target);
}

#[gpui::test]
fn keyboard_tabbing_reaches_wide_controls_member_cards_and_clears_focus_rings(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let w = in_layout_lobby(cx);
    let o = &w.o;
    resize(cx, o, 680., 480.);

    // Focus ring clearance inside the scrollable member list: 3 px outer ring must not clip.
    let list = one(cx, o, "member-list");
    let ring = px(3.);
    let join = one(cx, o, "voice-join");
    assert!(
        join.top() - list.top() >= ring,
        "Join Voice top ring clips: join.top={:?} list.top={:?}",
        join.top(),
        list.top()
    );
    assert!(join.left() - list.left() >= ring);
    assert!(list.right() - join.right() >= ring);
    for row_name in ROWS {
        let row = one(cx, o, row_name);
        assert!(row.left() - list.left() >= ring, "{row_name} left clips");
        assert!(list.right() - row.right() >= ring, "{row_name} right clips");
        assert!(
            bottom(list) - bottom(row) >= ring,
            "{row_name} bottom clips"
        );
    }

    // Full Tab cycle across the wide Lobby window: must visit own row (alice) and every peer,
    // Voice, title bar, and composer controls.
    let visited = tab_walk(cx, o, 24);
    let ids: Vec<&str> = visited
        .iter()
        .flatten()
        .map(|(id, _)| id.as_str())
        .collect();
    for expected in [
        "input-state",
        "attach-button",
        "format-menu",
        "lobby-switcher",
        "notification-bell",
        "settings-toggle",
        "voice-join",
    ] {
        assert!(
            ids.contains(&expected),
            "Tab walk missed {expected}; visited: {visited:?}"
        );
    }
    for member in ["alice (you)", "bob", "dave", "Carol"] {
        assert!(
            visited.iter().flatten().any(|(id, label)| {
                id.starts_with("member-row-btn-") && label.as_deref() == Some(member)
            }),
            "Tab walk missed member row for {member}; visited: {visited:?}"
        );
    }

    // Own member row (alice) opens the Member Card via Enter, traps Tab inside it, and closes
    // on Escape.
    tab_until(cx, o, "member alice", 20, |id, label| {
        id.starts_with("member-row-btn-") && label == Some("alice (you)")
    });
    press(cx, o, "enter");
    assert!(
        element(cx, o, "member-card").is_some(),
        "Enter on own member row opens Member Card"
    );
    let card_stops = tab_walk(cx, o, 8);
    for (id, _) in card_stops.iter().flatten() {
        assert!(
            !matches!(
                id.as_str(),
                "voice-join" | "attach-button" | "format-menu" | "input-state"
            ) && !id.starts_with("member-row-btn-"),
            "Tab escaped open Member Card to {id}: {card_stops:?}"
        );
    }
    press(cx, o, "escape");
    assert!(
        element(cx, o, "member-card").is_none(),
        "Escape closes own Member Card"
    );
    assert_eq!(
        focused_info(cx, o).and_then(|(_, label)| label).as_deref(),
        Some("alice (you)"),
        "Escape returns focus to own member row"
    );

    // Peer member row (bob) also opens the Member Card via Enter, traps Tab, and restores focus
    // to bob on Escape.
    tab_until(cx, o, "member bob", 20, |id, label| {
        id.starts_with("member-row-btn-") && label == Some("bob")
    });
    press(cx, o, "enter");
    assert!(
        element(cx, o, "member-card").is_some(),
        "Enter on peer member row opens Member Card"
    );
    let peer_stops = tab_walk(cx, o, 8);
    for (id, _) in peer_stops.iter().flatten() {
        assert!(
            !matches!(
                id.as_str(),
                "voice-join" | "attach-button" | "format-menu" | "input-state"
            ) && !id.starts_with("member-row-btn-"),
            "Tab escaped open peer Member Card to {id}: {peer_stops:?}"
        );
    }
    press(cx, o, "escape");
    assert!(
        element(cx, o, "member-card").is_none(),
        "Escape closes peer Member Card"
    );
    assert_eq!(
        focused_info(cx, o).and_then(|(_, label)| label).as_deref(),
        Some("bob"),
        "Escape returns focus to peer member row"
    );

    // Clicking a member @mention in chat opens the compact info-only Member Card (name + member
    // since, without volume slider or owner controls).
    w.lobby
        .emit(frames::message(1, "alice", "hey @bob", "m-mention"));
    wait_for(cx, "the mention Message", |cx| {
        dump(cx, &w.o)["lobby"]["feed"].as_array().unwrap().len() == 1
    });
    let mention = one(cx, &w.o, "mention-bob");
    let pos = mention.center();
    cx.update_window(w.o.window, |_, window, cx| {
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: pos,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: pos,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
    })
    .unwrap();
    cx.run_until_parked();
    assert!(
        element(cx, &w.o, "member-card").is_some(),
        "clicking @bob opens the Member Card"
    );
    assert!(
        element(cx, &w.o, "member-since").is_some(),
        "compact mention card shows Member since"
    );
    assert!(
        element(cx, &w.o, "member-make-owner").is_none(),
        "compact mention card omits owner actions"
    );
    press(cx, &w.o, "escape");
    assert!(
        element(cx, &w.o, "member-card").is_none(),
        "Escape closes the mention Member Card"
    );
}

#[gpui::test]
fn keyboard_tabbing_opens_menus_voice_controls_and_narrow_members_sheet(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut w = in_layout_lobby(cx);
    let o = &w.o;
    resize(cx, o, 680., 480.);
    let list = one(cx, o, "member-list");
    let ring = px(3.);

    // Title-bar menus and popovers open via Enter and close via Escape.
    tab_to(cx, o, "notification-bell", 20);
    press(cx, o, "enter");
    assert!(
        drawn(cx, o, "notification-center"),
        "Enter on notification-bell opens Notification Center"
    );
    press(cx, o, "escape");
    assert!(
        !drawn(cx, o, "notification-center"),
        "Escape closes Notification Center"
    );

    tab_to(cx, o, "lobby-switcher", 20);
    press(cx, o, "enter");
    assert!(
        drawn(cx, o, "switcher-add"),
        "Enter on lobby-switcher opens Lobby Switcher menu"
    );
    press(cx, o, "escape");
    assert!(
        !drawn(cx, o, "switcher-add"),
        "Escape closes Lobby Switcher menu"
    );

    tab_to(cx, o, "format-menu", 20);
    press(cx, o, "enter");
    assert!(
        element(cx, o, "format-bold").is_some(),
        "Enter on format-menu opens Formatting menu"
    );
    press(cx, o, "escape");
    assert!(
        element(cx, o, "format-bold").is_none(),
        "Escape closes Formatting menu"
    );

    // After joining Voice, every voice control clears the member list's top edge too.
    tab_to(cx, o, "voice-join", 20);
    press(cx, o, "enter");
    sent_until(cx, &mut w.lobby, "POST /voice", |c| {
        matches!(c, ConnCommand::VoiceJoin(_))
    });
    admit(cx, &w);
    for key in ["voice-mute", "voice-deafen", "share-screen", "voice-leave"] {
        let b = one(cx, &w.o, key);
        assert!(
            b.top() - list.top() >= ring,
            "{key} top ring clips: b.top={:?} list.top={:?}",
            b.top(),
            list.top()
        );
    }
    leave(cx, &mut w);

    // Narrow window: Tab to Members button, Enter opens sheet, Tab stays trapped inside the sheet
    // and visits Join Voice + own row, Escape folds it.
    let o = &w.o;
    resize(cx, o, 480., 400.);
    tab_to(cx, o, "members-toggle", 20);
    press(cx, o, "enter");
    assert!(
        drawn(cx, o, "member-list"),
        "Enter on members-toggle opens the Members sheet"
    );
    let sheet_list = one(cx, o, "member-list");
    let sheet_join = one(cx, o, "voice-join");
    assert!(
        sheet_join.top() - sheet_list.top() >= ring,
        "sheet Join Voice top ring clips"
    );
    let sheet_stops = tab_walk(cx, o, 10);
    assert!(
        sheet_stops
            .iter()
            .flatten()
            .any(|(id, _)| id == "voice-join"),
        "Members sheet Tab walk missed voice-join: {sheet_stops:?}"
    );
    assert!(
        sheet_stops.iter().flatten().any(|(id, label)| {
            id.starts_with("member-row-btn-") && label.as_deref() == Some("alice (you)")
        }),
        "Members sheet Tab walk missed own row alice: {sheet_stops:?}"
    );
    for (id, _) in sheet_stops.iter().flatten() {
        assert!(
            !matches!(
                id.as_str(),
                "attach-button" | "format-menu" | "notification-bell" | "input-state"
            ),
            "Tab escaped unfolded Members sheet to {id}: {sheet_stops:?}"
        );
    }
    press(cx, o, "escape");
    assert!(
        !drawn(cx, o, "member-list"),
        "Escape folds the Members sheet"
    );
    assert_eq!(
        focused_info(cx, o).map(|(id, _)| id).as_deref(),
        Some("members-toggle"),
        "Escape returns focus to members-toggle"
    );
}

#[gpui::test]
fn keyboard_tabbing_navigates_settings_and_restores_focus(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let w = in_layout_lobby(cx);
    let o = &w.o;
    resize(cx, o, 480., 400.);

    // Settings opens via keyboard, exposes Back and section tabs to Tab, and closes on Escape.
    tab_to(cx, o, "settings-toggle", 20);
    press(cx, o, "enter");
    assert!(
        drawn(cx, o, "settings"),
        "Enter on settings-toggle opens Settings"
    );
    let settings_stops = tab_walk(cx, o, 36);
    let settings_ids: Vec<&str> = settings_stops
        .iter()
        .flatten()
        .map(|(id, _)| id.as_str())
        .collect();
    for expected in [
        "settings-back",
        "settings-tab-profile",
        "settings-tab-voice",
        "settings-tab-notifications",
        "settings-tab-window",
        #[cfg(windows)]
        "settings-tab-keys",
        "settings-tab-updates",
        "picture-change",
        "monitor",
        "size-smaller",
        "size-larger",
        #[cfg(windows)]
        "hotkey-mute",
    ] {
        assert!(
            settings_ids.contains(&expected),
            "Settings Tab walk missed {expected}; visited: {settings_stops:?}"
        );
    }
    press(cx, o, "escape");
    assert!(!drawn(cx, o, "settings"), "Escape closes Settings");
    assert_eq!(
        focused_info(cx, o).map(|(id, _)| id).as_deref(),
        Some("settings-toggle"),
        "Escape returns focus to settings-toggle when opened via keyboard"
    );

    // Opening Settings with the mouse and closing it returns focus to the message composer.
    click(cx, o, "settings-toggle");
    assert!(drawn(cx, o, "settings"), "click opens Settings");
    click(cx, o, "settings-back");
    assert!(!drawn(cx, o, "settings"), "clicking Back closes Settings");
    assert_eq!(
        focused_info(cx, o).map(|(id, _)| id).as_deref(),
        Some("input-state"),
        "mouse-driven Settings close returns focus to composer"
    );
}

/// A core-only Lobby (`capabilities: []`) hides Voice, Screen Share, Ink, and 7TV emote controls
/// cleanly and remains usable in the 480x400 small window.
#[gpui::test]
fn chat_only_lobby_fits_small_window_without_optional_controls(cx: &mut TestAppContext) {
    let w = common::scripted::in_lobby_with(
        cx,
        FakeBehavior {
            me: "alice".into(),
            members: vec![("bob".into(), Presence::Online)],
            capabilities: Some(vec![]),
            ..FakeBehavior::default()
        },
    );
    resize(cx, &w.o, 480., 400.);
    let window = Bounds::new(gpui::Point::default(), size(px(480.), px(400.)));
    for name in ["feed", "composer"] {
        let b = one(cx, &w.o, name);
        assert!(
            inside(b, window),
            "{name} fits inside 480x400 small window: {b:?}"
        );
    }
    // Open the narrow Members sheet and verify Voice / Share controls are absent.
    click(cx, &w.o, "members-toggle");
    assert!(!drawn(cx, &w.o, "voice-section"));
    assert!(!drawn(cx, &w.o, "voice-join"));
    assert!(!drawn(cx, &w.o, "share-screen"));
    press(cx, &w.o, "escape");

    // Live chat message arrives and renders cleanly in the 480x400 chat-only Lobby.
    w.lobby
        .emit(frames::message(1, "bob", "hello core lobby", "n-core-1"));
    settle_until(cx, &w.o, "core chat message rendered", |m| {
        m["lobby"]["feed"]
            .as_array()
            .is_some_and(|xs| xs.len() == 1 && xs[0]["text"] == "hello core lobby")
    });
}
