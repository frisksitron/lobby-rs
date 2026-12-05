//! Windows WASAPI process-loopback capture for Screen Share audio.
//!
//! Sharing a window captures only that window's process tree (`INCLUDE_TARGET_PROCESS_TREE`).
//! Sharing a monitor captures all system audio except Lobby itself
//! (`EXCLUDE_TARGET_PROCESS_TREE` on our own PID) so other Members' voices never echo back.
#![allow(unsafe_code)]

use std::{
    ffi::c_void,
    mem::ManuallyDrop,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};

use tokio::sync::Notify;
use tracing::{debug, info, warn};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, WAIT_OBJECT_0},
        Media::Audio::{
            AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0,
            AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
            ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation,
            IActivateAudioInterfaceCompletionHandler,
            IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient,
            PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
            PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX,
        },
        System::{
            Com::{
                BLOB, COINIT_MULTITHREADED, CoInitializeEx, IAgileObject, IAgileObject_Impl,
                StructuredStorage::{
                    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
                },
            },
            Threading::{CreateEventW, SetEvent, WaitForSingleObject},
            Variant::VT_BLOB,
        },
        UI::WindowsAndMessaging::GetWindowThreadProcessId,
    },
    core::{HRESULT, IUnknown, Interface as _, Ref, implement},
};

use super::{
    FRAME, MediaError, SAMPLE_RATE,
    opus_codec::{MAX_PACKET, ShareAudioEncoder, StereoPcm},
    screen::SourceId,
};

/// 32-bit IEEE float PCM tag for `WAVEFORMATEX`.
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
/// 100 ms WASAPI shared-mode buffer in 100 ns units.
const BUFFER_DURATION_100NS: i64 = 1_000_000;
/// 20 ms wait slice so shutdown responds quickly even while the target process is silent.
const WAIT_MS: u32 = 20;
const ACTIVATE_TIMEOUT_MS: u32 = 5_000;
/// Keep sending for 200 ms after sound drops to digital silence, then pause until sound returns.
const SILENCE_HANGOVER_FRAMES: u32 = 10;
const SILENCE_THRESHOLD: f32 = 1e-5;
pub(crate) const SHARE_AUDIO_QUEUE: usize = 50;

pub(crate) struct EncodedShareAudio {
    pub ts: u64,
    pub len: u16,
    pub data: [u8; MAX_PACKET],
}

impl EncodedShareAudio {
    pub fn payload(&self) -> &[u8] {
        &self.data[..usize::from(self.len)]
    }
}

pub(crate) struct ShareAudioHandle {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ShareAudioHandle {
    pub fn start(
        source: SourceId,
        frames: rtrb::Producer<EncodedShareAudio>,
        ready: Arc<Notify>,
    ) -> Result<Self, MediaError> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let thread = std::thread::Builder::new()
            .name("lobby-share-audio-tx".into())
            .spawn(move || {
                if let Err(e) = run(&source, frames, ready, &stop_flag) {
                    warn!(error = %e, "screen share audio stopped");
                }
            })
            .map_err(|e| MediaError::Capture(e.to_string()))?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }

    pub fn stop(mut self) -> JoinHandle<()> {
        self.stop.store(true, Ordering::SeqCst);
        self.thread
            .take()
            .expect("the Share audio thread is running")
    }
}

impl Drop for ShareAudioHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn target_for(source: &SourceId) -> Option<(u32, bool)> {
    match source {
        SourceId::Window { hwnd } => {
            let mut pid: u32 = 0;
            // SAFETY: out pointer is a live `u32`; a stale HWND simply leaves `pid == 0`.
            unsafe {
                GetWindowThreadProcessId(HWND(*hwnd as *mut c_void), Some(&raw mut pid));
            }
            if pid != 0 {
                Some((pid, true))
            } else {
                Some((std::process::id(), false))
            }
        }
        SourceId::Monitor { .. } => Some((std::process::id(), false)),
        SourceId::TestPattern { .. } | SourceId::TestBlocked => None,
    }
}

fn run(
    source: &SourceId,
    mut frames: rtrb::Producer<EncodedShareAudio>,
    ready: Arc<Notify>,
    stop: &AtomicBool,
) -> Result<(), MediaError> {
    let Some((pid, include_target)) = target_for(source) else {
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(u64::from(WAIT_MS)));
        }
        return Ok(());
    };
    let mut encoder = ShareAudioEncoder::new()?;
    // SAFETY: free-threaded COM init for WASAPI on this dedicated capture thread.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let client = activate_process_loopback(pid, include_target)?;
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
        nChannels: 2,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * 8,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
        | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    // SAFETY: `format` is valid for the duration of `Initialize`, and `capture_event` is closed
    // before `run` returns.
    let (capture, capture_event) = unsafe {
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                BUFFER_DURATION_100NS,
                0,
                &raw const format,
                None,
            )
            .map_err(|e| MediaError::Device(format!("share audio init: {e}")))?;
        let event = CreateEventW(None, false, false, None)
            .map_err(|e| MediaError::Device(format!("share audio event: {e}")))?;
        if let Err(e) = client.SetEventHandle(event) {
            let _ = CloseHandle(event);
            return Err(MediaError::Device(format!("share audio event handle: {e}")));
        }
        let capture: IAudioCaptureClient = match client.GetService() {
            Ok(c) => c,
            Err(e) => {
                let _ = CloseHandle(event);
                return Err(MediaError::Device(format!(
                    "share audio capture client: {e}"
                )));
            }
        };
        if let Err(e) = client.Start() {
            let _ = CloseHandle(event);
            return Err(MediaError::Device(format!("share audio start: {e}")));
        }
        (capture, event)
    };
    info!(pid, include_target, "screen share audio capture started");

    let mut pcm: StereoPcm = [0.0; FRAME * 2];
    let mut filled = 0usize;
    let mut ts: u64 = 0;
    let mut silent_frames: u32 = SILENCE_HANGOVER_FRAMES + 1;
    let mut packet_buf = [0u8; MAX_PACKET];

    let mut push_samples = |samples: &[f32], is_silent: bool| {
        let mut idx = 0;
        while idx < samples.len() {
            let take = (pcm.len() - filled).min(samples.len() - idx);
            if is_silent {
                pcm[filled..filled + take].fill(0.0);
            } else {
                pcm[filled..filled + take].copy_from_slice(&samples[idx..idx + take]);
            }
            filled += take;
            idx += take;
            if filled == pcm.len() {
                filled = 0;
                let frame_silent = pcm.iter().all(|s| s.abs() < SILENCE_THRESHOLD);
                if frame_silent {
                    silent_frames = silent_frames.saturating_add(1);
                } else {
                    silent_frames = 0;
                }
                if silent_frames <= SILENCE_HANGOVER_FRAMES
                    && let Some(len) = encoder.encode(&pcm, &mut packet_buf)
                    && let Ok(len) = u16::try_from(len)
                {
                    let _ = frames.push(EncodedShareAudio {
                        ts,
                        len,
                        data: packet_buf,
                    });
                    ready.notify_one();
                }
                ts += FRAME as u64;
            }
        }
    };

    while !stop.load(Ordering::Relaxed) {
        // SAFETY: `capture_event` is a valid Win32 event handle.
        let _ = unsafe { WaitForSingleObject(capture_event, WAIT_MS) };
        if stop.load(Ordering::Relaxed) {
            break;
        }
        loop {
            // SAFETY: `capture` is a live `IAudioCaptureClient` started above; every buffer
            // returned by `GetBuffer` is released before the next call.
            let next = match unsafe { capture.GetNextPacketSize() } {
                Ok(n) => n,
                Err(e) => {
                    debug!(error = %e, "share audio packet size failed");
                    break;
                }
            };
            if next == 0 {
                break;
            }
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut num_frames: u32 = 0;
            let mut buf_flags: u32 = 0;
            if let Err(e) = unsafe {
                capture.GetBuffer(
                    &raw mut data,
                    &raw mut num_frames,
                    &raw mut buf_flags,
                    None,
                    None,
                )
            } {
                debug!(error = %e, "share audio GetBuffer failed");
                break;
            }
            let samples_len = num_frames as usize * 2;
            let is_silent =
                (buf_flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data.is_null();
            if is_silent {
                // Avoid allocating: feed silence in stack chunks.
                let zeros = [0.0f32; FRAME * 2];
                let mut left = samples_len;
                while left > 0 {
                    let n = left.min(zeros.len());
                    push_samples(&zeros[..n], true);
                    left -= n;
                }
            } else {
                // SAFETY: WASAPI guarantees `data` holds `num_frames * 2` f32 samples until
                // `ReleaseBuffer`.
                let slice = unsafe { std::slice::from_raw_parts(data.cast::<f32>(), samples_len) };
                push_samples(slice, false);
            }
            let _ = unsafe { capture.ReleaseBuffer(num_frames) };
        }
    }

    // SAFETY: stops the started client and closes our event handle.
    unsafe {
        let _ = client.Stop();
        let _ = CloseHandle(capture_event);
    }
    info!("screen share audio capture stopped");
    Ok(())
}

/// Wrapper to hand an MTA-activated `IAudioClient` from the WASAPI completion thread back to
/// the capture thread (both threads run in the multi-threaded apartment).
struct SendAudioClient(IAudioClient);

// SAFETY: Both the WASAPI completion callback thread and `lobby-share-audio-tx` are in the
// multi-threaded COM apartment, and `IAudioClient` is moved once after activation completes.
unsafe impl Send for SendAudioClient {}

#[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
struct ActivationHandler {
    event: HANDLE,
    result: Arc<Mutex<Option<windows::core::Result<SendAudioClient>>>>,
}

impl IAgileObject_Impl for ActivationHandler_Impl {}

impl IActivateAudioInterfaceCompletionHandler_Impl for ActivationHandler_Impl {
    fn ActivateCompleted(
        &self,
        operation: Ref<'_, IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let res = (|| {
            let op = operation.ok()?;
            let mut hr = HRESULT(0);
            let mut unk: Option<IUnknown> = None;
            // SAFETY: out pointers are valid stack locals.
            unsafe { op.GetActivateResult(&raw mut hr, &raw mut unk)? };
            hr.ok()?;
            let unk = unk.ok_or_else(|| windows::core::Error::from(HRESULT(-2147467261)))?;
            unk.cast::<IAudioClient>().map(SendAudioClient)
        })();
        if let Ok(mut slot) = self.result.lock() {
            *slot = Some(res);
        }
        // SAFETY: `self.event` remains valid until the caller waits and drops the handler.
        let _ = unsafe { SetEvent(self.event) };
        Ok(())
    }
}

fn activate_process_loopback(pid: u32, include_target: bool) -> Result<IAudioClient, MediaError> {
    let mode = if include_target {
        PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
    } else {
        PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE
    };
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: mode,
            },
        },
    };
    // SAFETY: `ManuallyDrop` ensures `PropVariantClear` never frees our stack-allocated `params`.
    let prop = ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                        pBlobData: (&raw mut params).cast(),
                    },
                },
            }),
        },
    });
    // SAFETY: `event` is closed after waiting for activation to finish.
    let event = unsafe { CreateEventW(None, false, false, None) }
        .map_err(|e| MediaError::Device(format!("share audio activate event: {e}")))?;
    let result: Arc<Mutex<Option<windows::core::Result<SendAudioClient>>>> =
        Arc::new(Mutex::new(None));
    let handler: IActivateAudioInterfaceCompletionHandler = ActivationHandler {
        event,
        result: result.clone(),
    }
    .into();
    // SAFETY: `prop` points to `params`, which stays pinned on the stack until the operation
    // completes; `event` stays valid until after `WaitForSingleObject`.
    let op = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*prop),
            &handler,
        )
    };
    let op = match op {
        Ok(op) => op,
        Err(e) => {
            unsafe {
                let _ = CloseHandle(event);
            }
            return Err(MediaError::Device(format!(
                "process loopback activation failed: {e}"
            )));
        }
    };
    // SAFETY: waiting on our own event handle.
    let wait = unsafe { WaitForSingleObject(event, ACTIVATE_TIMEOUT_MS) };
    drop(op);
    unsafe {
        let _ = CloseHandle(event);
    }
    if wait != WAIT_OBJECT_0 {
        return Err(MediaError::Device(
            "process loopback activation timed out".into(),
        ));
    }
    let activated = result
        .lock()
        .ok()
        .and_then(|mut g| g.take())
        .ok_or_else(|| MediaError::Device("process loopback returned no client".into()))?;
    activated
        .map(|c| c.0)
        .map_err(|e| MediaError::Device(format!("process loopback failed: {e}")))
}
