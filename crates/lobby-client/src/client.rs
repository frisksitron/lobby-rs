//! The `Client` facade: owns a runtime handle, two `reqwest::Client` pools (control + media),
//! and the keychain, and every method spawns on that handle.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use lobby_protocol::{LobbyInfo, Message, MessageId, PushSubscriptionRequest, RestMessageSend};
use tokio::{runtime::Handle, sync::mpsc};
use tracing::{Instrument as _, info_span};

use crate::{
    ClientStore, ClientTask, Clock, Connection, EntryHandle, EntryUpdates, HttpPolicy,
    LobbyInfoError, LobbyOrigin, LobbyState, Paths, ReconnectPolicy, SessionHandle, TokenStore,
    TokenStoreError, Updates,
    api::{self, ApiClient},
    connection::{DEFAULT_READY_TIMEOUT, EVENT_QUEUE},
    emote_cache::EmoteCache,
    entry::{self, Entry},
    media_cache::MediaCache,
    session::{RuntimeClock, Session, drive},
    seventv::SevenTvClient,
    tokens::Keychain,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// An idle HTTP/2 connection is pinged this often, so one on a path that died silently (sleep, a
/// network change) is dropped within the interval and the timeout, before the 25 s stale deadline
/// sends the WebSocket back to REST. That keeps the pool warm for minutes: a request after a quiet
/// spell skips the TCP and TLS round trips.
const H2_PING_INTERVAL: Duration = Duration::from_secs(10);
const H2_PING_TIMEOUT: Duration = Duration::from_secs(5);
/// HTTP/1.1 has no pings, but it is only plain `http`, which is loopback unless allowed for
/// development: every Lobby on the internet is HTTPS behind Caddy, which speaks HTTP/2.
const POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(300);

/// Installs `rustls-graviola` as rustls's process-wide crypto provider for reqwest
/// (`rustls-no-provider`) and tokio-tungstenite. Idempotent: a second call sees the existing
/// provider and does nothing.
pub(crate) fn ensure_tls_provider() {
    // rustls-graviola is the repo's one rustls provider (ring and aws-lc are forbidden).
    let _ = rustls_graviola::default_provider().install_default();
}

/// Rustls client config with Mozilla's webpki roots for Android, where reqwest's default
/// platform verifier requires a Java helper class and JNI setup.
#[cfg(target_os = "android")]
fn android_tls_config() -> tokio_rustls::rustls::ClientConfig {
    use tokio_rustls::rustls::{ClientConfig, RootCertStore};

    let roots = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let mut cfg =
        ClientConfig::builder_with_provider(Arc::new(rustls_graviola::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("safe TLS protocol versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    cfg
}

#[derive(Debug, thiserror::Error)]
#[error("could not initialize the HTTP client: {0}")]
pub struct BuildError(#[source] reqwest::Error);

/// A Lobby's tokens, read from the store once, for [`Client::resume`].
pub struct StoredSession {
    api: Arc<ApiClient>,
}

fn build_http_client() -> Result<reqwest::Client, BuildError> {
    let builder = reqwest::Client::builder();
    #[cfg(target_os = "android")]
    let builder = builder.tls_backend_preconfigured(android_tls_config());
    #[cfg(not(target_os = "android"))]
    let builder = builder.tls_backend_rustls();
    builder
        .connect_timeout(CONNECT_TIMEOUT)
        .pool_idle_timeout(POOL_IDLE_TIMEOUT)
        .http2_keep_alive_interval(H2_PING_INTERVAL)
        .http2_keep_alive_timeout(H2_PING_TIMEOUT)
        .http2_keep_alive_while_idle(true)
        .user_agent(concat!("lobby/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(BuildError)
}

#[derive(Clone)]
pub struct Client {
    rt: Handle,
    /// Control pool: SSE event stream, heartbeats, auth, discovery, and JSON commands/signaling.
    http: reqwest::Client,
    /// Media pool: file uploads, avatars, Lobby icons, media downloads, emotes, and updates.
    media_http: reqwest::Client,
    keychain: Keychain,
    /// Shared per-origin `ApiClient` instances so concurrent REST calls and the live Session
    /// serialize token refreshes through one mutex instead of racing single-use refresh tokens.
    apis: Arc<Mutex<HashMap<LobbyOrigin, Weak<ApiClient>>>>,
    store: ClientStore,
    policy: HttpPolicy,
    reconnect: ReconnectPolicy,
    ready_timeout: Duration,
    clock: Arc<dyn Clock>,
    watch_network: bool,
}

impl Client {
    pub fn new(
        rt: Handle,
        store: Arc<dyn TokenStore>,
        policy: HttpPolicy,
    ) -> Result<Client, BuildError> {
        ensure_tls_provider();
        let http = build_http_client()?;
        let media_http = build_http_client()?;
        Ok(Client {
            rt,
            http,
            media_http,
            keychain: Keychain::new(store),
            apis: Arc::new(Mutex::new(HashMap::new())),
            store: ClientStore::in_memory(),
            policy,
            reconnect: ReconnectPolicy::default(),
            ready_timeout: DEFAULT_READY_TIMEOUT,
            clock: Arc::new(RuntimeClock),
            watch_network: false,
        })
    }

    /// Binds this client to a persistent `lobby.redb` store so every Session hydrates cached
    /// Lobbies immediately on cold start and persists chat updates atomically.
    pub fn with_store(mut self, store: ClientStore) -> Client {
        self.store = store;
        self
    }

    pub fn store(&self) -> &ClientStore {
        &self.store
    }

    /// Each Session's connection probes at once when the OS reports a network change (Windows and
    /// Linux). Off by default so tests leave the machine's network alone.
    pub fn with_network_watch(mut self) -> Client {
        self.watch_network = true;
        self
    }

    pub fn with_reconnect_policy(mut self, policy: ReconnectPolicy) -> Client {
        self.reconnect = policy;
        self
    }

    pub fn with_ready_timeout(mut self, timeout: Duration) -> Client {
        self.ready_timeout = timeout;
        self
    }

    /// The clock the Sessions and Entries this client starts live by, instead of the runtime's.
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Client {
        self.clock = clock;
        self
    }

    /// How long a keychain call may take before it counts as unavailable.
    pub fn with_store_timeout(mut self, timeout: Duration) -> Client {
        self.keychain = self.keychain.with_timeout(timeout);
        self
    }

    /// Checks `feed` for an app newer than `current` and downloads it into `dir`, the running
    /// app's folder, until the [`Updater`](crate::update::Updater) is dropped.
    pub fn updater(
        &self,
        feed: crate::update::ReleaseFeed,
        current: crate::update::Version,
        dir: std::path::PathBuf,
        timing: crate::update::UpdateTiming,
    ) -> crate::update::Updater {
        crate::update::Updater::start(
            &self.rt,
            self.media_http.clone(),
            feed,
            current,
            dir,
            timing,
        )
    }

    /// Where plain `http` is accepted. Origins read back from `state.json` are only structurally
    /// checked, so whoever connects to one checks it against this first.
    pub fn policy(&self) -> HttpPolicy {
        self.policy
    }

    pub fn lobby_info(
        &self,
        origin: &LobbyOrigin,
    ) -> ClientTask<Result<LobbyInfo, LobbyInfoError>> {
        let http = self.http.clone();
        let origin = origin.clone();
        let span = info_span!("lobby_info", lobby = %origin);
        ClientTask::spawn(
            &self.rt,
            async move { api::checked_lobby_info(&http, &origin).await }.instrument(span),
        )
    }

    pub fn put_push_subscription(
        &self,
        origin: &LobbyOrigin,
        body: PushSubscriptionRequest,
    ) -> ClientTask<Result<(), crate::ApiError>> {
        let api = self.api(origin);
        ClientTask::spawn(
            &self.rt,
            async move { api.put_push_subscription(&body).await },
        )
    }

    pub fn delete_push_subscription(
        &self,
        origin: &LobbyOrigin,
        device_id: String,
    ) -> ClientTask<Result<(), crate::ApiError>> {
        let api = self.api(origin);
        ClientTask::spawn(&self.rt, async move {
            api.delete_push_subscription(&device_id).await
        })
    }

    pub fn fetch_message(
        &self,
        origin: &LobbyOrigin,
        id: MessageId,
    ) -> ClientTask<Result<Message, crate::ApiError>> {
        let api = self.api(origin);
        ClientTask::spawn(&self.rt, async move { api.get_message(id).await })
    }

    pub fn send_message_rest(
        &self,
        origin: &LobbyOrigin,
        body: RestMessageSend,
    ) -> ClientTask<Result<Message, crate::ApiError>> {
        let api = self.api(origin);
        ClientTask::spawn(&self.rt, async move { api.send_message_rest(&body).await })
    }

    /// Looks for what Screen Share needs off the caller's thread: [`crate::share_blocked`] says
    /// what it found from when it ends.
    pub fn probe_share(&self) -> ClientTask<Option<crate::MediaError>> {
        ClientTask::spawn(&self.rt, async {
            tokio::task::spawn_blocking(|| crate::media::probe_share_safe(None))
                .await
                .ok()
                .flatten()
        })
    }

    /// Like [`Self::probe_share`], guarding hardware encoder discovery with an unclean-exit
    /// marker in `data_dir` and a timed `--probe-encoder` subprocess.
    pub fn probe_share_in(
        &self,
        data_dir: std::path::PathBuf,
    ) -> ClientTask<Option<crate::MediaError>> {
        ClientTask::spawn(&self.rt, async move {
            tokio::task::spawn_blocking(move || crate::media::probe_share_safe(Some(&data_dir)))
                .await
                .ok()
                .flatten()
        })
    }

    pub fn has_session(&self, origin: &LobbyOrigin) -> ClientTask<Result<bool, TokenStoreError>> {
        let loaded = self.keychain.load(origin);
        ClientTask::spawn(&self.rt, async move { loaded.await.map(|t| t.is_some()) })
    }

    /// The Lobby's tokens from the store, `None` when it has none: [`Client::resume`] starts its
    /// Session without reading them again.
    pub fn stored_session(
        &self,
        origin: &LobbyOrigin,
    ) -> ClientTask<Result<Option<StoredSession>, TokenStoreError>> {
        let loaded = self.keychain.load(origin);
        let client = self.clone();
        let origin = origin.clone();
        ClientTask::spawn(&self.rt, async move {
            let Some(tokens) = loaded.await? else {
                return Ok(None);
            };
            let api = client.api(&origin);
            api.seed_tokens(tokens).await;
            Ok(Some(StoredSession { api }))
        })
    }

    /// Done once the keychain calls made so far have run, such as the clear of a sign in that was
    /// left behind its save. Quit awaits it: a clear cut off with the app, behind a save that
    /// still lands, would sign the Member in again at the next start.
    pub fn shutdown(&self) -> ClientTask<()> {
        match self.keychain.settled() {
            Some(settled) => ClientTask::spawn(&self.rt, settled),
            None => ClientTask::ready(()),
        }
    }

    /// Entry at the Lobby address. `here` is the Lobby the person is in, when they add one.
    pub fn entry(&self, here: Option<(LobbyOrigin, String)>) -> (EntryHandle, EntryUpdates) {
        entry::drive(self.entry_io(), Entry::at_address(self.policy, here))
    }

    /// Entry at the email step of a Lobby that has answered.
    pub fn entry_at(&self, origin: &LobbyOrigin, info: LobbyInfo) -> (EntryHandle, EntryUpdates) {
        let entry = Entry::reached(self.policy, origin.clone(), info);
        entry::drive(self.entry_io(), entry)
    }

    fn entry_io(&self) -> entry::EntryIo {
        entry::EntryIo {
            rt: self.rt.clone(),
            http: self.http.clone(),
            keychain: self.keychain.clone(),
            clock: self.clock.clone(),
        }
    }

    /// The blob cache of one Lobby: one per origin, on this
    /// client's runtime and media HTTP pool. Its disk eviction starts at once and runs hourly.
    pub fn media(&self, origin: &LobbyOrigin, paths: &Paths) -> MediaCache {
        MediaCache::new(
            self.rt.clone(),
            self.media_http.clone(),
            origin.clone(),
            paths,
        )
    }

    /// The shared 7TV emote image disk cache and decoder for this device.
    pub fn emotes(&self, paths: &Paths) -> EmoteCache {
        EmoteCache::new(self.rt.clone(), self.media_http.clone(), paths)
    }

    /// 7TV v3 public API client for searching emotes and resolving pasted 7TV links.
    pub fn seventv(&self) -> SevenTvClient {
        SevenTvClient::new(self.rt.clone(), self.media_http.clone())
    }

    /// The running session of a Lobby whose tokens are in the store, on this client's runtime:
    /// hydrates immediately from `lobby.redb` if cached, then catches up over WebSocket.
    pub fn connect(&self, origin: &LobbyOrigin) -> (SessionHandle, Updates) {
        self.start(self.api(origin))
    }

    /// [`Client::connect`] with tokens already read: hydrates immediately from `lobby.redb` if
    /// cached, and its READY carries only the delta since its persisted cursor.
    pub fn resume(&self, stored: StoredSession) -> (SessionHandle, Updates) {
        self.start(stored.api)
    }

    fn start(&self, api: Arc<ApiClient>) -> (SessionHandle, Updates) {
        let origin = api.origin().clone();
        let state = match self.store.load_lobby_cache(&origin) {
            Ok(Some(cached)) => LobbyState::from_cache(cached),
            _ => LobbyState::default(),
        };
        let (events_tx, events_rx) = mpsc::channel(EVENT_QUEUE);
        let conn = Connection::spawn(
            &self.rt,
            api.clone(),
            self.reconnect.clone(),
            self.ready_timeout,
            events_tx.clone(),
            state.sync_cursor(),
            self.watch_network,
        );
        let session = Session::new(
            origin,
            state,
            self.store.clone(),
            conn,
            self.rt.clone(),
            api,
            events_tx,
        );
        drive(&self.rt, self.clock.clone(), session, events_rx)
    }

    /// A Session over `conn`, whose events go to `events`, with this client's REST and media.
    #[cfg(feature = "test-support")]
    pub(crate) fn session_over(
        &self,
        origin: &LobbyOrigin,
        conn: Connection,
        events: mpsc::Sender<crate::SessionEvent>,
    ) -> Session {
        Session::new(
            origin.clone(),
            LobbyState::default(),
            self.store.clone(),
            conn,
            self.rt.clone(),
            self.api(origin),
            events,
        )
    }

    /// The driver of a Session made over a test's connection, on this client's runtime and clock.
    #[cfg(feature = "test-support")]
    pub(crate) fn drive(
        &self,
        session: Session,
        events: mpsc::Receiver<crate::SessionEvent>,
    ) -> (SessionHandle, Updates) {
        drive(&self.rt, self.clock.clone(), session, events)
    }

    fn api(&self, origin: &LobbyOrigin) -> Arc<ApiClient> {
        let mut guard = self.apis.lock().expect("api map poisoned");
        if let Some(existing) = guard.get(origin).and_then(Weak::upgrade) {
            return existing;
        }
        guard.retain(|_, weak| weak.strong_count() > 0);
        let api = Arc::new(ApiClient::new(
            self.http.clone(),
            self.media_http.clone(),
            origin.clone(),
            self.keychain.clone(),
        ));
        guard.insert(origin.clone(), Arc::downgrade(&api));
        api
    }
}
