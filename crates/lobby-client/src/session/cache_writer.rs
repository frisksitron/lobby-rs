//! Serialized background writer for per-Lobby cache operations in [`super::Session`].
//!
//! Keeps all `redb` writes off the async `Session` driver loop while preserving strict FIFO
//! ordering (`READY` -> live `CHAT_EVENT` -> `LoadOlder` -> `ClearAccount`) and promoting
//! `Durability::None` cache commits cleanly on `Session::shutdown()`.

use std::sync::Arc;

use lobby_protocol::{Emote, LobbyInfo, LobbyInstanceId, Member, Message, MessageId, MessagePage};
use tokio::{runtime::Handle, sync::mpsc, task::JoinHandle};
use tracing::warn;

use crate::{ClientStore, LobbyOrigin, connection::ReadySnapshot};

pub(super) enum CacheOp {
    ReadySnapshot {
        ready: Box<ReadySnapshot>,
        page: MessagePage,
    },
    ReadyDelta {
        ready: Box<ReadySnapshot>,
        upserted: Vec<Arc<Message>>,
        deleted: Vec<MessageId>,
    },
    ChatChanges {
        instance_id: LobbyInstanceId,
        cursor: u64,
        upserted: Vec<Arc<Message>>,
        deleted: Vec<MessageId>,
    },
    PrependOlder {
        instance_id: LobbyInstanceId,
        before: MessageId,
        messages: Vec<Arc<Message>>,
        has_more: bool,
    },
    UpdateLobbyInfo(Box<LobbyInfo>),
    UpdateMembers {
        instance_id: LobbyInstanceId,
        members: Vec<Member>,
    },
    UpdateEmotes {
        instance_id: LobbyInstanceId,
        emotes: Vec<Emote>,
    },
    ClearCache,
    ClearAccount,
}

pub(super) struct CacheWriter {
    tx: mpsc::UnboundedSender<CacheOp>,
    task: JoinHandle<()>,
    store: ClientStore,
    rt: Handle,
}

impl CacheWriter {
    pub(super) fn start(rt: &Handle, store: ClientStore, origin: LobbyOrigin) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<CacheOp>();
        let worker_store = store.clone();
        let worker_rt = rt.clone();
        let task = rt.spawn(async move {
            while let Some(op) = rx.recv().await {
                let st = worker_store.clone();
                let orig = origin.clone();
                let _ = worker_rt
                    .spawn_blocking(move || apply_op(&st, &orig, op))
                    .await;
            }
        });
        Self {
            tx,
            task,
            store,
            rt: rt.clone(),
        }
    }

    pub(super) fn send(&self, op: CacheOp) {
        let _ = self.tx.send(op);
    }

    /// Drains all queued cache operations in order and, when `sync_durable` is true, promotes any
    /// pending `Durability::None` cache commits to disk.
    pub(super) async fn finish(self, sync_durable: bool) {
        drop(self.tx);
        let _ = self.task.await;
        if sync_durable {
            let store = self.store;
            let _ = self
                .rt
                .spawn_blocking(move || {
                    if let Err(e) = store.sync_durable() {
                        warn!(error = %e, "could not sync client cache on shutdown");
                    }
                })
                .await;
        }
    }
}

fn apply_op(store: &ClientStore, origin: &LobbyOrigin, op: CacheOp) {
    match op {
        CacheOp::ReadySnapshot { ready, page } => {
            if let Err(e) = store.apply_ready_snapshot(origin, &ready, &page) {
                warn!(error = %e, "could not persist READY snapshot; clearing cache");
                let _ = store.clear_lobby_cache(origin);
            }
        }
        CacheOp::ReadyDelta {
            ready,
            upserted,
            deleted,
        } => {
            let refs: Vec<&Message> = upserted.iter().map(Arc::as_ref).collect();
            if let Err(e) = store.apply_ready_delta(origin, &ready, &refs, &deleted) {
                warn!(error = %e, "could not persist READY delta; clearing cache");
                let _ = store.clear_lobby_cache(origin);
            }
        }
        CacheOp::ChatChanges {
            instance_id,
            cursor,
            upserted,
            deleted,
        } => {
            let refs: Vec<&Message> = upserted.iter().map(Arc::as_ref).collect();
            if let Err(e) = store.save_chat_changes(origin, &instance_id, cursor, &refs, &deleted) {
                warn!(error = %e, "could not persist live chat event; clearing cache");
                let _ = store.clear_lobby_cache(origin);
            }
        }
        CacheOp::PrependOlder {
            instance_id,
            before,
            messages,
            has_more,
        } => {
            let refs: Vec<&Message> = messages.iter().map(Arc::as_ref).collect();
            if let Err(e) = store.prepend_older_page(origin, &instance_id, before, &refs, has_more)
            {
                warn!(error = %e, "could not persist older history page; clearing cache");
                let _ = store.clear_lobby_cache(origin);
            }
        }
        CacheOp::UpdateLobbyInfo(info) => store.update_cached_lobby_info(origin, &info),
        CacheOp::UpdateMembers {
            instance_id,
            members,
        } => store.update_cached_members(origin, &instance_id, &members),
        CacheOp::UpdateEmotes {
            instance_id,
            emotes,
        } => store.update_cached_emotes(origin, &instance_id, &emotes),
        CacheOp::ClearCache => {
            let _ = store.clear_lobby_cache(origin);
        }
        CacheOp::ClearAccount => {
            let _ = store.clear_account_data(origin);
        }
    }
}
