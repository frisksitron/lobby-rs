//! `cargo xtask check-spec`: verifies `spec/generated/openapi.json` matches the TypeSpec sources
//! (when `tsp` is installed, mandatory in CI/release), type-checks every `spec/src/*.tsp` file,
//! and verifies `crates/lobby-protocol/src/generated.rs` has zero drift from `openapi.json`.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use crate::gen_protocol::{self, OUTPUT_REL_PATH, SPEC_REL_PATH};

pub fn check(workspace: &Path) -> Result<Vec<String>, String> {
    let require_tsp =
        std::env::var_os("CI").is_some() || std::env::var_os("LOBBY_REQUIRE_TSP").is_some();
    check_with(workspace, require_tsp)
}

/// Strict check used by `cargo xtask release`: fails if `tsp` is not installed.
pub fn check_strict(workspace: &Path) -> Result<Vec<String>, String> {
    check_with(workspace, true)
}

fn check_with(workspace: &Path, require_tsp: bool) -> Result<Vec<String>, String> {
    let mut findings = Vec::new();

    let spec_dir = workspace.join("spec");
    let openapi_path = workspace.join(SPEC_REL_PATH);
    let openapi_json = fs::read_to_string(&openapi_path)
        .map_err(|e| format!("cannot read {}: {e}", openapi_path.display()))?;

    // 1. Check TypeSpec sources if `tsp` is available (mandatory in CI and release preflight).
    match find_tsp(&spec_dir) {
        Some(tsp) => {
            check_typespec(workspace, &spec_dir, &tsp, &openapi_json, &mut findings)?;
        }
        None if require_tsp => {
            findings.push(
                "TypeSpec compiler (`spec/node_modules/.bin/tsp`) is missing; run `npm ci` in `spec/`"
                    .to_owned(),
            );
        }
        None => {
            eprintln!(
                "check-spec: skipping tsp compile (spec/node_modules not installed; run `npm ci` in `spec/`)"
            );
        }
    }

    // 2. Regenerate `crates/lobby-protocol/src/generated.rs` and verify zero diff.
    let expected = gen_protocol::render_formatted(&openapi_json)?;
    let output_path = workspace.join(OUTPUT_REL_PATH);
    match fs::read_to_string(&output_path) {
        Ok(actual) if normalize_newlines(&actual) == normalize_newlines(&expected) => {}
        Ok(_) => findings.push(format!(
            "{OUTPUT_REL_PATH} is out of date with {SPEC_REL_PATH}; run `cargo xtask gen-protocol`"
        )),
        Err(e) => findings.push(format!("cannot read {}: {e}", output_path.display())),
    }

    Ok(findings)
}

fn find_tsp(spec_dir: &Path) -> Option<PathBuf> {
    let bin = if cfg!(windows) {
        spec_dir.join("node_modules/.bin/tsp.cmd")
    } else {
        spec_dir.join("node_modules/.bin/tsp")
    };
    bin.is_file().then_some(bin)
}

fn check_typespec(
    workspace: &Path,
    spec_dir: &Path,
    tsp: &Path,
    committed_openapi: &str,
    findings: &mut Vec<String>,
) -> Result<(), String> {
    // Type-check every `.tsp` file in `spec/src/`, including per-flow files not yet imported
    // into `main.tsp`.
    let src_dir = spec_dir.join("src");
    let mut tsp_files: Vec<PathBuf> = fs::read_dir(&src_dir)
        .map_err(|e| format!("cannot read {}: {e}", src_dir.display()))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("tsp"))
        .collect();
    tsp_files.sort();

    for file in &tsp_files {
        let out = Command::new(tsp)
            .args(["compile", "--no-emit"])
            .arg(file)
            .current_dir(spec_dir)
            .output()
            .map_err(|e| format!("cannot run tsp: {e}"))?;
        if !out.status.success() {
            let rel = file.strip_prefix(workspace).unwrap_or(file);
            findings.push(format!(
                "tsp type-check failed for {}:\n{}{}",
                rel.display(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr),
            ));
        }
    }

    // Compile `src/main.tsp` into a scratch folder inside `target/check-spec` and diff against
    // the committed `spec/generated/openapi.json`.
    let scratch_dir = crate::target_dir(workspace).join("check-spec");
    let _ = fs::remove_dir_all(&scratch_dir);
    fs::create_dir_all(&scratch_dir)
        .map_err(|e| format!("cannot create {}: {e}", scratch_dir.display()))?;

    let out = Command::new(tsp)
        .args([
            "compile",
            "src/main.tsp",
            "--option",
            &format!(
                "@typespec/openapi3.emitter-output-dir={}",
                scratch_dir.display()
            ),
        ])
        .current_dir(spec_dir)
        .output()
        .map_err(|e| format!("cannot run tsp compile: {e}"))?;
    if !out.status.success() {
        findings.push(format!(
            "tsp compile src/main.tsp failed:\n{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        ));
        return Ok(());
    }

    let generated_path = scratch_dir.join("openapi.json");
    let generated = fs::read_to_string(&generated_path)
        .map_err(|e| format!("cannot read {}: {e}", generated_path.display()))?;
    if normalize_newlines(&generated) != normalize_newlines(committed_openapi) {
        findings.push(format!(
            "{SPEC_REL_PATH} is out of date with spec/src/*.tsp; run `npm run compile` in `spec/`"
        ));
    }
    let _ = fs::remove_dir_all(&scratch_dir);
    Ok(())
}

fn normalize_newlines(s: &str) -> String {
    s.replace("\r\n", "\n")
}
