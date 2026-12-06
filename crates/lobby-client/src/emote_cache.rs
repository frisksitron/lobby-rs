//! Disk cache and multi-frame decoder for 7TV emote images (`cdn.7tv.app/emote/{id}/2x.webp`).
//! Emote IDs are globally content-addressed on 7TV's CDN, so one cache under
//! `<data_dir>/cache/emotes` is shared across every Lobby on this device.

use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use futures_util::{
    FutureExt as _, StreamExt as _,
    future::{BoxFuture, Shared},
};
use image::{
    AnimationDecoder as _, Frame, ImageDecoder as _, ImageFormat,
    codecs::{gif::GifDecoder, webp::WebPDecoder},
};
use lobby_protocol::SevenTvId;
use reqwest::StatusCode;
use tokio::{
    io::AsyncWriteExt as _,
    runtime::Handle,
    sync::{Semaphore, oneshot},
    task::JoinSet,
};
use tracing::{debug, warn};

use crate::{ClientTask, Paths, atomic, media_cache::evict_disk};

const CDN_BASE: &str = "https://cdn.7tv.app/emote";
const FETCHES_CONCURRENT: usize = 6;
const DECODES_CONCURRENT: usize = 2;
const FETCH_TIMEOUT: Duration = Duration::from_secs(15);
const EMOTE_MAX_BYTES: u64 = 4 * 1024 * 1024;
const EMOTE_DISK_BUDGET_BYTES: u64 = 128 * 1024 * 1024;
const DISK_EVICT_EVERY: Duration = Duration::from_secs(3600);
/// Cap animated frame count and decoded memory so one huge emote never exhausts GPU atlas RAM.
const MAX_ANIMATION_FRAMES: usize = 200;
const MAX_DECODED_BYTES: usize = 16 * 1024 * 1024;
const MAX_EMOTE_EDGE: u32 = 256;
const MIN_FRAME_DELAY_MS: u32 = 20;
const DEFAULT_FRAME_DELAY_MS: u32 = 100;
const MAX_FRAME_DELAY_MS: u32 = 5_000;

/// One decoded frame in GPUI's BGRA8 byte order, with its display duration in milliseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedFrame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    pub delay_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedEmote {
    pub frames: Vec<DecodedFrame>,
}

impl DecodedEmote {
    pub fn bytes(&self) -> usize {
        self.frames.iter().map(|f| f.bgra.len()).sum()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EmoteCacheError {
    #[error("emote not found on 7TV")]
    NotFound,
    #[error("emote image is too large")]
    TooLarge,
    #[error("could not download emote")]
    Network,
    #[error("could not decode emote")]
    Decode,
    #[error("{0}")]
    Io(String),
}

impl From<io::Error> for EmoteCacheError {
    fn from(e: io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

type FetchResult = Result<PathBuf, EmoteCacheError>;
type SharedFetch = Shared<BoxFuture<'static, FetchResult>>;

#[derive(Clone)]
pub struct EmoteCache {
    inner: Arc<Inner>,
}

struct Inner {
    rt: Handle,
    ctx: Arc<Ctx>,
    decode_permits: Arc<Semaphore>,
    tasks: Mutex<JoinSet<()>>,
}

struct Ctx {
    http: reqwest::Client,
    dir: PathBuf,
    fetch_permits: Semaphore,
    inflight: Mutex<HashMap<SevenTvId, SharedFetch>>,
}

impl Ctx {
    fn path(&self, id: &SevenTvId) -> PathBuf {
        self.dir.join(id.as_str())
    }
}

impl EmoteCache {
    pub(crate) fn new(rt: Handle, http: reqwest::Client, paths: &Paths) -> Self {
        let ctx = Arc::new(Ctx {
            http,
            dir: paths.emote_cache_dir(),
            fetch_permits: Semaphore::new(FETCHES_CONCURRENT),
            inflight: Mutex::new(HashMap::new()),
        });
        let mut tasks = JoinSet::new();
        let dir = ctx.dir.clone();
        tasks.spawn_on(
            async move {
                loop {
                    let d = dir.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        evict_disk(&d, EMOTE_DISK_BUDGET_BYTES)
                    })
                    .await;
                    tokio::time::sleep(DISK_EVICT_EVERY).await;
                }
            },
            &rt,
        );
        Self {
            inner: Arc::new(Inner {
                rt,
                ctx,
                decode_permits: Arc::new(Semaphore::new(DECODES_CONCURRENT)),
                tasks: Mutex::new(tasks),
            }),
        }
    }

    /// The emote's raw bytes on disk (2x/1x WebP or GIF). A disk hit makes no request; a miss
    /// joins or starts the one fetch for `id`.
    pub fn file(&self, id: &SevenTvId) -> ClientTask<FetchResult> {
        let inner = self.inner.clone();
        let id = id.clone();
        ClientTask::spawn(&self.inner.rt, async move { inner.file(id).await })
    }

    /// Fetches (if not cached on disk) and decodes a 7TV emote into BGRA8 frames.
    pub fn image(&self, id: &SevenTvId) -> ClientTask<Result<DecodedEmote, EmoteCacheError>> {
        let inner = self.inner.clone();
        let id = id.clone();
        ClientTask::spawn(&self.inner.rt, async move {
            let path = inner.file(id).await?;
            let permit = inner.decode_permits.clone().acquire_owned().await;
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                decode_emote(&path)
            })
            .await
            .map_err(|_| EmoteCacheError::Decode)?
        })
    }
}

impl Inner {
    async fn file(&self, id: SevenTvId) -> FetchResult {
        let path = self.ctx.path(&id);
        if tokio::fs::metadata(&path).await.is_ok() {
            let touch_path = path.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = std::fs::OpenOptions::new()
                    .write(true)
                    .open(&touch_path)
                    .and_then(|f| f.set_modified(SystemTime::now()));
            })
            .await;
            return Ok(path);
        }
        self.join_or_start(id, path).await
    }

    fn join_or_start(&self, id: SevenTvId, path: PathBuf) -> SharedFetch {
        let mut inflight = self.ctx.inflight.lock().expect("emote inflight");
        if let Some(shared) = inflight.get(&id) {
            return shared.clone();
        }
        let (tx, rx) = oneshot::channel();
        let ctx = self.ctx.clone();
        let task_id = id.clone();
        {
            let mut tasks = self.tasks.lock().expect("emote tasks");
            while tasks.try_join_next().is_some() {}
            tasks.spawn_on(
                async move {
                    let result = fetch_emote_file(&ctx, &task_id, &path).await;
                    ctx.inflight
                        .lock()
                        .expect("emote inflight")
                        .remove(&task_id);
                    let _ = tx.send(result);
                },
                &self.rt,
            );
        }
        let shared = rx
            .map(|r| {
                r.unwrap_or_else(|_| Err(EmoteCacheError::Io("the fetch was cancelled".into())))
            })
            .boxed()
            .shared();
        inflight.insert(id, shared.clone());
        shared
    }
}

async fn fetch_emote_file(ctx: &Ctx, id: &SevenTvId, path: &Path) -> FetchResult {
    let _permit = ctx.fetch_permits.acquire().await;
    for suffix in ["2x.webp", "1x.webp", "2x.gif", "1x.gif"] {
        let url = format!("{CDN_BASE}/{id}/{suffix}");
        debug!(%id, suffix, "fetching 7TV emote");
        let res = ctx
            .http
            .get(&url)
            .timeout(FETCH_TIMEOUT)
            .send()
            .await
            .map_err(|_| EmoteCacheError::Network)?;
        match res.status() {
            StatusCode::OK => {
                write_bounded(res, EMOTE_MAX_BYTES, path).await?;
                return Ok(path.to_owned());
            }
            StatusCode::NOT_FOUND => continue,
            other => {
                warn!(%id, suffix, status = %other, "7TV CDN refused emote");
                return Err(EmoteCacheError::Network);
            }
        }
    }
    Err(EmoteCacheError::NotFound)
}

async fn write_bounded(
    res: reqwest::Response,
    max_bytes: u64,
    path: &Path,
) -> Result<(), EmoteCacheError> {
    atomic::replace(path, async |tmp| {
        let mut file = tokio::fs::File::create(tmp).await?;
        let mut body = res.bytes_stream();
        let mut written = 0u64;
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(|_| EmoteCacheError::Network)?;
            written += chunk.len() as u64;
            if written > max_bytes {
                return Err(EmoteCacheError::TooLarge);
            }
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        Ok(())
    })
    .await
}

fn decode_emote(path: &Path) -> Result<DecodedEmote, EmoteCacheError> {
    let bytes = std::fs::read(path)?;
    let format = image::guess_format(&bytes).map_err(|_| EmoteCacheError::Decode)?;
    match format {
        ImageFormat::WebP => decode_webp(&bytes),
        ImageFormat::Gif => decode_gif(&bytes),
        _ => decode_single(&bytes),
    }
}

fn decode_webp(bytes: &[u8]) -> Result<DecodedEmote, EmoteCacheError> {
    let decoder = WebPDecoder::new(io::Cursor::new(bytes)).map_err(|_| EmoteCacheError::Decode)?;
    if decoder.has_animation() {
        return collect_frames(decoder.into_frames());
    }
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || w > MAX_EMOTE_EDGE * 4 || h > MAX_EMOTE_EDGE * 4 {
        return Err(EmoteCacheError::Decode);
    }
    let img = image::DynamicImage::from_decoder(decoder).map_err(|_| EmoteCacheError::Decode)?;
    Ok(DecodedEmote {
        frames: vec![image_to_frame(img, DEFAULT_FRAME_DELAY_MS)],
    })
}

fn decode_gif(bytes: &[u8]) -> Result<DecodedEmote, EmoteCacheError> {
    let decoder = GifDecoder::new(io::Cursor::new(bytes)).map_err(|_| EmoteCacheError::Decode)?;
    collect_frames(decoder.into_frames())
}

fn decode_single(bytes: &[u8]) -> Result<DecodedEmote, EmoteCacheError> {
    let img = image::load_from_memory(bytes).map_err(|_| EmoteCacheError::Decode)?;
    Ok(DecodedEmote {
        frames: vec![image_to_frame(img, DEFAULT_FRAME_DELAY_MS)],
    })
}

fn collect_frames(frames: image::Frames<'_>) -> Result<DecodedEmote, EmoteCacheError> {
    let mut out = Vec::new();
    let mut total_bytes = 0usize;
    for frame in frames {
        let frame = frame.map_err(|_| EmoteCacheError::Decode)?;
        let decoded = frame_to_decoded(frame);
        total_bytes = total_bytes.saturating_add(decoded.bgra.len());
        if total_bytes > MAX_DECODED_BYTES {
            break;
        }
        out.push(decoded);
        if out.len() >= MAX_ANIMATION_FRAMES {
            break;
        }
    }
    if out.is_empty() {
        return Err(EmoteCacheError::Decode);
    }
    Ok(DecodedEmote { frames: out })
}

fn frame_to_decoded(frame: Frame) -> DecodedFrame {
    let (numer, denom) = frame.delay().numer_denom_ms();
    let delay_ms = if denom == 0 || numer == 0 {
        DEFAULT_FRAME_DELAY_MS
    } else {
        (numer / denom).clamp(MIN_FRAME_DELAY_MS, MAX_FRAME_DELAY_MS)
    };
    let img = image::DynamicImage::ImageRgba8(frame.into_buffer());
    image_to_frame(img, delay_ms)
}

fn image_to_frame(mut img: image::DynamicImage, delay_ms: u32) -> DecodedFrame {
    if img.width().max(img.height()) > MAX_EMOTE_EDGE {
        img = img.resize(
            MAX_EMOTE_EDGE,
            MAX_EMOTE_EDGE,
            image::imageops::FilterType::CatmullRom,
        );
    }
    let (width, height) = (img.width(), img.height());
    let mut bgra = img.into_rgba8().into_raw();
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    DecodedFrame {
        width,
        height,
        bgra,
        delay_ms,
    }
}
