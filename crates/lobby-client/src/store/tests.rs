use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

use lobby_protocol::{
    AuthorRef, LobbyInfo, Member, Message, MessageId, MessagePage, PROTOCOL_VERSION, Presence,
    Reaction, UnixMs, UserId,
};

use super::{
    schema::{
        APP_STATE, CACHE_SCHEMA_VERSION, CACHED_MESSAGES, CACHED_TAIL_MAX, KEY_PERSISTED, META,
        META_CACHE_SCHEMA_VERSION,
    },
    *,
};
use crate::{
    HttpPolicy, IssueKind, LobbyOrigin, SavedWindow, Source, Upserted, connection::ReadySnapshot,
};

fn origin(s: &str) -> LobbyOrigin {
    LobbyOrigin::parse(s, HttpPolicy::LoopbackOnly).unwrap()
}

fn info(name: &str, instance: &str) -> LobbyInfo {
    LobbyInfo {
        instance_id: instance.parse().unwrap(),
        name: name.into(),
        icon: Some("blb_0123456789abcdef01234567".parse().unwrap()),
        upload_max_bytes: 10 * 1024 * 1024,
        magic_code_sends: 3,
        join_requests_enabled: true,
        set_up: true,
        owner: None,
        protocol_version: PROTOCOL_VERSION,
        server_version: "0.2.6".into(),
        capabilities: Vec::new(),
    }
}

fn msg(id: i64, author: &UserId, content: &str) -> Message {
    Message {
        id: MessageId::new(id).unwrap(),
        author: AuthorRef {
            id: author.clone(),
            username: "alice".into(),
            avatar: None,
            deactivated: false,
        },
        content: content.into(),
        attachments: vec![],
        reply_to: None,
        reactions: vec![],
        nonce: format!("nonce-000000000000-{id}").parse().unwrap(),
        created_at: UnixMs(id * 1000),
        edited_at: None,
    }
}

fn ready_for(info: LobbyInfo, me: UserId, cursor: u64) -> ReadySnapshot {
    ReadySnapshot {
        conn_id: "1".parse().unwrap(),
        me: me.clone(),
        email: "alice@example.com".parse().unwrap(),
        lobby: info,
        members: vec![Member {
            id: me,
            username: "alice".parse().unwrap(),
            avatar: None,
            created_at: UnixMs(1),
            presence: Presence::Online,
            voice: None,
        }],
        access_requests: vec![],
        emotes: vec![],
        cursor,
    }
}

const INST_A: &str = "lby_aaaaaaaaaaaaaaaaaaaaaaaa";
const INST_B: &str = "lby_bbbbbbbbbbbbbbbbbbbbbbbb";

#[test]
fn corrupt_redb_file_is_moved_aside_and_reported() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths {
        data_dir: dir.path().to_owned(),
    };
    let db_path = paths.store_file();
    fs::write(&db_path, b"not a valid redb file at all").unwrap();

    let opened = ClientStore::open(&paths);
    assert_eq!(opened.persisted, Persisted::default());
    let Some(problem @ PersistError::Corrupt { moved_to, .. }) = &opened.problem else {
        panic!("expected Corrupt, got {:?}", opened.problem);
    };
    let name = moved_to.file_name().unwrap().to_string_lossy();
    assert!(name.starts_with("lobby.redb.bad-"), "{name}");
    assert_eq!(fs::read(moved_to).unwrap(), b"not a valid redb file at all");
    let issue = problem.issue();
    assert_eq!(issue.kind, IssueKind::StateCorrupt);
    assert_eq!(issue.source(), Source::Device);
    assert!(db_path.exists(), "fresh database was created");
}

#[test]
fn legacy_state_json_imports_even_when_db_already_exists_and_renames_aside() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths {
        data_dir: dir.path().to_owned(),
    };
    // Simulate a crash right after creating lobby.redb before state.json was imported.
    drop(ClientStore::open(&paths));
    assert!(paths.store_file().exists());

    let one = origin("https://one.example");
    let mut legacy = Persisted::default();
    legacy.upsert(&one, &info("One", INST_A));
    legacy.last_active = Some(one.clone());
    legacy.unsent.insert(one.clone(), "draft text".into());
    legacy.seen.insert(one.clone(), MessageId::new(42).unwrap());
    legacy.node_sizes = BTreeMap::from([("side".into(), 280)]);
    legacy.nodes_away = BTreeSet::from(["side".into()]);
    legacy.window = Some(SavedWindow {
        x: 10,
        y: 20,
        width: 900,
        height: 600,
        maximized: true,
        display: Some("disp-1".into()),
    });
    fs::write(
        paths.state_file(),
        serde_json::to_vec_pretty(&legacy).unwrap(),
    )
    .unwrap();

    let opened = ClientStore::open(&paths);
    assert!(opened.problem.is_none(), "{:?}", opened.problem);
    assert_eq!(opened.persisted, legacy);
    assert!(!paths.state_file().exists(), "state.json was moved aside");
    assert!(dir.path().join("state.json.migrated").exists());
    drop(opened);

    let reopened = ClientStore::open(&paths);
    assert!(reopened.problem.is_none());
    assert_eq!(reopened.persisted, legacy);

    // Even if `state.json` reappears (e.g. rename failed once), META_LEGACY_IMPORTED prevents
    // overwriting newer device state on the next start.
    reopened.store.set_unsent(&one, "newer draft").unwrap();
    drop(reopened);
    fs::write(
        paths.state_file(),
        serde_json::to_vec_pretty(&legacy).unwrap(),
    )
    .unwrap();
    let reopened2 = ClientStore::open(&paths);
    assert!(reopened2.problem.is_none());
    assert_eq!(reopened2.persisted.unsent[&one], "newer draft");
}

#[test]
fn lobby_cache_persists_tail_saves_changes_prepends_older_and_resets_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths {
        data_dir: dir.path().to_owned(),
    };
    let one = origin("https://one.example");
    let info_a = info("One", INST_A);
    let me: UserId = "usr_0123456789abcdef01234567".parse().unwrap();

    {
        let opened = ClientStore::open(&paths);
        let store = opened.store;
        assert_eq!(store.upsert_lobby(&one, &info_a).unwrap(), Upserted::Added);

        // Delta before any base snapshot is a no-op (never invents a `has_older = false` row).
        let empty_delta = ready_for(info_a.clone(), me.clone(), 5);
        store
            .apply_ready_delta(&one, &empty_delta, &[], &[])
            .unwrap();
        assert!(store.load_lobby_cache(&one).unwrap().is_none());

        // Initial READY Snapshot with messages 2 and 3.
        let page = MessagePage {
            messages: vec![msg(2, &me, "two"), msg(3, &me, "three")],
            has_more: true,
            cursor: lobby_protocol::ChatCursor::new(10),
        };
        let ready = ready_for(info_a.clone(), me.clone(), 10);
        store.apply_ready_snapshot(&one, &ready, &page).unwrap();

        // Folded edit, reaction, and new message persist atomically.
        let mut edited = msg(2, &me, "two edited");
        edited.edited_at = Some(UnixMs(9999));
        let mut reacted = msg(3, &me, "three");
        reacted.reactions.push(Reaction {
            emoji: "👍".into(),
            users: vec![me.clone()],
        });
        let four = msg(4, &me, "four");
        store
            .save_chat_changes(
                &one,
                &info_a.instance_id,
                13,
                &[&edited, &reacted, &four],
                &[],
            )
            .unwrap();

        // Prepend older page (message 1, no more older).
        let one_msg = msg(1, &me, "one");
        store
            .prepend_older_page(
                &one,
                &info_a.instance_id,
                MessageId::new(2).unwrap(),
                &[&one_msg],
                false,
            )
            .unwrap();
    }

    // Reopen across restart: everything is immediately readable without the network.
    let opened = ClientStore::open(&paths);
    let store = opened.store;
    let cached = store.load_lobby_cache(&one).unwrap().expect("cached");
    assert_eq!(cached.cursor, 13);
    assert_eq!(
        cached.messages.keys().next().copied(),
        Some(MessageId::new(1).unwrap())
    );
    assert!(!cached.has_older);
    assert_eq!(cached.members[0].presence, Presence::Offline);
    let contents: Vec<&str> = cached
        .messages
        .values()
        .map(|m| m.content.as_str())
        .collect();
    assert_eq!(contents, vec!["one", "two edited", "three", "four"]);
    assert_eq!(
        cached.messages[&MessageId::new(3).unwrap()].reactions[0].emoji,
        "👍"
    );

    // A Lobby reset (`instance_id` changes) drops the stale cache cleanly.
    let info_b = info("One", INST_B);
    assert_eq!(store.upsert_lobby(&one, &info_b).unwrap(), Upserted::Reset);
    assert!(store.load_lobby_cache(&one).unwrap().is_none());
}

#[test]
fn cache_schema_bump_and_corrupt_cache_row_preserve_lobbies_and_settings() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths {
        data_dir: dir.path().to_owned(),
    };
    let one = origin("https://one.example");
    let info_a = info("One", INST_A);
    let me: UserId = "usr_0123456789abcdef01234567".parse().unwrap();

    {
        let store = ClientStore::open(&paths).store;
        store.upsert_lobby(&one, &info_a).unwrap();
        store.set_unsent(&one, "keep this draft").unwrap();
        let page = MessagePage {
            messages: vec![msg(1, &me, "hi")],
            has_more: false,
            cursor: lobby_protocol::ChatCursor::new(1),
        };
        let ready = ready_for(info_a.clone(), me.clone(), 1);
        store.apply_ready_snapshot(&one, &ready, &page).unwrap();

        // Corrupt a single cached message row: loading the cache clears only the cache.
        let tx = store.db.begin_write().unwrap();
        {
            let mut msgs = CACHED_MESSAGES.open_write(&tx).unwrap();
            msgs.insert((one.as_str(), INST_A, 1i64), b"bad-cbor".as_slice())
                .unwrap();
        }
        tx.commit().unwrap();
        assert!(store.load_lobby_cache(&one).unwrap().is_none());
        let persisted = store.load_persisted().unwrap();
        assert_eq!(persisted.lobbies.len(), 1);
        assert_eq!(persisted.unsent[&one], "keep this draft");

        // Re-populate cache, then bump cache_schema_version to simulate a future upgrade.
        store.apply_ready_snapshot(&one, &ready, &page).unwrap();
        let tx = store.db.begin_write().unwrap();
        {
            let mut meta = tx.open_table(META).unwrap();
            meta.insert(
                META_CACHE_SCHEMA_VERSION,
                (CACHE_SCHEMA_VERSION + 1).to_le_bytes().as_slice(),
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }

    let reopened = ClientStore::open(&paths);
    assert!(
        reopened.problem.is_none(),
        "cache version bump is not user-visible corruption"
    );
    assert_eq!(reopened.persisted.lobbies.len(), 1);
    assert_eq!(reopened.persisted.unsent[&one], "keep this draft");
    assert!(reopened.store.load_lobby_cache(&one).unwrap().is_none());
}

#[test]
fn cached_tail_stays_bounded_and_sets_has_older() {
    let store = ClientStore::in_memory();
    let one = origin("https://one.example");
    let info_a = info("One", INST_A);
    let me: UserId = "usr_0123456789abcdef01234567".parse().unwrap();
    store.upsert_lobby(&one, &info_a).unwrap();

    let total = (CACHED_TAIL_MAX + 25) as i64;
    let all: Vec<Message> = (1..=total)
        .map(|i| msg(i, &me, &format!("m {i}")))
        .collect();
    let page = MessagePage {
        messages: all,
        has_more: false,
        cursor: lobby_protocol::ChatCursor::new(total as u64),
    };
    let ready = ready_for(info_a.clone(), me.clone(), total as u64);
    store.apply_ready_snapshot(&one, &ready, &page).unwrap();

    let cached = store.load_lobby_cache(&one).unwrap().expect("cached");
    assert_eq!(cached.messages.len(), CACHED_TAIL_MAX);
    assert!(cached.has_older, "trimmed tail marks has_older = true");
    assert_eq!(
        *cached.messages.keys().next().unwrap(),
        MessageId::new(26).unwrap()
    );
    assert_eq!(
        *cached.messages.keys().next_back().unwrap(),
        MessageId::new(total).unwrap()
    );

    // Delete one message inside the tail (dropping count to CACHED_TAIL_MAX - 1), then edit a
    // message older than the tail (#10): #10 must NOT be inserted as an island leaving a hole.
    let old_edited = msg(10, &me, "old edit");
    store
        .save_chat_changes(
            &one,
            &info_a.instance_id,
            (total + 1) as u64,
            &[&old_edited],
            &[MessageId::new(100).unwrap()],
        )
        .unwrap();
    let after = store.load_lobby_cache(&one).unwrap().expect("cached");
    assert!(!after.messages.contains_key(&MessageId::new(10).unwrap()));
    assert!(!after.messages.contains_key(&MessageId::new(100).unwrap()));
    assert_eq!(
        *after.messages.keys().next().unwrap(),
        MessageId::new(26).unwrap(),
        "tail stays contiguous without an older island"
    );

    // Prepending a non-adjacent older page (user scrolled well past the cached tail, e.g.
    // before #15) while the tail is below the cap must not insert an island or clear `has_older`.
    let far_older: Vec<Message> = (1..=14).map(|i| msg(i, &me, &format!("old {i}"))).collect();
    let far_refs: Vec<&Message> = far_older.iter().collect();
    store
        .prepend_older_page(
            &one,
            &info_a.instance_id,
            MessageId::new(15).unwrap(),
            &far_refs,
            false,
        )
        .unwrap();
    let after_prepend = store.load_lobby_cache(&one).unwrap().expect("cached");
    assert!(
        after_prepend.has_older,
        "non-adjacent page must not clear has_older"
    );
    assert_eq!(
        *after_prepend.messages.keys().next().unwrap(),
        MessageId::new(26).unwrap(),
        "non-adjacent older page must not create an island in the cached tail"
    );
    assert!(
        !after_prepend
            .messages
            .contains_key(&MessageId::new(14).unwrap())
    );
}

#[test]
fn non_durable_cache_writes_are_promoted_and_unclean_snapshot_recovers_on_open() {
    #[derive(Debug, Clone)]
    struct SnapshotBackend(Arc<Mutex<Vec<u8>>>);

    impl redb::StorageBackend for SnapshotBackend {
        fn len(&self) -> Result<u64, redb::BackendError> {
            Ok(self.0.lock().unwrap().len() as u64)
        }

        fn read(&self, offset: u64, out: &mut [u8]) -> Result<(), redb::BackendError> {
            let buf = self.0.lock().unwrap();
            let start = offset as usize;
            let end = start + out.len();
            if end > buf.len() {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
            }
            out.copy_from_slice(&buf[start..end]);
            Ok(())
        }

        fn set_len(&self, len: u64) -> Result<(), redb::BackendError> {
            self.0.lock().unwrap().resize(len as usize, 0);
            Ok(())
        }

        fn sync_data(&self) -> Result<(), redb::BackendError> {
            Ok(())
        }

        fn write(&self, offset: u64, data: &[u8]) -> Result<(), redb::BackendError> {
            let mut buf = self.0.lock().unwrap();
            let start = offset as usize;
            let end = start + data.len();
            if end > buf.len() {
                buf.resize(end, 0);
            }
            buf[start..end].copy_from_slice(data);
            Ok(())
        }
    }

    let reopen_via_open_at = |raw: &[u8]| -> OpenedStore {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths {
            data_dir: dir.path().to_owned(),
        };
        fs::write(paths.store_file(), raw).unwrap();
        ClientStore::open(&paths)
    };

    let bytes = Arc::new(Mutex::new(Vec::new()));
    let db = Database::builder()
        .create_with_backend(SnapshotBackend(Arc::clone(&bytes)))
        .unwrap();
    init_fresh(&db).unwrap();
    let store = ClientStore::from_db(db, None);
    let one = origin("https://one.example");
    let info_a = info("One", INST_A);
    let me: UserId = "usr_0123456789abcdef01234567".parse().unwrap();
    store.upsert_lobby(&one, &info_a).unwrap();

    // Commit a READY snapshot with Durability::None: a crash-snapshot before sync_durable() must
    // still open cleanly via ClientStore::open (repairing the unclean file instead of failing
    // with RepairAborted) and must not yet contain the non-durable cache commit.
    let page = MessagePage {
        messages: vec![msg(77, &me, "cached hello")],
        has_more: false,
        cursor: lobby_protocol::ChatCursor::new(77),
    };
    let ready = ready_for(info_a.clone(), me.clone(), 77);
    store.apply_ready_snapshot(&one, &ready, &page).unwrap();

    let before = bytes.lock().unwrap().clone();
    let opened_before = reopen_via_open_at(&before);
    assert!(
        opened_before.problem.is_none(),
        "unclean redb file must repair on open, got {:?}",
        opened_before.problem
    );
    assert_eq!(opened_before.persisted.lobbies.len(), 1);
    assert!(
        opened_before
            .store
            .load_lobby_cache(&one)
            .unwrap()
            .is_none()
    );

    // Promote via sync_durable() while keeping `store` alive (simulating OS logoff process::exit):
    // reopening the unclean snapshot via ClientStore::open must repair it and keep the cache.
    store.sync_durable().unwrap();
    let after = bytes.lock().unwrap().clone();
    let opened_after = reopen_via_open_at(&after);
    assert!(
        opened_after.problem.is_none(),
        "unclean redb file after sync_durable must repair on open, got {:?}",
        opened_after.problem
    );
    let cached = opened_after
        .store
        .load_lobby_cache(&one)
        .unwrap()
        .expect("cache promoted durably");
    assert_eq!(cached.cursor, 77);
    assert!(cached.messages.contains_key(&MessageId::new(77).unwrap()));
    drop(store);
}

#[test]
fn stale_device_generation_cannot_overwrite_newer_save_or_sign_out_clear() {
    let store = ClientStore::in_memory();
    let one = origin("https://one.example");
    let info_a = info("One", INST_A);

    let g1 = store.next_device_gen();
    let mut stale = Persisted::default();
    stale.upsert(&one, &info_a);
    stale.unsent.insert(one.clone(), "stale draft".into());

    let g2 = store.next_device_gen();
    let mut newer = Persisted::default();
    newer.upsert(&one, &info_a);
    newer.unsent.insert(one.clone(), "quit draft".into());

    // Quit flush (g2) commits first; stale background task (g1) arrives later and is ignored.
    store.save_persisted(g2, &newer, &[]).unwrap();
    store.save_persisted(g1, &stale, &[]).unwrap();
    assert_eq!(store.load_persisted().unwrap().unsent[&one], "quit draft");

    // Sign out clears account data and bumps the generation guard so an older save is rejected.
    let g3 = store.next_device_gen();
    store.clear_account_data(&one).unwrap();
    store.save_persisted(g3, &newer, &[]).unwrap();
    assert!(!store.load_persisted().unwrap().unsent.contains_key(&one));
}

#[test]
fn corrupt_app_state_cbor_moves_store_aside_and_recreates_fresh() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths {
        data_dir: dir.path().to_owned(),
    };
    {
        let store = ClientStore::open(&paths).store;
        let tx = store.db.begin_write().unwrap();
        {
            let mut app = tx.open_table(APP_STATE).unwrap();
            app.insert(KEY_PERSISTED, b"not-valid-cbor".as_slice())
                .unwrap();
        }
        tx.commit().unwrap();
    }

    let reopened = ClientStore::open(&paths);
    assert!(matches!(
        reopened.problem,
        Some(PersistError::Corrupt { .. })
    ));
    assert_eq!(reopened.persisted, Persisted::default());
    // The recreated store is immediately writable.
    let one = origin("https://one.example");
    assert_eq!(
        reopened
            .store
            .upsert_lobby(&one, &info("One", INST_A))
            .unwrap(),
        Upserted::Added
    );
}

#[test]
fn emptying_cached_tail_while_has_older_clears_cache_instead_of_stranding() {
    let store = ClientStore::in_memory();
    let one = origin("https://one.example");
    let info_a = info("One", INST_A);
    let me: UserId = "usr_0123456789abcdef01234567".parse().unwrap();
    store.upsert_lobby(&one, &info_a).unwrap();

    let page = MessagePage {
        messages: vec![msg(10, &me, "ten")],
        has_more: true,
        cursor: lobby_protocol::ChatCursor::new(10),
    };
    let ready = ready_for(info_a.clone(), me.clone(), 10);
    store.apply_ready_snapshot(&one, &ready, &page).unwrap();

    // Deleting the sole cached message while has_older=true drops the cache row so the next
    // reconnect requests a fresh Snapshot instead of stranding on an empty feed.
    store
        .save_chat_changes(
            &one,
            &info_a.instance_id,
            11,
            &[],
            &[MessageId::new(10).unwrap()],
        )
        .unwrap();
    assert!(store.load_lobby_cache(&one).unwrap().is_none());
}

/// Regression guard: committed CBOR shape snapshot of cached entities (`CachedLobbyRow` carrying
/// `LobbyInfo`, `Member`, `Emote`, plus `Message`). Any field rename or structural drift breaks
/// this test so `CACHE_SCHEMA_VERSION` is bumped rather than silently breaking existing caches.
#[test]
fn cached_entity_cbor_shape_snapshot() {
    use super::codec::{decode, encode};
    use super::schema::CachedLobbyRow;
    use lobby_protocol::{Attachment, Emote, Preview, ReplyRef};

    let me: UserId = "usr_0123456789abcdef01234567".parse().unwrap();
    let blob: lobby_protocol::BlobId = "blb_0123456789abcdef01234567".parse().unwrap();
    let row = CachedLobbyRow {
        info: info("Snapshot Lobby", INST_A),
        me: me.clone(),
        members: vec![Member {
            id: me.clone(),
            username: "alice".parse().unwrap(),
            avatar: Some(blob.clone()),
            created_at: UnixMs(1_700_000_000_000),
            presence: Presence::Offline,
            voice: None,
        }],
        emotes: vec![Emote {
            name: "KEKW".parse().unwrap(),
            seven_tv_id: "01F6N3E8B000083C5C6K2B5Y9X".parse().unwrap(),
            animated: true,
            width: 32,
            height: 32,
            added_by: me.clone(),
            created_at: UnixMs(1_700_000_000_001),
        }],
        cursor: 42,
        oldest_cached: Some(1),
        has_older: true,
    };
    let mut message = msg(1, &me, "hello :KEKW:");
    message.attachments.push(Attachment {
        id: blob.clone(),
        name: "pic.png".into(),
        mime_type: "image/png".into(),
        size: 1234,
        preview: Some(Preview {
            width: 4,
            height: 3,
        }),
    });
    message.reply_to = Some(Box::new(ReplyRef {
        id: MessageId::new(1).unwrap(),
        author: Some(AuthorRef {
            id: me.clone(),
            username: "alice".into(),
            avatar: Some(blob),
            deactivated: false,
        }),
        content: Some("earlier".into()),
        deleted: false,
    }));
    message.reactions.push(Reaction {
        emoji: "👍".into(),
        users: vec![me],
    });

    // Pin exact CBOR key sets for `CachedLobbyRow` and `Message` via round-tripped JSON values.
    let row_bytes = encode(&row).expect("encode row");
    let row_back: CachedLobbyRow = decode(&row_bytes).expect("decode row");
    assert_eq!(row_back, row);
    let row_val: serde_json::Value = decode(&row_bytes).expect("row as generic value");
    let row_keys: BTreeSet<&str> = row_val
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        row_keys,
        BTreeSet::from([
            "cursor",
            "emotes",
            "has_older",
            "info",
            "me",
            "members",
            "oldest_cached",
        ]),
        "bump CACHE_SCHEMA_VERSION in store/schema.rs when changing CachedLobbyRow"
    );

    let msg_bytes = encode(&message).expect("encode message");
    let msg_back: Message = decode(&msg_bytes).expect("decode message");
    assert_eq!(msg_back, message);
    let msg_val: serde_json::Value = decode(&msg_bytes).expect("message as generic value");
    let msg_keys: BTreeSet<&str> = msg_val
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        msg_keys,
        BTreeSet::from([
            "attachments",
            "author",
            "content",
            "createdAt",
            "id",
            "nonce",
            "reactions",
            "replyTo",
        ]),
        "bump CACHE_SCHEMA_VERSION in store/schema.rs when changing Message"
    );
}
