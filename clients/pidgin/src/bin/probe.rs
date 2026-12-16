//! Live ABI probe against a real `libpurple 2.14` runtime.
//!
//! Usage (Windows 32-bit x86 with Pidgin 2.14 installed):
//!   pidgin-probe <path-to-lobby_pidgin.dll> [pidgin-install-dir]

use std::process::ExitCode;

#[cfg(windows)]
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    path::PathBuf,
};

#[cfg(windows)]
use lobby_pidgin::purple::{PurplePlugin, PurplePluginProtocolInfo};

#[cfg(windows)]
unsafe extern "system" {
    fn LoadLibraryA(lp_lib_file_name: *const c_char) -> *mut c_void;
    fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const c_char) -> *const c_void;
    fn SetDllDirectoryA(lp_path_name: *const c_char) -> c_int;
}

#[cfg(windows)]
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let Some(plugin_path) = args.get(1) else {
        eprintln!("Usage: pidgin-probe <path-to-lobby_pidgin.dll> [pidgin-dir]");
        return ExitCode::from(2);
    };
    let pidgin_dir = args
        .get(2)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)\Pidgin"));
    let gtk_bin = pidgin_dir.join("Gtk").join("bin");
    let libpurple_path = pidgin_dir.join("libpurple.dll");

    // Prepend Gtk\bin and Pidgin dir to PATH so libpurple.dll resolves its MinGW/GLib deps.
    let current_path = std::env::var("PATH").unwrap_or_default();
    let combined = format!(
        "{};{};{}",
        gtk_bin.display(),
        pidgin_dir.display(),
        current_path
    );
    unsafe {
        std::env::set_var("PATH", combined);
        let gtk_c = CString::new(gtk_bin.to_string_lossy().as_ref()).unwrap();
        SetDllDirectoryA(gtk_c.as_ptr());
    }

    let lib_c = CString::new(libpurple_path.to_string_lossy().as_ref()).unwrap();
    let h_purple = unsafe { LoadLibraryA(lib_c.as_ptr()) };
    if h_purple.is_null() {
        eprintln!("Failed to LoadLibraryA({})", libpurple_path.display());
        return ExitCode::from(1);
    }

    macro_rules! sym {
        ($name:literal, $ty:ty) => {{
            let p = unsafe {
                GetProcAddress(
                    h_purple,
                    CStr::from_bytes_with_nul(concat!($name, "\0").as_bytes())
                        .unwrap()
                        .as_ptr(),
                )
            };
            if p.is_null() {
                eprintln!("Missing symbol {} in libpurple.dll", $name);
                return ExitCode::from(1);
            }
            unsafe { std::mem::transmute::<*const c_void, $ty>(p) }
        }};
    }

    let purple_util_set_user_dir = sym!(
        "purple_util_set_user_dir",
        unsafe extern "C" fn(*const c_char)
    );
    let purple_signals_init = sym!("purple_signals_init", unsafe extern "C" fn());
    let purple_plugins_init = sym!("purple_plugins_init", unsafe extern "C" fn());
    let purple_plugin_probe = sym!(
        "purple_plugin_probe",
        unsafe extern "C" fn(*const c_char) -> *mut PurplePlugin
    );
    let purple_plugin_load = sym!(
        "purple_plugin_load",
        unsafe extern "C" fn(*mut PurplePlugin) -> c_int
    );
    let purple_plugin_unload = sym!(
        "purple_plugin_unload",
        unsafe extern "C" fn(*mut PurplePlugin) -> c_int
    );

    let tmp_dir = std::env::temp_dir().join(format!("lobby-pidgin-probe-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp_dir);
    let tmp_c = CString::new(tmp_dir.to_string_lossy().as_ref()).unwrap();
    let plugin_c = CString::new(plugin_path.as_str()).unwrap();

    unsafe {
        purple_util_set_user_dir(tmp_c.as_ptr());
        purple_signals_init();
        purple_plugins_init();

        let plugin = purple_plugin_probe(plugin_c.as_ptr());
        if plugin.is_null() {
            eprintln!("purple_plugin_probe returned NULL for {plugin_path}");
            let _ = std::fs::remove_dir_all(&tmp_dir);
            return ExitCode::from(1);
        }
        let info = (*plugin).info;
        if info.is_null() {
            eprintln!("Probed plugin has NULL info");
            let _ = std::fs::remove_dir_all(&tmp_dir);
            return ExitCode::from(1);
        }
        let id = CStr::from_ptr((*info).id).to_string_lossy();
        let name = CStr::from_ptr((*info).name).to_string_lossy();
        let version = CStr::from_ptr((*info).version).to_string_lossy();
        println!("Probed plugin: id={id} name={name} version={version}");

        if id != "prpl-lobby" || name != "Lobby" {
            eprintln!("Unexpected plugin metadata: id={id}, name={name}");
            let _ = std::fs::remove_dir_all(&tmp_dir);
            return ExitCode::from(1);
        }

        let prpl = (*info).extra_info.cast::<PurplePluginProtocolInfo>();
        if prpl.is_null() || (*prpl).protocol_options.is_null() {
            eprintln!("PRPL info or protocol_options missing");
            let _ = std::fs::remove_dir_all(&tmp_dir);
            return ExitCode::from(1);
        }

        let loaded = purple_plugin_load(plugin);
        if loaded == 0 {
            eprintln!("purple_plugin_load failed");
            let _ = std::fs::remove_dir_all(&tmp_dir);
            return ExitCode::from(1);
        }
        println!("purple_plugin_load: OK");

        // Exercise PRPL callbacks that don't require a live account connection.
        if let Some(list_icon) = (*prpl).list_icon {
            let icon = CStr::from_ptr(list_icon(std::ptr::null_mut(), std::ptr::null_mut()))
                .to_string_lossy();
            println!("list_icon: {icon}");
        }
        if let Some(status_types) = (*prpl).status_types {
            let list = status_types(std::ptr::null_mut());
            assert!(!list.is_null(), "status_types returned NULL");
            println!("status_types: OK");
        }
        if let Some(chat_info) = (*prpl).chat_info {
            let list = chat_info(std::ptr::null_mut());
            assert!(!list.is_null(), "chat_info returned NULL");
            println!("chat_info: OK");
        }
        if let Some(defaults_fn) = (*prpl).chat_info_defaults
            && let Some(get_name_fn) = (*prpl).get_chat_name
        {
            let defaults = defaults_fn(std::ptr::null_mut(), c"Friends".as_ptr());
            assert!(!defaults.is_null(), "chat_info_defaults returned NULL");
            let name_ptr = get_name_fn(defaults);
            let resolved = CStr::from_ptr(name_ptr).to_string_lossy();
            assert_eq!(resolved, "Friends");
            println!("chat_info_defaults + get_chat_name: OK ({resolved})");
        }

        let unloaded = purple_plugin_unload(plugin);
        if unloaded == 0 {
            eprintln!("purple_plugin_unload failed");
            let _ = std::fs::remove_dir_all(&tmp_dir);
            return ExitCode::from(1);
        }
        println!("purple_plugin_unload: OK");
    }

    let _ = std::fs::remove_dir_all(&tmp_dir);
    ExitCode::SUCCESS
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("pidgin-probe is intended for 32-bit Windows Pidgin 2.14 ABI verification.");
    ExitCode::SUCCESS
}
