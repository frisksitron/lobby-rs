//! `Db::open`'s state table, session rotation, unified event cursor sync, pruning, and search.

use super::messages::SyncMode;
use lobby_protocol::{ChatEvent, Email, MessageId, SyncCursor, UnixMs, Username};
use redb::{Database, TableDefinition};

use super::{
    Db, DbOpenError,
    messages::{self, Inserted},
    sessions::{self, NewPair, Refreshed},
    users,
};

const DAY_MS: i64 = 24 * 3600 * 1000;

#[test]
fn open_state_table() {
    let dir = tempfile::tempdir().unwrap();

    let fresh = dir.path().join("new/lobby.redb");
    let db = Db::open(&fresh).unwrap();
    let id = db.instance_id().unwrap();
    assert!(db.ping());
    // A second concurrent open on the same file is refused as locked.
    assert!(matches!(Db::open(&fresh), Err(DbOpenError::Locked { .. })));
    drop(db);

    let reopened = Db::open(&fresh).unwrap();
    assert_eq!(reopened.instance_id().unwrap(), id);
    assert!(reopened.ping());
    drop(reopened);

    // An empty 0-byte file is initialized as fresh.
    let empty = dir.path().join("empty.redb");
    std::fs::write(&empty, b"").unwrap();
    drop(Db::open(&empty).unwrap());

    // A foreign redb file (missing our app_id) is refused without modifying a byte.
    let foreign = dir.path().join("foreign.redb");
    {
        let other = Database::create(&foreign).unwrap();
        let tx = other.begin_write().unwrap();
        const OTHER: TableDefinition<&str, &str> = TableDefinition::new("other_app");
        {
            let mut t = tx.open_table(OTHER).unwrap();
            t.insert("k", "v").unwrap();
        }
        tx.commit().unwrap();
    }
    let before = std::fs::read(&foreign).unwrap();
    let err = Db::open(&foreign).err().expect("refused");
    assert!(matches!(err, DbOpenError::Foreign { .. }), "{err}");
    assert!(
        err.to_string().contains("was not created by lobby-server"),
        "{err}"
    );
    assert_eq!(std::fs::read(&foreign).unwrap(), before, "not modified");

    // Arbitrary junk bytes are also refused without modifying them.
    let junk = dir.path().join("junk.redb");
    let junk_bytes = b"definitely not a database, just some bytes in a file";
    std::fs::write(&junk, junk_bytes).unwrap();
    assert!(matches!(Db::open(&junk), Err(DbOpenError::Foreign { .. })));
    assert_eq!(std::fs::read(&junk).unwrap(), junk_bytes, "not modified");
}

fn pair<'a>(access: &'a [u8; 32], refresh: &'a [u8; 32], now: UnixMs) -> NewPair<'a> {
    NewPair {
        access_hash: access,
        access_expires_at: UnixMs(now.0 + 15 * 60_000),
        refresh_hash: refresh,
        refresh_expires_at: UnixMs(now.0 + 30 * DAY_MS),
    }
}

/// Two refreshes with the same token, one after the other: the first rotates, and the second,
/// whose answer was never used, is reissued. A request that carried the old access token between
/// them does not count as a use of the new pair.
#[test]
fn two_refreshes_with_one_token_rotate_once_and_reissue_once() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("lobby.redb")).unwrap();
    let t0 = UnixMs(DAY_MS);
    let alice = {
        let tx = db.write().unwrap();
        let u = users::insert(
            &tx,
            &Username::parse("alice").unwrap(),
            &Email::parse("alice@example.com").unwrap(),
            t0,
        )
        .unwrap();
        tx.commit().unwrap();
        u
    };
    let (a0, r0) = ([1u8; 32], [2u8; 32]);
    {
        let tx = db.write().unwrap();
        sessions::create(&tx, &alice.id, &pair(&a0, &r0, t0), t0).unwrap();
        tx.commit().unwrap();
    }
    let (x, y) = (([3u8; 32], [4u8; 32]), ([5u8; 32], [6u8; 32]));
    let first = {
        let tx = db.write().unwrap();
        let r = sessions::refresh(&tx, &r0, &pair(&x.0, &x.1, t0), t0).unwrap();
        tx.commit().unwrap();
        r
    };
    {
        let tx = db.write().unwrap();
        sessions::mark_used(&tx, &a0, t0).unwrap();
        tx.commit().unwrap();
    }
    let second = {
        let tx = db.write().unwrap();
        let r = sessions::refresh(&tx, &r0, &pair(&y.0, &y.1, t0), t0).unwrap();
        tx.commit().unwrap();
        r
    };
    assert!(matches!(first, Refreshed::Rotated { .. }));
    assert!(matches!(second, Refreshed::Reissued { .. }));
}

#[test]
fn sync_cursor_scrubs_edited_and_deleted_events_and_falls_back_on_corrupt_or_pruned() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("lobby.redb")).unwrap();
    let instance = db.instance_id().unwrap();
    let t0 = UnixMs(1_000_000);
    let alice = {
        let tx = db.write().unwrap();
        let u = users::insert(
            &tx,
            &Username::parse("alice").unwrap(),
            &Email::parse("alice@example.com").unwrap(),
            t0,
        )
        .unwrap();
        tx.commit().unwrap();
        u
    };

    // Send 3 messages (with #3 replying to #1), edit #2, react to #3, delete #1.
    let mut seqs = Vec::new();
    for i in 1..=3 {
        let reply_to = (i == 3).then(|| seqs[0]);
        let tx = db.write().unwrap();
        let Inserted::New(stored) = messages::insert(
            &tx,
            &alice.id,
            &format!("secret {i}"),
            &format!("nonce-000000000000-{i}"),
            &[],
            reply_to,
            UnixMs(t0.0 + i * 1000),
        )
        .unwrap() else {
            panic!("expected New");
        };
        tx.commit().unwrap();
        seqs.push(stored.message.id);
    }
    let after_sends = messages::current_cursor(&db).unwrap();
    assert_eq!(after_sends, 3);

    {
        let tx = db.write().unwrap();
        messages::edit(&tx, &alice.id, seqs[1], "edited 2", UnixMs(t0.0 + 4000))
            .unwrap()
            .unwrap();
        messages::set_reaction(&tx, &alice.id, seqs[2], "👍", true)
            .unwrap()
            .unwrap();
        messages::delete(&tx, &alice.id, seqs[0], UnixMs(t0.0 + 6000))
            .unwrap()
            .unwrap();
        tx.commit().unwrap();
    }
    assert_eq!(messages::current_cursor(&db).unwrap(), 6);

    // Client at cursor 0: Delta must carry NO deleted text ("secret 1") and NO pre-edit text
    // ("secret 2").
    let from_zero = messages::ready_sync(
        &db,
        Some(&SyncCursor {
            instance_id: instance.clone(),
            cursor: 0,
        }),
    )
    .unwrap();
    assert_eq!(from_zero.cursor, 6);
    let SyncMode::Delta { events } = from_zero.sync else {
        panic!("expected Delta from cursor 0");
    };
    let wire = serde_json::to_string(&events).unwrap();
    assert!(!wire.contains("secret 1"), "deleted text leaked: {wire}");
    assert!(!wire.contains("secret 2"), "pre-edit text leaked: {wire}");

    // Client at cursor 3 gets exact 3-event delta (Edit, Reaction, Delete).
    let delta = messages::ready_sync(
        &db,
        Some(&SyncCursor {
            instance_id: instance.clone(),
            cursor: 3,
        }),
    )
    .unwrap();
    assert_eq!(delta.cursor, 6);
    let SyncMode::Delta { events } = delta.sync else {
        panic!("expected Delta");
    };
    assert_eq!(events.len(), 3);
    assert!(matches!(
        &events[0].event,
        ChatEvent::Edited { message_id, content, .. } if *message_id == seqs[1] && content == "edited 2"
    ));
    assert!(matches!(
        &events[1].event,
        ChatEvent::ReactionSet { message_id, emoji, active: true, .. } if *message_id == seqs[2] && emoji == "👍"
    ));
    assert!(matches!(
        &events[2].event,
        ChatEvent::Deleted { message_id } if *message_id == seqs[0]
    ));

    // Undecodable row in chat_events must fall back to Reset instead of failing READY.
    {
        let tx = db.write().unwrap();
        let mut events_t = super::schema::CHAT_EVENTS.open_write(&tx).unwrap();
        events_t.insert(4u64, b"not-valid-cbor".as_slice()).unwrap();
        drop(events_t);
        tx.commit().unwrap();
    }
    let fallback = messages::ready_sync(
        &db,
        Some(&SyncCursor {
            instance_id: instance.clone(),
            cursor: 3,
        }),
    )
    .unwrap();
    assert_eq!(fallback.cursor, 6);
    assert_eq!(
        fallback.sync,
        SyncMode::Reset,
        "expected Reset fallback on corrupt chat_events row"
    );
    let page = messages::page(&db, messages::Page::Latest, 50).unwrap();
    assert_eq!(page.cursor.get(), 6);
    let ids: Vec<MessageId> = page.messages.iter().map(|m| m.id).collect();
    assert_eq!(ids, vec![seqs[1], seqs[2]]);
    assert_eq!(page.messages[0].content, "edited 2");
    assert_eq!(page.messages[1].reactions.len(), 1);
}

#[test]
fn empty_uninitialized_redb_recovers_while_foreign_redb_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let crashed = dir.path().join("crashed.redb");
    // Simulate a crash between Database::create and init_fresh: valid redb file with zero tables.
    drop(Database::create(&crashed).unwrap());
    let db = Db::open(&crashed).expect("empty redb recovers");
    assert!(db.ping());
    drop(db);

    // A valid redb file containing another app's table must be refused as Foreign.
    let other = dir.path().join("other.redb");
    {
        let d = Database::create(&other).unwrap();
        let tx = d.begin_write().unwrap();
        let def: TableDefinition<&str, &str> = TableDefinition::new("not_lobby");
        {
            let mut t = tx.open_table(def).unwrap();
            t.insert("k", "v").unwrap();
        }
        tx.commit().unwrap();
    }
    assert!(matches!(Db::open(&other), Err(DbOpenError::Foreign { .. })));
}

#[test]
fn uncleanly_closed_server_redb_repairs_on_db_open() {
    use std::sync::{Arc, Mutex};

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
                return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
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

    let bytes = Arc::new(Mutex::new(Vec::new()));
    let live = Database::builder()
        .create_with_backend(SnapshotBackend(Arc::clone(&bytes)))
        .unwrap();
    super::init_fresh(&live, false).unwrap();
    let expected_instance = {
        use redb::ReadableDatabase as _;
        let tx = live.begin_read().unwrap();
        super::schema::LOBBY_SETTINGS
            .get_read(&tx, super::schema::SETTINGS_KEY)
            .unwrap()
            .unwrap()
            .instance_id
    };
    // Snapshot raw bytes while `live` is still open (simulating SIGKILL / OOM without Drop).
    let raw = bytes.lock().unwrap().clone();
    drop(live);

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lobby.redb");
    std::fs::write(&path, &raw).unwrap();
    assert!(
        matches!(
            redb::ReadOnlyDatabase::open(&path),
            Err(redb::DatabaseError::RepairAborted)
        ),
        "snapshot must actually exercise the RepairAborted path"
    );

    let reopened = Db::open(&path).expect("Db::open must repair an uncleanly closed file");
    assert!(reopened.ping());
    assert_eq!(reopened.instance_id().unwrap(), expected_instance);
}

#[test]
fn ready_sync_falls_back_to_snapshot_when_delta_exceeds_byte_cap() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("lobby.redb")).unwrap();
    let instance = db.instance_id().unwrap();
    let t0 = UnixMs(1_700_000_000_000);
    let alice = {
        let tx = db.write().unwrap();
        let u = users::insert(
            &tx,
            &"alice".parse().unwrap(),
            &"alice@example.com".parse().unwrap(),
            t0,
        )
        .unwrap();
        tx.commit().unwrap();
        u
    };
    // Insert a few messages, then write oversized CBOR payloads into chat_events so total raw
    // bytes exceed READY_DELTA_MAX_BYTES while cursor distance stays within SYNC_DELTA_MAX.
    {
        let tx = db.write().unwrap();
        messages::insert(&tx, &alice.id, "hi", "nonce-byte-cap-001", &[], None, t0).unwrap();
        let big = "x".repeat(256 * 1024);
        let mut events_t = super::schema::CHAT_EVENTS.open_write(&tx).unwrap();
        for c in 2u64..=20 {
            let ev = ChatEvent::Edited {
                message_id: MessageId::new(1).unwrap(),
                content: big.clone(),
                edited_at: UnixMs(t0.0 + c as i64),
            };
            super::schema::CHAT_EVENTS
                .insert_in(&mut events_t, c, &ev)
                .unwrap();
        }
        drop(events_t);
        let mut meta = tx.open_table(super::schema::META).unwrap();
        meta.insert(
            super::schema::META_NEXT_CURSOR,
            20u64.to_le_bytes().as_slice(),
        )
        .unwrap();
        drop(meta);
        tx.commit().unwrap();
    }

    let sync = messages::ready_sync(
        &db,
        Some(&SyncCursor {
            instance_id: instance,
            cursor: 0,
        }),
    )
    .unwrap();
    assert_eq!(
        sync.sync,
        SyncMode::Reset,
        "oversized Delta must fall back to Reset"
    );
}
