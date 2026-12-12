//! The Lobby desktop app. GPUI lives only in this crate.

pub mod appearance;
pub mod assets;
pub mod auth;
#[cfg(feature = "automation")]
pub mod automation;
pub mod clipboard;
mod commands;
pub mod components;
pub mod files;
pub mod fonts;
pub mod frame_probe;
pub mod gallery;
pub mod hand_over;
pub mod host;
pub mod host_env;
pub mod in_window;
pub mod issues;
pub mod links;
pub mod lobbies;
pub mod lobby_icons;
pub mod lobby_view;
pub mod logging;
pub mod os_toasts;
pub mod runtime;
pub mod scale;
pub mod session_entity;
pub mod settings;
pub mod shell;
pub mod ui;
pub mod updates;
pub mod window_bounds;

pub use host_env::HostEnv;
pub use runtime::TokioRuntime;
pub use session_entity::{SessionEntity, SessionUiEvent};
pub use shell::{Exit, QuitState, Route, RouteName, Shell, ShellDeps, SwitchTarget};

#[cfg(any(all(target_os = "linux", target_env = "gnu"), test))]
const HEAP_TRIM_MIN_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod linux_malloc {
    use std::{
        ffi::c_int,
        sync::Mutex,
        time::{Duration, Instant},
    };

    /// glibc `<malloc.h>` parameter capping the number of heap arenas.
    const M_ARENA_MAX: c_int = -8;

    static LAST_TRIM: Mutex<Option<Instant>> = Mutex::new(None);

    #[allow(unsafe_code)]
    unsafe extern "C" {
        fn mallopt(param: c_int, value: c_int) -> c_int;
        fn malloc_trim(pad: usize) -> c_int;
    }

    pub(super) fn limit_arenas() {
        // SAFETY: `mallopt(M_ARENA_MAX, 1)` takes scalar integers with no pointers and runs once
        // at process startup before Tokio or GPUI spawn worker threads.
        #[allow(unsafe_code)]
        unsafe {
            let _ = mallopt(M_ARENA_MAX, 1);
        }
    }

    pub(super) fn trim_debounced(min_interval: Duration) {
        if super::should_trim_now(&LAST_TRIM, Instant::now(), min_interval) {
            // SAFETY: `malloc_trim(0)` takes a scalar byte count and is thread-safe in glibc.
            #[allow(unsafe_code)]
            unsafe {
                let _ = malloc_trim(0);
            }
        }
    }
}

#[cfg(any(all(target_os = "linux", target_env = "gnu"), test))]
fn should_trim_now(
    last: &std::sync::Mutex<Option<std::time::Instant>>,
    now: std::time::Instant,
    min_interval: std::time::Duration,
) -> bool {
    let mut guard = last.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(prev) = *guard
        && now.saturating_duration_since(prev) < min_interval
    {
        return false;
    }
    *guard = Some(now);
    true
}

/// Tunes the process allocator before Tokio and GPUI spin up their thread pools.
///
/// On glibc Linux this caps malloc arenas to one (`M_ARENA_MAX = 1`) so worker threads do not each
/// retain separate heap arenas after transient media bursts. No-op elsewhere.
pub fn tune_allocator() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    linux_malloc::limit_arenas();
}

/// Returns freed heap pages to the OS at most once per debounce interval.
///
/// Calls glibc `malloc_trim(0)` on Linux after heavy media/share teardown or window hide, and is a
/// no-op elsewhere.
pub fn trim_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    linux_malloc::trim_debounced(HEAP_TRIM_MIN_INTERVAL);
}

#[cfg(test)]
mod allocator_tests {
    use std::{
        sync::Mutex,
        time::{Duration, Instant},
    };

    use super::{HEAP_TRIM_MIN_INTERVAL, should_trim_now};

    #[test]
    fn heap_trim_debounce_allows_first_then_respects_interval() {
        let last = Mutex::new(None);
        let t0 = Instant::now();
        assert!(should_trim_now(&last, t0, HEAP_TRIM_MIN_INTERVAL));
        assert!(!should_trim_now(
            &last,
            t0 + Duration::from_secs(1),
            HEAP_TRIM_MIN_INTERVAL
        ));
        assert!(should_trim_now(
            &last,
            t0 + HEAP_TRIM_MIN_INTERVAL,
            HEAP_TRIM_MIN_INTERVAL
        ));
    }
}
