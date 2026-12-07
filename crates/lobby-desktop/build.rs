fn main() {
    let windows = std::env::var("TARGET").is_ok_and(|t| t.ends_with("windows-msvc"));
    // A debug build lays out deep element trees (such as a Message with a nested list) past
    // Windows' 1 MiB main-thread stack.
    if windows {
        println!("cargo:rustc-link-arg-bin=lobby=/STACK:8388608");
    }
    #[cfg(windows)]
    if windows {
        // GPUI loads icon resource 1 for the window class (the tray loads it too), and gpui-fast
        // expects the host to embed the application manifest (PerMonitorV2, SegmentHeap,
        // Common-Controls v6). Embedding into every target keeps examples, tests and benches
        // DPI-aware just like `lobby`.
        let rc = "../../packaging/windows/lobby.rc";
        println!("cargo:rerun-if-changed={rc}");
        println!("cargo:rerun-if-changed=../../packaging/windows/lobby.ico");
        println!("cargo:rerun-if-changed=../../packaging/windows/lobby.manifest");
        embed_resource::compile_for_everything(rc, embed_resource::NONE)
            .manifest_required()
            .unwrap();
    }
}
