use std::collections::{BTreeMap, HashSet};

use lobby_protocol::{
    AuthorRef, ChatCursor, ChatEvent, LobbyInfo, Member, Message, MessageId, MessagePage,
    PROTOCOL_VERSION, Presence, SequencedEvent, UnixMs, UserId,
};

use super::*;
use crate::LoadedLobbyCache;

fn message_by(id: i64, author: UserId, name: &str, nonce: &str) -> Message {
    Message {
        id: MessageId::new(id).unwrap(),
        author: AuthorRef {
            id: author,
            username: name.into(),
            avatar: None,
            deactivated: false,
        },
        content: format!("{id}"),
        attachments: Vec::new(),
        nonce: nonce.parse().unwrap(),
        created_at: UnixMs(id),
        edited_at: None,
        reply_to: None,
        reactions: Vec::new(),
    }
}

fn message(id: i64, nonce: &str) -> Message {
    message_by(id, UserId::random(), "x", nonce)
}

fn lobby_info() -> LobbyInfo {
    LobbyInfo {
        instance_id: "lby_aaaaaaaaaaaaaaaaaaaaaaaa".parse().unwrap(),
        name: "Test".into(),
        icon: None,
        upload_max_bytes: 1024,
        magic_code_sends: 3,
        join_requests_enabled: true,
        set_up: true,
        owner: None,
        protocol_version: PROTOCOL_VERSION,
        server_version: "0.2.6".into(),
        capabilities: Vec::new(),
    }
}

#[test]
fn chat_events_fold_edits_reactions_deletes_and_advance_cursor() {
    let mut state = LobbyState::default();
    let page = MessagePage {
        messages: (5..=8).map(|i| message(i, &format!("n{i}"))).collect(),
        has_more: true,
        cursor: ChatCursor::new(10),
    };
    state.apply_ready_reset(&page);
    assert_eq!(state.cursor, 10);
    assert_eq!(state.older, Older::Available);

    let before = state.chat_changes;
    let reactor = UserId::random();
    state.apply_ready_delta_start();
    for ev in [
        SequencedEvent {
            cursor: ChatCursor::new(11),
            event: ChatEvent::Edited {
                message_id: MessageId::new(6).unwrap(),
                content: "fixed".into(),
                edited_at: UnixMs(111),
            },
        },
        SequencedEvent {
            cursor: ChatCursor::new(12),
            event: ChatEvent::ReactionSet {
                message_id: MessageId::new(6).unwrap(),
                user_id: reactor.clone(),
                emoji: "👍".into(),
                active: true,
            },
        },
        SequencedEvent {
            cursor: ChatCursor::new(13),
            event: ChatEvent::Deleted {
                message_id: MessageId::new(7).unwrap(),
            },
        },
    ] {
        state.apply_chat_event(&ev);
    }
    assert_eq!(state.cursor, 13);
    assert_eq!(state.chat_changes, before + 3);
    let ids: Vec<i64> = state.chat.keys().map(|id| id.get()).collect();
    assert_eq!(ids, [5, 6, 8]);
    let m6 = &state.chat[&MessageId::new(6).unwrap()];
    assert_eq!(m6.content, "fixed");
    assert_eq!(m6.reactions[0].emoji, "👍");
    assert_eq!(m6.reactions[0].users, vec![reactor]);
}

#[test]
fn sync_cursor_drops_when_deletions_empty_tail_with_older_available() {
    let mut state = LobbyState {
        lobby: Some(lobby_info()),
        ..LobbyState::default()
    };
    let page = MessagePage {
        messages: vec![message(10, "n10")],
        has_more: true,
        cursor: ChatCursor::new(10),
    };
    state.apply_ready_reset(&page);
    assert!(state.sync_cursor().is_some());

    state.apply_chat_event(&SequencedEvent {
        cursor: ChatCursor::new(11),
        event: ChatEvent::Deleted {
            message_id: MessageId::new(10).unwrap(),
        },
    });
    assert!(state.chat.is_empty());
    assert_eq!(state.older, Older::Available);
    assert!(
        state.sync_cursor().is_none(),
        "empty feed with older history must request a Snapshot on reconnect"
    );
}

#[test]
fn replay_over_older_applies_buffered_events_in_cursor_order() {
    let mut state = LobbyState::default();
    let m5 = message(5, "n5");
    state.merge_older(&MessagePage {
        messages: vec![m5.clone()],
        has_more: false,
        cursor: ChatCursor::new(3),
    });
    // Out-of-order insertion (cursor 5 then duplicate cursor 4) still replays 4 then 5.
    let mut buffered = BTreeMap::new();
    buffered.insert(
        5,
        ChatEvent::Edited {
            message_id: m5.id,
            content: "v3".into(),
            edited_at: UnixMs(500),
        },
    );
    buffered.insert(
        4,
        ChatEvent::Edited {
            message_id: m5.id,
            content: "v2".into(),
            edited_at: UnixMs(400),
        },
    );
    let ids = HashSet::from([m5.id]);
    state.replay_over_older(&buffered, 3, &ids);
    assert_eq!(state.chat[&m5.id].content, "v3");
}

#[test]
fn from_cache_refreshes_author_names_and_deactivated_flag() {
    let alice = UserId::random();
    let gone = UserId::random();
    let mut messages = BTreeMap::new();
    let m1 = message_by(1, alice.clone(), "old-alice", "n1");
    let m2 = message_by(2, gone.clone(), "departed", "n2");
    messages.insert(m1.id, Arc::new(m1.clone()));
    messages.insert(m2.id, Arc::new(m2.clone()));

    let state = LobbyState::from_cache(LoadedLobbyCache {
        info: lobby_info(),
        me: alice.clone(),
        members: vec![Member {
            id: alice,
            username: "new-alice".parse().unwrap(),
            avatar: None,
            created_at: UnixMs(1),
            presence: Presence::Offline,
            voice: None,
        }],
        emotes: vec![],
        cursor: 2,
        has_older: false,
        messages,
    });

    assert_eq!(state.chat[&m1.id].author.username, "new-alice");
    assert!(!state.chat[&m1.id].author.deactivated);
    assert!(state.chat[&m2.id].author.deactivated);
}

#[test]
fn capabilities_enforce_the_strict_dependency_ladder() {
    let s = |xs: &[&str]| xs.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();

    assert_eq!(Capabilities::from_advertised(&[]), Capabilities::default());
    // `screen_share` and `ink` cannot be enabled without `voice`.
    assert_eq!(
        Capabilities::from_advertised(&s(&["screen_share", "ink"])),
        Capabilities::default()
    );
    // `ink` cannot be enabled without `screen_share`.
    assert_eq!(
        Capabilities::from_advertised(&s(&["voice", "ink"])),
        Capabilities {
            voice: true,
            ..Capabilities::default()
        }
    );
    // Independent axes (`emotes_7tv`, `push`) work without `voice`.
    assert_eq!(
        Capabilities::from_advertised(&s(&["emotes_7tv", "push"])),
        Capabilities {
            emotes_7tv: true,
            push: true,
            ..Capabilities::default()
        }
    );
    // Full ladder enables all three.
    assert_eq!(
        Capabilities::from_advertised(&s(&["emotes_7tv", "ink", "push", "screen_share", "voice"])),
        Capabilities {
            emotes_7tv: true,
            push: true,
            voice: true,
            screen_share: true,
            ink: true,
        }
    );
}
