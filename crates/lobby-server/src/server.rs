//! The composition root and the staged shutdown.

use std::{
    io,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};

use lobby_protocol::{LobbyInfo, PROTOCOL_VERSION, UnixMs, UserId};
use tokio::{net::TcpListener, sync::Semaphore, task::JoinHandle, time::timeout_at};
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

use crate::{
    blobs::{BlobKind, BlobStore, Sniffed},
    config::Config,
    cpu::cpu_permits,
    db::{self, Db, DbError, DbOpenError},
    domain::{Domain, Writer},
    jobs,
    limits::{CodeSends, RouteLimits},
    linger::{LingerListener, Peer},
    lobby::{Lobby, Seed},
    mail::{MailError, Mailer},
    push::{Pusher, StaleSubscription},
    router::router,
    sfu::{self, SfuHandle, SfuThread},
    tiers::{ConnTier, Tiers},
    ws::PreAuthBudget,
};

/// Neutral default banner seeded once into the Lobby's blob store for Members.
const DEFAULT_AVATAR_BYTES: &[u8] = include_bytes!("../banners/default.jpg");
const SYSTEM_UPLOADER: &str = "usr_000000000000000000000000";

/// Listeners are bound by the caller and handed in, so tests can bind `127.0.0.1:0`.
pub struct Sockets {
    pub tcp: TcpListener,
    pub udp: std::net::UdpSocket,
    /// `sfu.tcp_bind`.
    pub sfu_tcp: std::net::TcpListener,
}

#[derive(Clone)]
pub struct App {
    pub(crate) cfg: Arc<Config>,
    /// Readers only: every write goes through `domain`.
    pub(crate) db: Db,
    pub(crate) domain: Domain,
    pub(crate) blobs: BlobStore,
    pub(crate) lobby: Lobby,
    pub(crate) cpu: Arc<Semaphore>,
    pub(crate) conns: ConnTier,
    pub(crate) sfu: SfuHandle,
    pub(crate) preauth: PreAuthBudget,
    pub(crate) limits: Arc<RouteLimits>,
    pub(crate) pusher: Pusher,
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("{0}")]
    Db(#[source] DbOpenError),
    #[error("database: {0}")]
    Seed(#[source] DbError),
    #[error("listener: {0}")]
    Bind(#[source] io::Error),
    #[error("sfu: {0}")]
    Sfu(#[source] io::Error),
    #[error("blob store: {0}")]
    Blobs(#[source] io::Error),
    #[error("mail: {0}")]
    Mail(#[source] MailError),
}

pub async fn start(cfg: Config, sockets: Sockets) -> Result<RunningServer, StartError> {
    let cfg = Arc::new(cfg);
    let local_addr = sockets.tcp.local_addr().map_err(StartError::Bind)?;
    let db = Db::open(&cfg.database.path).map_err(StartError::Db)?;
    let tiers = Tiers::default();
    let blobs =
        BlobStore::new(&cfg.storage, tiers.services.tracker.clone()).map_err(StartError::Blobs)?;
    ensure_default_avatar(&db, &blobs).await?;
    let seed = load_seed(&cfg, &db).map_err(StartError::Seed)?;
    if seed.profiles.is_empty() {
        if let Ok(email) = lobby_protocol::Email::parse(&cfg.auth.bootstrap_email) {
            info!(
                domain = email.domain(),
                "no Members yet: the first one joins with auth.bootstrap_email"
            );
        } else {
            warn!(
                "no Members yet and no auth.bootstrap_email: set it so the first Member can join"
            );
        }
    }
    let mailer = Mailer::new(
        &cfg.smtp,
        &cfg.lobby.name,
        cfg.auth.magic_code_ttl,
        tiers.services.tracker.clone(),
        tiers.services.token.clone(),
    )
    .map_err(StartError::Mail)?;
    let fatal = CancellationToken::new();
    let (sfu_handle, sfu_inbox) = sfu::channel();
    let lobby = Lobby::new(seed, sfu_handle.clone(), cfg.voice);
    // The SFU reports into the Lobby synchronously, from its own thread.
    let sink_lobby = lobby.clone();
    let sink: sfu::EventSink = Box::new(move |ev| {
        sink_lobby.on_sfu_event(ev, tokio::time::Instant::now());
    });
    let sfu = SfuThread::spawn(
        sockets.udp,
        sockets.sfu_tcp,
        cfg.sfu.clone(),
        sfu_inbox,
        sink,
        tiers.services.token.clone(),
        fatal.clone(),
    )
    .await
    .map_err(StartError::Sfu)?;
    mailer.check_reachable(&cfg.smtp);
    let allow_loopback_push = (cfg!(debug_assertions) || cfg!(feature = "test-support"))
        && cfg.http.bind.ip().is_loopback();
    let (pusher, mut stale_push_rx) = Pusher::new(
        tiers.services.tracker.clone(),
        tiers.services.token.clone(),
        allow_loopback_push,
    );
    let code_sends = Arc::new(CodeSends::new(cfg.auth.magic_code_sends));
    // After the last step that can fail, so a failed start leaves no writer task behind.
    let domain = Domain::start(
        Writer {
            db: db.clone(),
            lobby: lobby.clone(),
            blobs: blobs.clone(),
            cfg: cfg.clone(),
            code_sends: code_sends.clone(),
            mailer,
            pusher: pusher.clone(),
        },
        &tiers.writes,
    );
    let stale_domain = domain.clone();
    let stale_stop = tiers.services.token.clone();
    tiers.services.tracker.spawn(async move {
        loop {
            tokio::select! {
                () = stale_stop.cancelled() => break,
                next = stale_push_rx.recv() => match next {
                    Some(StaleSubscription {
                        user_id,
                        device_id,
                        token,
                    }) => {
                        let _ = stale_domain
                            .delete_stale_push_subscription(user_id, device_id, token)
                            .await;
                    }
                    None => break,
                }
            }
        }
    });
    let limits = Arc::new(RouteLimits::new(cfg.http.rate_limits));
    let jobs = jobs::Jobs {
        lobby: lobby.clone(),
        db: db.clone(),
        domain: domain.clone(),
        blobs: blobs.clone(),
        limits: limits.clone(),
        code_sends: code_sends.clone(),
        cleanup_every: cfg.jobs.cleanup_interval,
    };
    #[cfg(feature = "test-support")]
    let cleanup = jobs.clone();
    tiers.services.tracker.spawn(supervised(
        jobs::run(jobs, tiers.services.token.clone()),
        fatal.clone(),
    ));
    let app = App {
        cfg: cfg.clone(),
        blobs,
        db: db.clone(),
        domain,
        lobby,
        cpu: Arc::new(Semaphore::new(cpu_permits())),
        conns: tiers.conns.clone(),
        sfu: sfu_handle,
        preauth: PreAuthBudget::new(
            cfg.ws.max_unidentified_per_ip,
            cfg.ws.max_unidentified_global,
        ),
        limits,
        pusher,
    };
    let make_service = router(app.clone()).into_make_service_with_connect_info::<Peer>();
    let http = tiers.http.tracker.spawn(
        axum::serve(
            LingerListener::new(
                sockets.tcp,
                tiers.http.tracker.clone(),
                tiers.http.token.clone(),
            ),
            make_service,
        )
        .with_graceful_shutdown(tiers.http.token.clone().cancelled_owned())
        .into_future(),
    );
    info!(
        http = %local_addr,
        sfu = %sfu.local_addr(),
        sfu_tcp = %sfu.tcp_addr(),
        "server listening"
    );
    Ok(RunningServer {
        local_addr,
        tiers,
        http,
        sfu,
        app,
        #[cfg(feature = "test-support")]
        cleanup,
        fatal,
        shutdown_timeout: cfg.shutdown_timeout,
        shut_down: false,
    })
}

/// Ensures the shared default Member banner blob exists on disk and in `blobs`, and assigns it
/// to any active Member that has no avatar yet. Idempotent across restarts.
async fn ensure_default_avatar(db: &Db, blobs: &BlobStore) -> Result<(), StartError> {
    let existing = {
        let tx = db.read().map_err(StartError::Seed)?;
        match db::settings::default_avatar(&tx).map_err(StartError::Seed)? {
            Some(id) => match db::blobs::path_for(&tx, &id).map_err(StartError::Seed)? {
                Some(path) if blobs.exists(&path) => Some(id),
                _ => None,
            },
            None => None,
        }
    };

    let now = UnixMs::now();
    if let Some(default_id) = existing {
        let tx = db.write().map_err(StartError::Seed)?;
        let filled =
            db::users::backfill_default_avatar(&tx, &default_id, now).map_err(StartError::Seed)?;
        if filled > 0 {
            tx.commit()
                .map_err(|e| StartError::Seed(DbError::from(e)))?;
            info!(filled, "assigned default banner to existing Members");
        }
        return Ok(());
    }

    let stored = blobs
        .save_static(
            BlobKind::Avatar,
            "default.jpg",
            Sniffed::JPEG,
            DEFAULT_AVATAR_BYTES,
        )
        .await
        .map_err(StartError::Blobs)?;
    let system_user: UserId = SYSTEM_UPLOADER.parse().expect("valid system UserId");
    let tx = db.write().map_err(StartError::Seed)?;
    db::blobs::insert(
        &tx,
        db::blobs::NewBlob {
            stored: &stored,
            preview: None,
            uploaded_by: &system_user,
            now,
            expires_at: None,
        },
    )
    .map_err(StartError::Seed)?;
    db::settings::set_default_avatar(&tx, &stored.id, now).map_err(StartError::Seed)?;
    let filled =
        db::users::backfill_default_avatar(&tx, &stored.id, now).map_err(StartError::Seed)?;
    if let Err(err) = tx.commit() {
        blobs.discard(stored.files(None));
        return Err(StartError::Seed(DbError::from(err)));
    }
    info!(blob = %stored.id, filled, "seeded default Member banner");
    Ok(())
}

fn load_seed(cfg: &Config, db: &Db) -> Result<Seed, DbError> {
    let (set_up, owner, icon, default_avatar) = {
        let tx = db.read()?;
        (
            db::users::any_user(&tx)?,
            db::settings::owner(&tx)?,
            db::settings::icon(&tx)?,
            db::settings::default_avatar(&tx)?,
        )
    };
    Ok(Seed {
        info: LobbyInfo {
            instance_id: db.instance_id()?,
            name: cfg.lobby.name.clone(),
            icon,
            default_avatar,
            upload_max_bytes: cfg.storage.upload_max_bytes,
            magic_code_sends: cfg.auth.magic_code_sends.per_email_per_10m,
            join_requests_enabled: cfg.auth.join_requests_enabled,
            set_up,
            owner,
            protocol_version: PROTOCOL_VERSION,
            server_version: env!("CARGO_PKG_VERSION").into(),
        },
        profiles: db::users::active_profiles(db)?,
        access_requests: db::admission::pending(db)?,
        emotes: db::emotes::list(db)?,
        cursor: db::messages::current_cursor(db)?,
        send_every: cfg.ws.send_every,
    })
}

/// A started server. Call [`RunningServer::shutdown`]; dropping it instead cancels every task
/// without waiting and logs an error.
pub struct RunningServer {
    local_addr: SocketAddr,
    tiers: Tiers,
    http: JoinHandle<io::Result<()>>,
    sfu: SfuThread,
    pub(crate) app: App,
    /// A copy of the cleanup job the services tier runs, for [`RunningServer::run_cleanup_at`].
    #[cfg(feature = "test-support")]
    pub(crate) cleanup: jobs::Jobs,
    fatal: CancellationToken,
    shutdown_timeout: Duration,
    shut_down: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ShutdownReport {
    pub http: bool,
    pub conns: bool,
    /// Every accepted write finished.
    pub writes: bool,
    pub services: bool,
    pub sfu: bool,
    pub leaked_tasks: usize,
    pub elapsed: Duration,
}

impl ShutdownReport {
    pub fn is_clean(&self) -> bool {
        self.http
            && self.conns
            && self.writes
            && self.services
            && self.sfu
            && self.leaked_tasks == 0
    }
}

impl RunningServer {
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn sfu_addr(&self) -> SocketAddr {
        self.sfu.local_addr()
    }

    pub fn sfu_tcp_addr(&self) -> SocketAddr {
        self.sfu.tcp_addr()
    }

    #[cfg(feature = "test-support")]
    pub async fn push_subscription_count(&self) -> usize {
        self.app
            .db
            .read_async(db::push::count)
            .await
            .expect("read push_subscriptions")
    }

    /// Cancelled when a service failed or panicked (crash-only): `main` shuts down and exits 70.
    pub fn fatal(&self) -> CancellationToken {
        self.fatal.clone()
    }

    pub async fn shutdown(mut self) -> ShutdownReport {
        let started = Instant::now();
        let deadline = tokio::time::Instant::now() + self.shutdown_timeout;
        let mut r = ShutdownReport::default();
        // 0. `/health` reports draining; new requests and upgrades get 503.
        self.tiers.conns.set_draining();
        // 1. Stop accepting. 2. End every Voice session (VOICE_ENDED{shutdown} queued first),
        // then kick every connection (1001); each awaits its own cleanup.
        self.tiers.http.token.cancel();
        self.app.lobby.end_all_voice();
        self.tiers.conns.tier.token.cancel();
        self.tiers.conns.tier.tracker.close();
        r.http = matches!(timeout_at(deadline, &mut self.http).await, Ok(Ok(Ok(()))));
        self.tiers.http.tracker.close();
        r.conns = timeout_at(deadline, self.tiers.conns.tier.tracker.wait())
            .await
            .is_ok();
        // 3. No more writes, the jobs' included. The ones accepted meanwhile finish and tell the
        // live Lobby; then the writer task closes its connection and lets go of the database's
        // lock. Past the deadline the task keeps both until it is done.
        self.app.domain.stop_admitting();
        self.tiers.writes.close();
        r.writes = timeout_at(deadline, self.tiers.writes.wait()).await.is_ok();
        // 4. Services last: connections may still need them while they clean up.
        self.tiers.services.token.cancel();
        self.tiers.services.tracker.close();
        r.services = timeout_at(deadline, self.tiers.services.tracker.wait())
            .await
            .is_ok();
        r.sfu = timeout_at(deadline, self.sfu.join()).await.is_ok();
        // Connections the kicked sockets closed meanwhile may have started to linger.
        r.http &= timeout_at(deadline, self.tiers.http.tracker.wait())
            .await
            .is_ok();
        r.leaked_tasks = self.tiers.http.tracker.len()
            + self.tiers.conns.tier.tracker.len()
            + self.tiers.writes.len()
            + self.tiers.services.tracker.len();
        // 5. Last: drop all remaining DB references when RunningServer drops.
        r.elapsed = started.elapsed();
        self.shut_down = true;
        if r.is_clean() {
            info!(
                elapsed_ms = r.elapsed.as_millis() as u64,
                "shutdown complete"
            );
        } else {
            warn!(report = ?r, "unclean shutdown");
        }
        r
    }
}

/// The jobs task is crash-only: a panic in it cancels `fatal`.
async fn supervised(job: impl Future<Output = ()>, fatal: CancellationToken) {
    use futures_util::FutureExt as _;
    if std::panic::AssertUnwindSafe(job)
        .catch_unwind()
        .await
        .is_err()
    {
        error!("jobs task panicked");
        fatal.cancel();
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        if !self.shut_down {
            self.tiers.cancel_all();
            self.app.domain.stop_admitting();
            error!("unclean shutdown: RunningServer dropped without shutdown()");
        }
    }
}
