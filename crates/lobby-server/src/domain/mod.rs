//! Every durable write. One dedicated writer thread owns write serialization on the `redb`
//! database and runs accepted writes one at a time, in acceptance order. Each checks and commits
//! in one `redb::WriteTransaction`, then notifies the live Lobby before the next write starts, so
//! commit order is broadcast order and every READY sees a write whole or not at all.
//!
//! A write is accepted when it joins the queue. From then on it finishes even if the request that
//! asked for it goes away; before that it has changed nothing. Shutdown stops admitting writes
//! ([`Domain::stop_admitting`]); the writer thread drains the queue and drops its handle cleanly.

mod account;
mod admission;
mod chat;
mod cleanup;
mod emotes;
mod error;
mod files;
mod members;
mod push;
mod sessions;

use std::{panic::AssertUnwindSafe, sync::Arc};

use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::task::TaskTracker;
use tracing::{debug, error};

#[cfg(feature = "test-support")]
pub use self::admission::MAX_PENDING_PER_SITE;
pub(crate) use self::{
    admission::{CodeRequest, Join, Verify},
    cleanup::Batch,
    error::WriteError,
    files::Staged,
    sessions::{Authenticated, Refreshed},
};
use crate::{
    blobs::BlobStore, config::Config, db::Db, limits::CodeSends, lobby::Lobby, mail::Mailer,
    push::Pusher,
};

/// What a write works with: the database handle and what it notifies after commit.
pub(crate) struct Writer {
    pub db: Db,
    pub lobby: Lobby,
    pub blobs: BlobStore,
    pub cfg: Arc<Config>,
    pub code_sends: Arc<CodeSends>,
    pub mailer: Mailer,
    pub pusher: Pusher,
}

/// Accepted writes in flight, anyone's, past which a write asked for without a session (a Magic
/// Code, a join, a Vouch check, a refresh) is refused with [`WriteError::Busy`].
pub const FRONT_DOOR_WRITES: usize = 64;

type Job = Box<dyn FnOnce(&mut Writer) + Send>;

struct Queued {
    job: Job,
    counted: bool,
}

/// Where a write comes from: a session or the server's own jobs, or the front door.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Door {
    Inside,
    Front,
}

#[derive(Clone)]
pub(crate) struct Domain {
    queue: watch::Sender<Option<mpsc::UnboundedSender<Queued>>>,
    tally: watch::Sender<usize>,
}

impl Domain {
    pub fn start(writer: Writer, tier: &TaskTracker) -> Domain {
        let (tx, rx) = mpsc::unbounded_channel();
        let tally = watch::Sender::new(0);
        let (done_tx, done_rx) = oneshot::channel();
        let thread_tally = tally.clone();
        let rt = tokio::runtime::Handle::current();
        std::thread::Builder::new()
            .name("lobby-db-writer".into())
            .spawn(move || {
                // `Mailer::send_code` and `BlobStore::discard` spawn follow-up tasks onto the
                // runtime's TaskTracker after a commit.
                let _enter = rt.enter();
                run(writer, rx, thread_tally);
                let _ = done_tx.send(());
            })
            .expect("spawn lobby-db-writer thread");
        // Tracked on the writes tier so shutdown waits until the writer thread drains and exits.
        tier.spawn(async move {
            let _ = done_rx.await;
        });
        Domain {
            queue: watch::Sender::new(Some(tx)),
            tally,
        }
    }

    /// Every later write is refused with [`WriteError::Unavailable`]. The accepted ones still run.
    pub fn stop_admitting(&self) {
        self.queue.send_replace(None);
    }

    fn admit(&self, job: Job, door: Option<Door>) -> Result<(), WriteError> {
        let queue = self.queue.borrow();
        let tx = queue.as_ref().ok_or(WriteError::Unavailable)?;
        // Counted before the send: the writer thread may finish the write before this returns.
        if let Some(door) = door {
            let room = self.tally.send_if_modified(|t| {
                let room = door == Door::Inside || *t < FRONT_DOOR_WRITES;
                *t += usize::from(room);
                room
            });
            if !room {
                debug!("a front door write refused: the writer is busy");
                return Err(WriteError::Busy);
            }
        }
        let counted = door.is_some();
        tx.send(Queued { job, counted }).map_err(|_| {
            if counted {
                self.tally.send_modify(|t| *t -= 1);
            }
            WriteError::Unavailable
        })
    }

    /// Accepts `write` and waits for its outcome. Dropping the returned future does not cancel it.
    async fn run<T, F>(&self, write: F) -> Result<T, WriteError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Writer) -> Result<T, WriteError> + Send + 'static,
    {
        self.run_from(Door::Inside, write).await
    }

    /// [`Domain::run`] for a write anyone can ask for without a session.
    async fn run_at_front_door<T, F>(&self, write: F) -> Result<T, WriteError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Writer) -> Result<T, WriteError> + Send + 'static,
    {
        self.run_from(Door::Front, write).await
    }

    async fn run_from<T, F>(&self, door: Door, write: F) -> Result<T, WriteError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Writer) -> Result<T, WriteError> + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let job: Job = Box::new(move |w| {
            let _ = tx.send(write(w));
        });
        self.admit(job, Some(door))?;
        // Dropped unanswered only if the write panicked.
        rx.await.unwrap_or(Err(WriteError::Panicked))
    }
}

fn run(
    mut writer: Writer,
    mut queue: mpsc::UnboundedReceiver<Queued>,
    tally: watch::Sender<usize>,
) {
    while let Some(Queued { job, counted }) = queue.blocking_recv() {
        // A panic is a bug in that write: it answers nothing, and the next write still runs.
        if std::panic::catch_unwind(AssertUnwindSafe(|| job(&mut writer))).is_err() {
            error!("a write panicked");
        }
        if counted {
            tally.send_modify(|t| *t -= 1);
        }
    }
    drop(writer);
    debug!("writes drained");
}

/// Accepted writes wait behind this until it drops: a test orders a race instead of timing it.
#[cfg(feature = "test-support")]
pub struct HeldWrites {
    _release: std::sync::mpsc::Sender<()>,
}

#[cfg(feature = "test-support")]
impl Domain {
    /// Returns once the writer thread is held.
    pub async fn hold(&self) -> HeldWrites {
        let (holding, held) = oneshot::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let job: Job = Box::new(move |_| {
            let _ = holding.send(());
            let _ = released.recv();
        });
        self.admit(job, None).expect("the server admits writes");
        held.await.expect("the writer thread runs");
        HeldWrites { _release: release }
    }

    pub async fn in_flight_at_least(&self, n: usize) {
        let mut rx = self.tally.subscribe();
        let _ = rx.wait_for(|t| *t >= n).await;
    }

    pub async fn settled(&self) {
        let mut rx = self.tally.subscribe();
        let _ = rx.wait_for(|t| *t == 0).await;
    }
}
