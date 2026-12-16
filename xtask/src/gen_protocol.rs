//! Focused OpenAPI 3.1 JSON -> Rust code generator for `crates/lobby-protocol/src/generated.rs`.
//!
//! Deterministic, sorted, zero runtime dependencies added to `lobby-protocol`, and fail-closed on
//! any unsupported OpenAPI construct so spec drift never silently generates wrong types.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs,
    io::Write as _,
    path::Path,
    process::{Command, Stdio},
};

use serde_json::{Map, Value};

/// Hand-written validated/secret primitives kept in `lobby-protocol` and referenced by schema name.
/// Tuple: `(openapi_schema_name, rust_type_path, is_copy)`.
const REPLACED_TYPES: &[(&str, &str, bool)] = &[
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
const BOXED_VARIANTS: &[(&str, &str)] = &[("ChatEvent", "created"), ("SseEvent", "ready")];

/// Struct fields boxed to keep hot DTOs compact.
const BOXED_FIELDS: &[(&str, &str)] = &[("Message", "replyTo")];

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

    // Discriminated union member models are flattened into their parent enum rather than emitted
    // as standalone structs.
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
    writeln!(out, "use std::fmt;").unwrap();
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

    // Only import `zeroize` when at least one generated `@secret` scalar exists.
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

struct ParityCase {
    schema_name: String,
    rust_path: &'static str,
    valid: Vec<Value>,
    invalid: Vec<Value>,
}

fn collect_parity_cases(
    name: &str,
    rust_path: &'static str,
    obj: &Map<String, Value>,
    out: &mut Vec<ParityCase>,
) -> Result<(), String> {
    let valid = match obj.get("x-lobby-examples-valid") {
        Some(v) => v
            .as_array()
            .ok_or_else(|| format!("{name}: x-lobby-examples-valid must be an array"))?
            .clone(),
        None => Vec::new(),
    };
    let invalid = match obj.get("x-lobby-examples-invalid") {
        Some(v) => v
            .as_array()
            .ok_or_else(|| format!("{name}: x-lobby-examples-invalid must be an array"))?
            .clone(),
        None => Vec::new(),
    };
    if !valid.is_empty() || !invalid.is_empty() {
        out.push(ParityCase {
            schema_name: name.to_owned(),
            rust_path,
            valid,
            invalid,
        });
    }
    Ok(())
}

fn check_supported_keys(name: &str, obj: &Map<String, Value>) -> Result<(), String> {
    const ALLOWED: &[&str] = &[
        "type",
        "format",
        "pattern",
        "minimum",
        "maximum",
        "minLength",
        "maxLength",
        "properties",
        "required",
        "enum",
        "oneOf",
        "discriminator",
        "description",
        "items",
        "x-lobby-extensible",
        "x-lobby-examples-valid",
        "x-lobby-examples-invalid",
    ];
    for key in obj.keys() {
        if !ALLOWED.contains(&key.as_str()) {
            return Err(format!(
                "{name}: unsupported OpenAPI schema keyword `{key}`"
            ));
        }
    }
    Ok(())
}

fn check_supported_prop_keys(
    parent: &str,
    field: &str,
    obj: &Map<String, Value>,
) -> Result<(), String> {
    const ALLOWED: &[&str] = &[
        "$ref",
        "type",
        "format",
        "pattern",
        "minimum",
        "maximum",
        "items",
        "enum",
        "default",
        "description",
    ];
    for key in obj.keys() {
        if !ALLOWED.contains(&key.as_str()) {
            return Err(format!(
                "{parent}.{field}: unsupported property schema keyword `{key}`"
            ));
        }
    }
    Ok(())
}

fn is_replaced(name: &str) -> bool {
    REPLACED_TYPES.iter().any(|(n, _, _)| n == &name)
}

fn replaced_rust_path(name: &str) -> Option<&'static str> {
    REPLACED_TYPES
        .iter()
        .find(|(n, _, _)| n == &name)
        .map(|(_, path, _)| *path)
}

fn parse_ref(s: &str) -> Result<&str, String> {
    s.strip_prefix("#/components/schemas/")
        .ok_or_else(|| format!("unsupported $ref `{s}`"))
}

fn compute_copyable(
    sorted: &BTreeMap<&str, &Value>,
    union_members: &BTreeSet<&str>,
) -> Result<BTreeSet<String>, String> {
    let mut copy: BTreeSet<String> = BTreeSet::new();
    for (name, _, is_copy) in REPLACED_TYPES {
        if *is_copy {
            copy.insert((*name).to_owned());
        }
    }
    for (name, schema) in sorted {
        if is_replaced(name) {
            continue;
        }
        let ty = schema.get("type").and_then(Value::as_str);
        if schema.get("enum").is_some() || ty == Some("integer") {
            copy.insert((*name).to_owned());
        }
    }
    loop {
        let before = copy.len();
        for (name, schema) in sorted {
            if is_replaced(name) || copy.contains(*name) || *name == "SseEvents" {
                continue;
            }
            if schema.get("oneOf").is_some() {
                let Some(disc) = schema.get("discriminator").and_then(Value::as_object) else {
                    continue;
                };
                let tag_prop = disc
                    .get("propertyName")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let Some(mapping) = disc.get("mapping").and_then(Value::as_object) else {
                    continue;
                };
                let all_copy = mapping.iter().all(|(tag, target)| {
                    if BOXED_VARIANTS.contains(&(name, tag.as_str())) {
                        return false;
                    }
                    let Some(m_name) = target.as_str().and_then(|s| parse_ref(s).ok()) else {
                        return false;
                    };
                    let Some(m_props) = sorted
                        .get(m_name)
                        .and_then(|v| v.get("properties"))
                        .and_then(Value::as_object)
                    else {
                        return false;
                    };
                    m_props
                        .iter()
                        .filter(|(k, _)| k.as_str() != tag_prop)
                        .all(|(_, prop)| field_is_copy(prop, &copy))
                });
                if all_copy {
                    copy.insert((*name).to_owned());
                }
            } else if schema.get("type").and_then(Value::as_str) == Some("object")
                && !union_members.contains(name)
            {
                let props = schema.get("properties").and_then(Value::as_object);
                let all_copy = props.is_none_or(|p| {
                    p.iter().all(|(field, prop)| {
                        !BOXED_FIELDS.contains(&(name, field.as_str()))
                            && field_is_copy(prop, &copy)
                    })
                });
                if all_copy {
                    copy.insert((*name).to_owned());
                }
            }
        }
        if copy.len() == before {
            break;
        }
    }
    Ok(copy)
}

fn field_is_copy(schema: &Value, copy: &BTreeSet<String>) -> bool {
    if let Some(r) = schema.get("$ref").and_then(Value::as_str) {
        return parse_ref(r).is_ok_and(|n| copy.contains(n));
    }
    matches!(
        schema.get("type").and_then(Value::as_str),
        Some("boolean" | "integer")
    )
}

/// Returns `true` if the emitted scalar is a `@secret` type.
fn emit_branded_scalar(
    out: &mut String,
    name: &str,
    obj: &Map<String, Value>,
) -> Result<bool, String> {
    emit_doc(out, "", obj.get("description").and_then(Value::as_str));
    let ty = obj.get("type").and_then(Value::as_str).unwrap();
    let format = obj.get("format").and_then(Value::as_str);

    if ty == "string" && format == Some("password") {
        writeln!(
            out,
            "#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]"
        )
        .unwrap();
        writeln!(out, "#[serde(transparent)]").unwrap();
        writeln!(out, "pub struct {name}(String);").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "impl {name} {{").unwrap();
        writeln!(out, "    pub fn new(value: impl Into<String>) -> Self {{").unwrap();
        writeln!(out, "        Self(value.into())").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "    pub fn expose(&self) -> &str {{").unwrap();
        writeln!(out, "        &self.0").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "impl Drop for {name} {{").unwrap();
        writeln!(out, "    fn drop(&mut self) {{").unwrap();
        writeln!(out, "        self.0.zeroize();").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "impl fmt::Debug for {name} {{").unwrap();
        writeln!(
            out,
            "    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {{"
        )
        .unwrap();
        writeln!(out, "        f.write_str(\"{name}(***)\")").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
        return Ok(true);
    }

    if ty == "string" {
        if let Some(f) = format {
            return Err(format!("{name}: unsupported string format `{f}`"));
        }
        writeln!(
            out,
            "#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]"
        )
        .unwrap();
        writeln!(out, "#[serde(transparent)]").unwrap();
        writeln!(out, "pub struct {name}(Box<str>);").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "impl {name} {{").unwrap();
        writeln!(out, "    pub fn new(value: impl Into<Box<str>>) -> Self {{").unwrap();
        writeln!(out, "        Self(value.into())").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "    pub fn as_str(&self) -> &str {{").unwrap();
        writeln!(out, "        &self.0").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "impl fmt::Display for {name} {{").unwrap();
        writeln!(
            out,
            "    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {{"
        )
        .unwrap();
        writeln!(out, "        f.write_str(&self.0)").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
        return Ok(false);
    }

    let rust_int = integer_type(name, format)?;
    writeln!(
        out,
        "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]"
    )
    .unwrap();
    writeln!(out, "#[serde(transparent)]").unwrap();
    writeln!(out, "pub struct {name}(pub {rust_int});").unwrap();
    writeln!(out).unwrap();
    writeln!(out, "impl {name} {{").unwrap();
    writeln!(out, "    pub const fn new(value: {rust_int}) -> Self {{").unwrap();
    writeln!(out, "        Self(value)").unwrap();
    writeln!(out, "    }}").unwrap();
    writeln!(out).unwrap();
    writeln!(out, "    pub const fn get(self) -> {rust_int} {{").unwrap();
    writeln!(out, "        self.0").unwrap();
    writeln!(out, "    }}").unwrap();
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();
    writeln!(out, "impl fmt::Display for {name} {{").unwrap();
    writeln!(
        out,
        "    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {{"
    )
    .unwrap();
    writeln!(out, "        write!(f, \"{{}}\", self.0)").unwrap();
    writeln!(out, "    }}").unwrap();
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();
    Ok(false)
}

fn emit_string_enum(out: &mut String, name: &str, obj: &Map<String, Value>) -> Result<(), String> {
    emit_doc(out, "", obj.get("description").and_then(Value::as_str));
    let extensible = obj
        .get("x-lobby-extensible")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let variants = obj
        .get("enum")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{name}: enum is not an array"))?;

    writeln!(
        out,
        "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]"
    )
    .unwrap();
    writeln!(out, "pub enum {name} {{").unwrap();
    for v in variants {
        let wire = v
            .as_str()
            .ok_or_else(|| format!("{name}: non-string enum variant"))?;
        let ident = to_pascal_case(wire);
        writeln!(out, "    #[serde(rename = \"{wire}\")]").unwrap();
        writeln!(out, "    {ident},").unwrap();
    }
    if extensible {
        writeln!(out, "    #[serde(other)]").unwrap();
        writeln!(out, "    Unknown,").unwrap();
    }
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();
    Ok(())
}

fn emit_object(
    out: &mut String,
    name: &str,
    obj: &Map<String, Value>,
    copyable: &BTreeSet<String>,
) -> Result<(), String> {
    emit_doc(out, "", obj.get("description").and_then(Value::as_str));
    let props = obj.get("properties").and_then(Value::as_object);
    let required: BTreeSet<&str> = obj
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let is_empty_or_all_optional = required.is_empty();
    let copy_attr = if copyable.contains(name) {
        "Copy, "
    } else {
        ""
    };
    let default_attr = if is_empty_or_all_optional {
        "Default, "
    } else {
        ""
    };
    writeln!(
        out,
        "#[derive(Debug, Clone, {copy_attr}{default_attr}PartialEq, Eq, Serialize, Deserialize)]"
    )
    .unwrap();
    if props.is_some_and(|p| !p.is_empty()) {
        writeln!(out, "#[serde(rename_all = \"camelCase\")]").unwrap();
    }

    writeln!(out, "pub struct {name} {{").unwrap();
    if let Some(props) = props {
        for (field_name, field_schema) in props {
            let prop_obj = field_schema
                .as_object()
                .ok_or_else(|| format!("{name}.{field_name}: property is not an object"))?;
            check_supported_prop_keys(name, field_name, prop_obj)?;
            emit_doc(
                out,
                "    ",
                field_schema.get("description").and_then(Value::as_str),
            );
            let is_req = required.contains(field_name.as_str());
            let mut rust_ty = resolve_type(name, field_name, field_schema)?;
            let is_boxed = BOXED_FIELDS.contains(&(name, field_name.as_str()));
            if is_boxed {
                rust_ty = format!("Box<{rust_ty}>");
            }
            let snake = to_snake_case(field_name);
            if !is_req {
                let default_false =
                    rust_ty == "bool" && field_schema.get("default") == Some(&Value::Bool(false));
                if default_false {
                    writeln!(
                        out,
                        "    #[serde(default, skip_serializing_if = \"std::ops::Not::not\")]"
                    )
                    .unwrap();
                    writeln!(out, "    pub {snake}: bool,").unwrap();
                } else if rust_ty.starts_with("Vec<") {
                    writeln!(
                        out,
                        "    #[serde(default, skip_serializing_if = \"Vec::is_empty\")]"
                    )
                    .unwrap();
                    writeln!(out, "    pub {snake}: {rust_ty},").unwrap();
                } else {
                    writeln!(
                        out,
                        "    #[serde(default, skip_serializing_if = \"Option::is_none\")]"
                    )
                    .unwrap();
                    writeln!(out, "    pub {snake}: Option<{rust_ty}>,").unwrap();
                }
            } else {
                writeln!(out, "    pub {snake}: {rust_ty},").unwrap();
            }
        }
    }
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();
    Ok(())
}

fn emit_discriminated_union(
    out: &mut String,
    name: &str,
    obj: &Map<String, Value>,
    sorted: &BTreeMap<&str, &Value>,
    copyable: &BTreeSet<String>,
) -> Result<(), String> {
    emit_doc(out, "", obj.get("description").and_then(Value::as_str));
    let extensible = obj
        .get("x-lobby-extensible")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let disc = obj
        .get("discriminator")
        .and_then(Value::as_object)
        .ok_or_else(|| format!("{name}: oneOf missing discriminator"))?;
    let tag_prop = disc
        .get("propertyName")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{name}: discriminator missing propertyName"))?;
    let mapping = disc
        .get("mapping")
        .and_then(Value::as_object)
        .ok_or_else(|| format!("{name}: discriminator missing mapping"))?;

    let mut ordered_variants: BTreeMap<&str, &str> = BTreeMap::new();
    for (tag, target) in mapping {
        let target_name = parse_ref(
            target
                .as_str()
                .ok_or_else(|| format!("{name}: mapping target not string"))?,
        )?;
        ordered_variants.insert(tag.as_str(), target_name);
    }

    let copy_attr = if copyable.contains(name) {
        "Copy, "
    } else {
        ""
    };
    if !extensible {
        writeln!(
            out,
            "#[derive(Debug, Clone, {copy_attr}PartialEq, Eq, Serialize, Deserialize)]"
        )
        .unwrap();
    } else {
        writeln!(
            out,
            "#[derive(Debug, Clone, {copy_attr}PartialEq, Eq, Serialize)]"
        )
        .unwrap();
    }
    writeln!(out, "#[serde(tag = \"{tag_prop}\")]").unwrap();
    writeln!(out, "pub enum {name} {{").unwrap();

    for (tag, member_name) in &ordered_variants {
        let member = sorted
            .get(member_name)
            .and_then(|v| v.as_object())
            .ok_or_else(|| format!("{name}: missing member schema `{member_name}`"))?;
        let props = member
            .get("properties")
            .and_then(Value::as_object)
            .ok_or_else(|| format!("{member_name}: missing properties"))?;
        let required: BTreeSet<&str> = member
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();

        let variant_ident = to_pascal_case(tag);
        let is_boxed = BOXED_VARIANTS.contains(&(name, *tag));
        let payload_fields: Vec<(&String, &Value)> = props
            .iter()
            .filter(|(k, _)| k.as_str() != tag_prop)
            .collect();

        if payload_fields.is_empty() {
            writeln!(out, "    #[serde(rename = \"{tag}\")]").unwrap();
            writeln!(out, "    {variant_ident},").unwrap();
            continue;
        }

        writeln!(
            out,
            "    #[serde(rename = \"{tag}\", rename_all = \"camelCase\")]"
        )
        .unwrap();
        writeln!(out, "    {variant_ident} {{").unwrap();
        for (field_name, field_schema) in payload_fields {
            let prop_obj = field_schema
                .as_object()
                .ok_or_else(|| format!("{member_name}.{field_name}: property is not an object"))?;
            check_supported_prop_keys(member_name, field_name, prop_obj)?;
            let is_req = required.contains(field_name.as_str());
            let mut rust_ty = resolve_type(member_name, field_name, field_schema)?;
            if is_boxed {
                rust_ty = format!("Box<{rust_ty}>");
            }
            let snake = to_snake_case(field_name);
            if !is_req {
                writeln!(
                    out,
                    "        #[serde(default, skip_serializing_if = \"Option::is_none\")]"
                )
                .unwrap();
                writeln!(out, "        {snake}: Option<{rust_ty}>,").unwrap();
            } else {
                writeln!(out, "        {snake}: {rust_ty},").unwrap();
            }
        }
        writeln!(out, "    }},").unwrap();
    }

    if extensible {
        writeln!(out, "    Unknown,").unwrap();
    }
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();

    if extensible {
        writeln!(out, "impl<'de> Deserialize<'de> for {name} {{").unwrap();
        writeln!(
            out,
            "    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {{"
        )
        .unwrap();
        writeln!(
            out,
            "        let raw = serde_json::Value::deserialize(deserializer)?;"
        )
        .unwrap();
        writeln!(
            out,
            "        let tag = raw.get(\"{tag_prop}\").and_then(serde_json::Value::as_str).ok_or_else(|| serde::de::Error::missing_field(\"{tag_prop}\"))?;"
        )
        .unwrap();
        writeln!(out, "        match tag {{").unwrap();
        for (tag, member_name) in &ordered_variants {
            let variant_ident = to_pascal_case(tag);
            let is_boxed = BOXED_VARIANTS.contains(&(name, *tag));
            let member = sorted.get(member_name).and_then(|v| v.as_object()).unwrap();
            let props = member.get("properties").and_then(Value::as_object).unwrap();
            let required: BTreeSet<&str> = member
                .get("required")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let payload_fields: Vec<(&String, &Value)> = props
                .iter()
                .filter(|(k, _)| k.as_str() != tag_prop)
                .collect();

            if payload_fields.is_empty() {
                writeln!(out, "            \"{tag}\" => Ok(Self::{variant_ident}),").unwrap();
                continue;
            }

            writeln!(out, "            \"{tag}\" => {{").unwrap();
            writeln!(out, "                #[derive(Deserialize)]").unwrap();
            writeln!(out, "                #[serde(rename_all = \"camelCase\")]").unwrap();
            writeln!(out, "                struct Fields {{").unwrap();
            for (field_name, field_schema) in &payload_fields {
                let is_req = required.contains(field_name.as_str());
                let mut rust_ty = resolve_type(member_name, field_name, field_schema)?;
                if is_boxed {
                    rust_ty = format!("Box<{rust_ty}>");
                }
                let snake = to_snake_case(field_name);
                if !is_req {
                    writeln!(out, "                    #[serde(default)]").unwrap();
                    writeln!(out, "                    {snake}: Option<{rust_ty}>,").unwrap();
                } else {
                    writeln!(out, "                    {snake}: {rust_ty},").unwrap();
                }
            }
            writeln!(out, "                }}").unwrap();
            writeln!(
                out,
                "                let f: Fields = serde_json::from_value(raw).map_err(serde::de::Error::custom)?;"
            )
            .unwrap();
            writeln!(out, "                Ok(Self::{variant_ident} {{").unwrap();
            for (field_name, _) in &payload_fields {
                let snake = to_snake_case(field_name);
                writeln!(out, "                    {snake}: f.{snake},").unwrap();
            }
            writeln!(out, "                }})").unwrap();
            writeln!(out, "            }}").unwrap();
        }
        writeln!(out, "            _ => Ok(Self::Unknown),").unwrap();
        writeln!(out, "        }}").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }
    Ok(())
}

fn emit_sse_events(out: &mut String, sse_schema: &Value) -> Result<(), String> {
    let props = sse_schema
        .get("properties")
        .and_then(Value::as_object)
        .ok_or("SseEvents missing properties")?;
    let sorted: BTreeMap<&str, &Value> = props.iter().map(|(k, v)| (k.as_str(), v)).collect();

    writeln!(out, "#[derive(Debug, thiserror::Error)]").unwrap();
    writeln!(out, "pub enum SseDecodeError {{").unwrap();
    writeln!(
        out,
        "    #[error(\"invalid SSE payload for event `{{event}}`: {{source}}\")]"
    )
    .unwrap();
    writeln!(out, "    BadPayload {{").unwrap();
    writeln!(out, "        event: String,").unwrap();
    writeln!(out, "        #[source]").unwrap();
    writeln!(out, "        source: serde_json::Error,").unwrap();
    writeln!(out, "    }},").unwrap();
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();

    writeln!(out, "#[derive(Debug, Clone, PartialEq, Eq)]").unwrap();
    writeln!(out, "pub enum SseEvent {{").unwrap();
    for (event_name, prop) in &sorted {
        let target = parse_ref(
            prop.get("$ref")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("SseEvents.{event_name}: must be a $ref"))?,
        )?;
        let ident = to_pascal_case(event_name);
        if BOXED_VARIANTS.contains(&("SseEvent", *event_name)) {
            writeln!(out, "    {ident}(Box<{target}>),").unwrap();
        } else {
            writeln!(out, "    {ident}({target}),").unwrap();
        }
    }
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();

    writeln!(out, "impl SseEvent {{").unwrap();
    writeln!(out, "    pub fn event_name(&self) -> &'static str {{").unwrap();
    writeln!(out, "        match self {{").unwrap();
    for event_name in sorted.keys() {
        let ident = to_pascal_case(event_name);
        writeln!(out, "            Self::{ident}(_) => \"{event_name}\",").unwrap();
    }
    writeln!(out, "        }}").unwrap();
    writeln!(out, "    }}").unwrap();
    writeln!(out).unwrap();

    writeln!(out, "    pub fn encode(&self) -> (&'static str, String) {{").unwrap();
    writeln!(out, "        let data = match self {{").unwrap();
    for event_name in sorted.keys() {
        let ident = to_pascal_case(event_name);
        writeln!(
            out,
            "            Self::{ident}(v) => serde_json::to_string(v).expect(\"SseEvent serializes\"),"
        )
        .unwrap();
    }
    writeln!(out, "        }};").unwrap();
    writeln!(out, "        (self.event_name(), data)").unwrap();
    writeln!(out, "    }}").unwrap();
    writeln!(out).unwrap();

    writeln!(
        out,
        "    pub fn decode(event_name: &str, data: &str) -> Result<Option<Self>, SseDecodeError> {{"
    )
    .unwrap();
    writeln!(out, "        let parsed = match event_name {{").unwrap();
    for (event_name, prop) in &sorted {
        let target = parse_ref(prop.get("$ref").and_then(Value::as_str).unwrap())?;
        let ident = to_pascal_case(event_name);
        if BOXED_VARIANTS.contains(&("SseEvent", *event_name)) {
            writeln!(
                out,
                "            \"{event_name}\" => Self::{ident}(Box::new(serde_json::from_str::<{target}>(data).map_err(|source| SseDecodeError::BadPayload {{ event: event_name.to_owned(), source }})?)),"
            )
            .unwrap();
        } else {
            writeln!(
                out,
                "            \"{event_name}\" => Self::{ident}(serde_json::from_str::<{target}>(data).map_err(|source| SseDecodeError::BadPayload {{ event: event_name.to_owned(), source }})?),"
            )
            .unwrap();
        }
    }
    writeln!(out, "            _ => return Ok(None),").unwrap();
    writeln!(out, "        }};").unwrap();
    writeln!(out, "        Ok(Some(parsed))").unwrap();
    writeln!(out, "    }}").unwrap();
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();
    Ok(())
}

fn emit_operations(out: &mut String, paths: &Map<String, Value>) -> Result<(), String> {
    struct OpInfo {
        ident: String,
        method: String,
        path: String,
        capability: Option<String>,
        params: Vec<(String, String)>,
    }

    let mut ops: Vec<OpInfo> = Vec::new();
    let sorted_paths: BTreeMap<&str, &Value> = paths.iter().map(|(k, v)| (k.as_str(), v)).collect();

    for (path, item) in sorted_paths {
        let obj = item
            .as_object()
            .ok_or_else(|| format!("path `{path}` is not an object"))?;
        for method in ["get", "post", "put", "patch", "delete"] {
            let Some(op) = obj.get(method).and_then(Value::as_object) else {
                continue;
            };
            let op_id = op
                .get("operationId")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("{method} {path}: missing operationId"))?;
            let capability = op
                .get("x-lobby-capability")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let mut params = Vec::new();
            if let Some(arr) = op.get("parameters").and_then(Value::as_array) {
                for p in arr {
                    if p.get("in").and_then(Value::as_str) == Some("path") {
                        let pname = p
                            .get("name")
                            .and_then(Value::as_str)
                            .ok_or("path param missing name")?;
                        let pschema = p.get("schema").ok_or("path param missing schema")?;
                        let pty = resolve_type(op_id, pname, pschema)?;
                        params.push((pname.to_owned(), pty));
                    }
                }
            }
            ops.push(OpInfo {
                ident: to_pascal_case(op_id),
                method: method.to_ascii_uppercase(),
                path: path.to_owned(),
                capability,
                params,
            });
        }
    }
    ops.sort_by(|a, b| a.ident.cmp(&b.ident));

    writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]").unwrap();
    writeln!(out, "pub enum Operation {{").unwrap();
    for op in &ops {
        writeln!(out, "    {},", op.ident).unwrap();
    }
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();

    writeln!(out, "impl Operation {{").unwrap();
    writeln!(out, "    pub const ALL: &'static [Operation] = &[").unwrap();
    for op in &ops {
        writeln!(out, "        Operation::{},", op.ident).unwrap();
    }
    writeln!(out, "    ];").unwrap();
    writeln!(out).unwrap();

    writeln!(out, "    pub const fn method(self) -> &'static str {{").unwrap();
    writeln!(out, "        match self {{").unwrap();
    for op in &ops {
        writeln!(
            out,
            "            Operation::{} => \"{}\",",
            op.ident, op.method
        )
        .unwrap();
    }
    writeln!(out, "        }}").unwrap();
    writeln!(out, "    }}").unwrap();
    writeln!(out).unwrap();

    writeln!(out, "    pub const fn path(self) -> &'static str {{").unwrap();
    writeln!(out, "        match self {{").unwrap();
    for op in &ops {
        writeln!(
            out,
            "            Operation::{} => \"{}\",",
            op.ident, op.path
        )
        .unwrap();
    }
    writeln!(out, "        }}").unwrap();
    writeln!(out, "    }}").unwrap();
    writeln!(out).unwrap();

    writeln!(
        out,
        "    pub const fn capability(self) -> Option<&'static str> {{"
    )
    .unwrap();
    writeln!(out, "        match self {{").unwrap();
    for op in &ops {
        match &op.capability {
            Some(cap) => {
                writeln!(
                    out,
                    "            Operation::{} => Some(\"{cap}\"),",
                    op.ident
                )
                .unwrap();
            }
            None => writeln!(out, "            Operation::{} => None,", op.ident).unwrap(),
        }
    }
    writeln!(out, "        }}").unwrap();
    writeln!(out, "    }}").unwrap();
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();

    writeln!(out, "pub fn percent_encode_segment(raw: &str) -> String {{").unwrap();
    writeln!(out, "    let mut out = String::with_capacity(raw.len());").unwrap();
    writeln!(out, "    for b in raw.bytes() {{").unwrap();
    writeln!(
        out,
        "        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {{"
    )
    .unwrap();
    writeln!(out, "            out.push(char::from(b));").unwrap();
    writeln!(out, "        }} else {{").unwrap();
    writeln!(
        out,
        "            let _ = fmt::Write::write_fmt(&mut out, format_args!(\"%{{b:02X}}\"));"
    )
    .unwrap();
    writeln!(out, "        }}").unwrap();
    writeln!(out, "    }}").unwrap();
    writeln!(out, "    out").unwrap();
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();

    writeln!(out, "pub mod paths {{").unwrap();
    let has_param_op = ops.iter().any(|op| !op.params.is_empty());
    if has_param_op {
        writeln!(out, "    use super::percent_encode_segment;").unwrap();
    }
    for op in &ops {
        if op.params.is_empty() {
            continue;
        }
        let fn_name = to_snake_case(&op.ident);
        let args: Vec<String> = op
            .params
            .iter()
            .map(|(n, ty)| {
                let qualified = if ty.starts_with("crate::") || ty.starts_with("std::") {
                    ty.clone()
                } else {
                    format!("super::{ty}")
                };
                format!("{}: &{qualified}", to_snake_case(n))
            })
            .collect();
        writeln!(
            out,
            "    pub fn {fn_name}({}) -> String {{",
            args.join(", ")
        )
        .unwrap();
        writeln!(out, "        let mut path = \"{}\".to_owned();", op.path).unwrap();
        for (pname, _) in &op.params {
            let arg = to_snake_case(pname);
            writeln!(
                out,
                "        path = path.replace(\"{{{pname}}}\", &percent_encode_segment(&{arg}.to_string()));"
            )
            .unwrap();
        }
        writeln!(out, "        path").unwrap();
        writeln!(out, "    }}").unwrap();
    }
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();
    Ok(())
}

fn emit_generated_tests(
    out: &mut String,
    generated_secrets: &[String],
    parity_cases: &[ParityCase],
) {
    writeln!(out, "#[cfg(test)]").unwrap();
    writeln!(out, "mod generated_tests {{").unwrap();
    writeln!(out, "    use super::*;").unwrap();
    writeln!(out).unwrap();

    writeln!(out, "    #[test]").unwrap();
    writeln!(out, "    fn all_generated_secrets_redact_debug() {{").unwrap();
    for name in generated_secrets {
        writeln!(
            out,
            "        assert_eq!(format!(\"{{:?}}\", {name}::new(\"top-secret\")), \"{name}(***)\");"
        )
        .unwrap();
    }
    writeln!(out, "    }}").unwrap();
    writeln!(out).unwrap();

    writeln!(out, "    #[test]").unwrap();
    writeln!(out, "    fn replaced_scalar_examples_match_parsers() {{").unwrap();
    for case in parity_cases {
        for v in &case.valid {
            let lit = serde_json::to_string(v).unwrap();
            let msg = format!("{}: expected valid example {lit}", case.schema_name);
            writeln!(
                out,
                "        assert!(serde_json::from_str::<{}>({lit:?}).is_ok(), {msg:?});",
                case.rust_path
            )
            .unwrap();
        }
        for v in &case.invalid {
            let lit = serde_json::to_string(v).unwrap();
            let msg = format!("{}: expected invalid example {lit}", case.schema_name);
            writeln!(
                out,
                "        assert!(serde_json::from_str::<{}>({lit:?}).is_err(), {msg:?});",
                case.rust_path
            )
            .unwrap();
        }
    }
    writeln!(out, "    }}").unwrap();
    writeln!(out).unwrap();

    writeln!(out, "    #[test]").unwrap();
    writeln!(out, "    fn percent_encode_segment_escapes_delimiters() {{").unwrap();
    writeln!(
        out,
        "        assert_eq!(percent_encode_segment(\"a/b?c#d%20 e\"), \"a%2Fb%3Fc%23d%2520%20e\");"
    )
    .unwrap();
    writeln!(out, "    }}").unwrap();
    writeln!(out, "}}").unwrap();
}

fn integer_type(ctx: &str, format: Option<&str>) -> Result<&'static str, String> {
    match format {
        Some("uint8") => Ok("u8"),
        Some("uint16") => Ok("u16"),
        Some("uint32") => Ok("u32"),
        Some("uint64") => Ok("u64"),
        Some("int32") => Ok("i32"),
        Some("int64") => Ok("i64"),
        other => Err(format!("{ctx}: unsupported integer format {other:?}")),
    }
}

fn resolve_type(parent: &str, field: &str, schema: &Value) -> Result<String, String> {
    if let Some(r) = schema.get("$ref").and_then(Value::as_str) {
        let target = parse_ref(r)?;
        if let Some(path) = replaced_rust_path(target) {
            return Ok(path.to_owned());
        }
        return Ok(target.to_owned());
    }
    match schema.get("type").and_then(Value::as_str) {
        Some("string") => Ok("String".to_owned()),
        Some("boolean") => Ok("bool".to_owned()),
        Some("integer") => {
            let format = schema.get("format").and_then(Value::as_str);
            Ok(integer_type(&format!("{parent}.{field}"), format)?.to_owned())
        }
        Some("array") => {
            let items = schema
                .get("items")
                .ok_or_else(|| format!("{parent}.{field}: array missing items"))?;
            Ok(format!("Vec<{}>", resolve_type(parent, field, items)?))
        }
        other => Err(format!(
            "{parent}.{field}: unsupported field type {other:?}"
        )),
    }
}

fn emit_doc(out: &mut String, indent: &str, desc: Option<&str>) {
    let Some(desc) = desc else {
        return;
    };
    // Stay strictly under 100 columns for `cargo xtask check-comments`.
    let max_width = 96usize.saturating_sub(indent.len() + 4);
    for para in desc.lines() {
        let mut line = String::new();
        for word in para.split_whitespace() {
            if !line.is_empty() && line.len() + 1 + word.len() > max_width {
                writeln!(out, "{indent}/// {line}").unwrap();
                line.clear();
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        if !line.is_empty() {
            writeln!(out, "{indent}/// {line}").unwrap();
        }
    }
}

fn to_pascal_case(s: &str) -> String {
    let all_screaming =
        s.chars().any(|c| c.is_ascii_uppercase()) && !s.chars().any(|c| c.is_ascii_lowercase());
    let mut out = String::new();
    let mut upper = true;
    for c in s.chars() {
        if c == '_' || c == '-' {
            upper = true;
        } else if upper {
            for uc in c.to_uppercase() {
                out.push(uc);
            }
            upper = false;
        } else if all_screaming {
            for lc in c.to_lowercase() {
                out.push(lc);
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn to_snake_case(s: &str) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            for lc in c.to_lowercase() {
                out.push(lc);
            }
        } else {
            out.push(c);
        }
    }
    out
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
