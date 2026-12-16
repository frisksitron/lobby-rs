//! Focused OpenAPI 3.1 JSON -> Rust code generator for `crates/lobby-protocol/src/generated.rs`.
//!
//! Deterministic, sorted, zero runtime dependencies added to `lobby-protocol`, and fail-closed on
//! any unsupported OpenAPI construct so spec drift never silently generates wrong types.

mod emit_ops;
mod emit_types;
mod ir;

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs,
    io::Write as _,
    path::Path,
    process::{Command, Stdio},
};

use serde_json::Value;

use self::{
    emit_ops::{emit_generated_tests, emit_operations, emit_sse_events},
    emit_types::{emit_branded_scalar, emit_discriminated_union, emit_object, emit_string_enum},
    ir::{
        ParityCase, check_supported_keys, collect_parity_cases, compute_copyable, is_replaced,
        parse_ref, replaced_rust_path,
    },
};

/// Hand-written validated/secret primitives kept in `lobby-protocol` and referenced by schema name.
/// Tuple: `(openapi_schema_name, rust_type_path, is_copy)`.
pub(super) const REPLACED_TYPES: &[(&str, &str, bool)] = &[
    // Secrets (`secret.rs` and `voice.rs`)
    ("AccessToken", "crate::AccessToken", false),
    ("RefreshToken", "crate::RefreshToken", false),
    ("MagicChallenge", "crate::MagicChallenge", false),
    ("MagicCode", "crate::MagicCode", false),
    ("JoinTicket", "crate::JoinTicket", false),
    ("WaitToken", "crate::WaitToken", false),
    ("Sdp", "crate::Sdp", false),
    // Validated IDs (`ids.rs` and `drawing.rs`)
    ("UserId", "crate::UserId", false),
    ("AccessRequestId", "crate::AccessRequestId", false),
    ("BlobId", "crate::BlobId", false),
    ("LobbyInstanceId", "crate::LobbyInstanceId", false),
    ("ConnId", "crate::ConnId", false),
    ("Nonce", "crate::Nonce", false),
    ("SendNonce", "crate::SendNonce", false),
    ("MessageId", "crate::MessageId", true),
    ("ChatCursor", "crate::ChatCursor", true),
    ("VoiceSessionId", "crate::VoiceSessionId", true),
    ("OfferRev", "crate::OfferRev", true),
    ("ShareId", "crate::ShareId", true),
    ("DrawingEpoch", "crate::DrawingEpoch", true),
    ("StrokeId", "crate::StrokeId", true),
    ("NonZeroU32", "std::num::NonZeroU32", true),
    // Validated values, enums & time (`values.rs`, `encoder.rs`, `time.rs`)
    ("UnixMs", "crate::UnixMs", true),
    ("Email", "crate::Email", false),
    ("Username", "crate::Username", false),
    ("EmoteName", "crate::EmoteName", false),
    ("SevenTvId", "crate::SevenTvId", false),
    ("RequestLabel", "crate::RequestLabel", false),
    ("Presence", "crate::Presence", true),
    ("Quality", "crate::Quality", true),
];

/// Large union/event variants boxed so `clippy::large_enum_variant` passes without allows.
pub(super) const BOXED_VARIANTS: &[(&str, &str)] =
    &[("ChatEvent", "created"), ("SseEvent", "ready")];

/// Struct fields boxed to keep hot DTOs compact.
pub(super) const BOXED_FIELDS: &[(&str, &str)] = &[("Message", "replyTo")];

pub const SPEC_REL_PATH: &str = "spec/generated/openapi.json";
pub const OUTPUT_REL_PATH: &str = "crates/lobby-protocol/src/generated.rs";

pub fn run(workspace: &Path) -> Result<String, String> {
    let spec_path = workspace.join(SPEC_REL_PATH);
    let spec_json = fs::read_to_string(&spec_path)
        .map_err(|e| format!("cannot read {}: {e}", spec_path.display()))?;
    let rendered = render_formatted(&spec_json)?;
    let out_path = workspace.join(OUTPUT_REL_PATH);
    fs::write(&out_path, &rendered)
        .map_err(|e| format!("cannot write {}: {e}", out_path.display()))?;
    Ok(format!("wrote {}", out_path.display()))
}

pub fn render_formatted(spec_json: &str) -> Result<String, String> {
    let raw = generate(spec_json)?;
    rustfmt(&raw)
}

fn rustfmt(source: &str) -> Result<String, String> {
    let mut child = Command::new("rustfmt")
        .args(["--edition", "2024", "--emit", "stdout"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot spawn rustfmt: {e}"))?;
    {
        let stdin = child.stdin.as_mut().ok_or("rustfmt stdin unavailable")?;
        stdin
            .write_all(source.as_bytes())
            .map_err(|e| format!("writing to rustfmt stdin failed: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("waiting on rustfmt failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "rustfmt failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    String::from_utf8(out.stdout).map_err(|e| format!("rustfmt produced non-UTF-8: {e}"))
}

pub fn generate(spec_json: &str) -> Result<String, String> {
    let doc: Value = serde_json::from_str(spec_json).map_err(|e| format!("invalid JSON: {e}"))?;
    let version = doc
        .get("openapi")
        .and_then(Value::as_str)
        .ok_or("missing top-level `openapi` version")?;
    if !version.starts_with("3.1.") {
        return Err(format!("expected OpenAPI 3.1.x, found `{version}`"));
    }
    let schemas = doc
        .pointer("/components/schemas")
        .and_then(Value::as_object)
        .ok_or("missing /components/schemas")?;
    let paths = doc
        .get("paths")
        .and_then(Value::as_object)
        .ok_or("missing /paths")?;

    let sorted: BTreeMap<&str, &Value> = schemas.iter().map(|(k, v)| (k.as_str(), v)).collect();

    let mut union_members: BTreeSet<&str> = BTreeSet::new();
    for (name, schema) in &sorted {
        if let Some(disc) = schema.get("discriminator") {
            let mapping = disc
                .get("mapping")
                .and_then(Value::as_object)
                .ok_or_else(|| format!("{name}: discriminator missing mapping"))?;
            for target in mapping.values() {
                let target_name =
                    parse_ref(target.as_str().ok_or_else(|| {
                        format!("{name}: discriminator mapping value not string")
                    })?)?;
                union_members.insert(target_name);
            }
        }
    }

    let copyable = compute_copyable(&sorted, &union_members)?;

    let mut out = String::new();
    writeln!(
        out,
        "// Generated from `{SPEC_REL_PATH}` by `cargo xtask gen-protocol`. Do not edit by hand."
    )
    .unwrap();
    writeln!(out).unwrap();
    writeln!(out, "use std::{{borrow::Borrow, fmt, ops::Deref}};").unwrap();
    writeln!(out).unwrap();
    writeln!(out, "use serde::{{Deserialize, Serialize}};").unwrap();

    let mut generated_secrets: Vec<String> = Vec::new();
    let mut scalar_parity_cases: Vec<ParityCase> = Vec::new();

    for (name, schema) in &sorted {
        let obj = schema
            .as_object()
            .ok_or_else(|| format!("{name}: schema is not an object"))?;
        if let Some(rust_path) = replaced_rust_path(name) {
            collect_parity_cases(name, rust_path, obj, &mut scalar_parity_cases)?;
            continue;
        }
        if union_members.contains(name) || *name == "SseEvents" {
            continue;
        }
        check_supported_keys(name, obj)?;
    }

    let has_generated_secret = sorted.iter().any(|(name, schema)| {
        !is_replaced(name)
            && !union_members.contains(name)
            && *name != "SseEvents"
            && schema.get("type").and_then(Value::as_str) == Some("string")
            && schema.get("format").and_then(Value::as_str) == Some("password")
    });
    if has_generated_secret {
        writeln!(out, "use zeroize::Zeroize as _;").unwrap();
    }
    writeln!(out).unwrap();

    for (name, schema) in &sorted {
        if is_replaced(name) || union_members.contains(name) || *name == "SseEvents" {
            continue;
        }
        let obj = schema.as_object().unwrap();
        if obj.contains_key("oneOf") {
            emit_discriminated_union(&mut out, name, obj, &sorted, &copyable)?;
        } else if obj.get("enum").is_some() {
            emit_string_enum(&mut out, name, obj)?;
        } else if obj.get("type").and_then(Value::as_str) == Some("object") {
            emit_object(&mut out, name, obj, &copyable)?;
        } else if matches!(
            obj.get("type").and_then(Value::as_str),
            Some("string" | "integer")
        ) {
            if emit_branded_scalar(&mut out, name, obj)? {
                generated_secrets.push((*name).to_owned());
            }
        } else {
            return Err(format!("{name}: unsupported schema shape: {schema}"));
        }
    }

    if let Some(sse_schema) = sorted.get("SseEvents") {
        emit_sse_events(&mut out, sse_schema)?;
    }

    emit_operations(&mut out, paths)?;
    emit_generated_tests(&mut out, &generated_secrets, &scalar_parity_cases);

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fails_closed_on_unsupported_keyword() {
        let spec = r#"{
            "openapi": "3.1.0",
            "paths": {},
            "components": {
                "schemas": {
                    "Bad": {
                        "type": "object",
                        "additionalProperties": false
                    }
                }
            }
        }"#;
        let err = generate(spec).unwrap_err();
        assert!(err.contains("additionalProperties"), "{err}");
    }

    #[test]
    fn supports_ref_with_sibling_description() {
        let spec = r##"{
            "openapi": "3.1.0",
            "paths": {},
            "components": {
                "schemas": {
                    "Holder": {
                        "type": "object",
                        "required": ["owner"],
                        "properties": {
                            "owner": {
                                "$ref": "#/components/schemas/UserId",
                                "description": "The Lobby owner."
                            }
                        }
                    }
                }
            }
        }"##;
        let code = generate(spec).unwrap();
        assert!(code.contains("/// The Lobby owner."));
        assert!(code.contains("pub owner: crate::UserId,"));
    }

    #[test]
    fn output_is_deterministic() {
        let spec = r#"{
            "openapi": "3.1.0",
            "paths": {},
            "components": {
                "schemas": {
                    "B": { "type": "string" },
                    "A": { "type": "string", "format": "password" }
                }
            }
        }"#;
        assert_eq!(generate(spec).unwrap(), generate(spec).unwrap());
    }
}
