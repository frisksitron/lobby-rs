//! Operating-system reduced-motion detection, polled asynchronously on Linux so frame 1 never
//! stalls on D-Bus portals.

#[cfg(not(target_os = "linux"))]
use std::sync::OnceLock;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::App;

/// Probes the operating system's reduced-motion setting.
///
/// Returns `true` when the OS requests reduced or disabled UI animations, and `false` otherwise or
/// when the setting cannot be queried.
pub fn os_reduced_motion() -> bool {
    platform::os_reduced_motion()
}

#[cfg(target_os = "linux")]
static OS_REDUCED_MOTION: AtomicBool = AtomicBool::new(false);
#[cfg(target_os = "linux")]
static OS_PROBE_STARTED: AtomicBool = AtomicBool::new(false);

/// Starts the one-shot background OS reduced-motion probe on platforms where querying the OS
/// setting may block (Linux D-Bus portal). Safe to call multiple times.
pub fn start_os_probe(cx: &mut App) {
    #[cfg(target_os = "linux")]
    {
        if is_test_scheduler(cx) || OS_PROBE_STARTED.swap(true, Ordering::Relaxed) {
            return;
        }
        cx.spawn(async move |cx| {
            let reduced = cx
                .background_executor()
                .spawn(async { os_reduced_motion() })
                .await;
            OS_REDUCED_MOTION.store(reduced, Ordering::Relaxed);
            if reduced {
                let _ = cx.update(|cx| {
                    for handle in cx.windows() {
                        let _ = handle.update(cx, |_, window, _| window.refresh());
                    }
                });
            }
        })
        .detach();
    }
    #[cfg(not(target_os = "linux"))]
    let _ = cx;
}

fn cached_os_reduced_motion(cx: &App) -> bool {
    #[cfg(target_os = "linux")]
    {
        if !OS_PROBE_STARTED.swap(true, Ordering::Relaxed) {
            cx.background_executor()
                .spawn(async {
                    OS_REDUCED_MOTION.store(os_reduced_motion(), Ordering::Relaxed);
                })
                .detach();
        }
        OS_REDUCED_MOTION.load(Ordering::Relaxed)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = cx;
        static CACHED: OnceLock<bool> = OnceLock::new();
        *CACHED.get_or_init(os_reduced_motion)
    }
}

fn is_test_scheduler(cx: &App) -> bool {
    cx.background_executor()
        .scheduler_executor()
        .scheduler()
        .as_test()
        .is_some()
}

/// Returns whether motion should be reduced for `cx`.
///
/// Under GPUI's deterministic test scheduler this reads `cx.reduce_motion()` directly so tests are
/// independent of the host machine's OS animation setting. Outside tests it combines
/// `cx.reduce_motion()` with the cached [`os_reduced_motion`] probe.
pub fn reduced_motion(cx: &App) -> bool {
    if is_test_scheduler(cx) {
        cx.reduce_motion()
    } else {
        cx.reduce_motion() || cached_os_reduced_motion(cx)
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use windows::{
        Win32::UI::WindowsAndMessaging::{
            SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
        },
        core::BOOL,
    };

    pub(super) fn os_reduced_motion() -> bool {
        let mut animations_enabled = BOOL(1);
        // SAFETY: `SPI_GETCLIENTAREAANIMATION` writes one `BOOL` to `pvParam` and ignores
        // `uiParam`; `animations_enabled` is valid and aligned for the duration of the call.
        #[allow(unsafe_code)]
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&mut animations_enabled as *mut BOOL).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        }
        .is_ok();
        ok && !animations_enabled.as_bool()
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::time::Duration;

    use zbus::{Connection, OwnedVariant, block_on, connection::Builder};

    const PORTAL_DEST: &str = "org.freedesktop.portal.Desktop";
    const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
    const PORTAL_SETTINGS: &str = "org.freedesktop.portal.Settings";
    const PROBE_TIMEOUT: Duration = Duration::from_millis(500);

    pub(super) fn os_reduced_motion() -> bool {
        block_on(query_portal()).unwrap_or(false)
    }

    async fn query_portal() -> Option<bool> {
        let conn = Builder::session()
            .method_timeout(PROBE_TIMEOUT)
            .build()
            .await
            .ok()?;

        if let Some(value) = read_setting(&conn, "org.freedesktop.appearance", "reduced-motion")
            .await
            .and_then(unwrap_u32)
        {
            // XDG portal: 0 = no preference, 1 = reduced motion.
            return Some(value == 1);
        }

        if let Some(enabled) =
            read_setting(&conn, "org.gnome.desktop.interface", "enable-animations")
                .await
                .and_then(unwrap_bool)
        {
            return Some(!enabled);
        }

        None
    }

    async fn read_setting(conn: &Connection, namespace: &str, key: &str) -> Option<OwnedVariant> {
        if let Ok(reply) = conn
            .call_method(
                Some(PORTAL_DEST),
                PORTAL_PATH,
                Some(PORTAL_SETTINGS),
                "ReadOne",
                &(namespace, key),
            )
            .await
            && let Ok(value) = reply.body().deserialize::<OwnedVariant>()
        {
            return Some(value);
        }

        let reply = conn
            .call_method(
                Some(PORTAL_DEST),
                PORTAL_PATH,
                Some(PORTAL_SETTINGS),
                "Read",
                &(namespace, key),
            )
            .await
            .ok()?;
        reply.body().deserialize::<OwnedVariant>().ok()
    }

    fn unwrap_u32(variant: OwnedVariant) -> Option<u32> {
        if let Ok(v) = u32::try_from(&variant) {
            return Some(v);
        }
        // Portal Settings `Read` (v1) wraps the inner value in a nested variant.
        if let Ok(inner) = OwnedVariant::try_from(&*variant) {
            return u32::try_from(inner).ok();
        }
        None
    }

    fn unwrap_bool(variant: OwnedVariant) -> Option<bool> {
        if let Ok(v) = bool::try_from(&variant) {
            return Some(v);
        }
        if let Ok(inner) = OwnedVariant::try_from(&*variant) {
            return bool::try_from(inner).ok();
        }
        None
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
mod platform {
    pub(super) fn os_reduced_motion() -> bool {
        false
    }
}
