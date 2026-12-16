//! OpenAPI schema validation, type resolution, and intermediate representation helpers.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

use serde_json::{Map, Value};

use super::{BOXED_FIELDS, BOXED_VARIANTS, REPLACED_TYPES};

pub(super) struct ParityCase {
    pub(super) schema_name: String,
    pub(super) rust_path: &'static str,
    pub(super) valid: Vec<Value>,
    pub(super) invalid: Vec<Value>,
}

pub(super) struct UnionField {
    pub(super) snake: String,
    pub(super) rust_ty: String,
    pub(super) required: bool,
}

pub(super) struct UnionVariant {
    pub(super) tag: String,
    pub(super) ident: String,
    pub(super) fields: Vec<UnionField>,
}

pub(super) struct OpInfo {
    pub(super) ident: String,
    pub(super) method: String,
    pub(super) path: String,
    pub(super) capability: Option<String>,
    pub(super) params: Vec<(String, String)>,
}

pub(super) fn collect_parity_cases(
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

pub(super) fn check_supported_keys(name: &str, obj: &Map<String, Value>) -> Result<(), String> {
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

pub(super) fn check_supported_prop_keys(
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

pub(super) fn is_replaced(name: &str) -> bool {
    REPLACED_TYPES.iter().any(|(n, _, _)| n == &name)
}

pub(super) fn replaced_rust_path(name: &str) -> Option<&'static str> {
    REPLACED_TYPES
        .iter()
        .find(|(n, _, _)| n == &name)
        .map(|(_, path, _)| *path)
}

pub(super) fn parse_ref(s: &str) -> Result<&str, String> {
    s.strip_prefix("#/components/schemas/")
        .ok_or_else(|| format!("unsupported $ref `{s}`"))
}

pub(super) fn compute_copyable(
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

pub(super) fn extract_union_variants(
    name: &str,
    tag_prop: &str,
    mapping: &Map<String, Value>,
    sorted: &BTreeMap<&str, &Value>,
) -> Result<Vec<UnionVariant>, String> {
    let mut ordered: BTreeMap<&str, &str> = BTreeMap::new();
    for (tag, target) in mapping {
        let target_name = parse_ref(
            target
                .as_str()
                .ok_or_else(|| format!("{name}: mapping target not string"))?,
        )?;
        ordered.insert(tag.as_str(), target_name);
    }

    let mut variants = Vec::with_capacity(ordered.len());
    for (tag, member_name) in ordered {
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
        let is_boxed = BOXED_VARIANTS.contains(&(name, tag));
        let mut fields = Vec::new();
        for (field_name, field_schema) in props {
            if field_name.as_str() == tag_prop {
                continue;
            }
            let prop_obj = field_schema
                .as_object()
                .ok_or_else(|| format!("{member_name}.{field_name}: property is not an object"))?;
            check_supported_prop_keys(member_name, field_name, prop_obj)?;
            let mut rust_ty = resolve_type(member_name, field_name, field_schema)?;
            if is_boxed {
                rust_ty = format!("Box<{rust_ty}>");
            }
            fields.push(UnionField {
                snake: to_snake_case(field_name),
                rust_ty,
                required: required.contains(field_name.as_str()),
            });
        }
        variants.push(UnionVariant {
            tag: tag.to_owned(),
            ident: to_pascal_case(tag),
            fields,
        });
    }
    Ok(variants)
}

pub(super) fn extract_operations(paths: &Map<String, Value>) -> Result<Vec<OpInfo>, String> {
    let mut ops = Vec::new();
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
    Ok(ops)
}

pub(super) fn integer_type(ctx: &str, format: Option<&str>) -> Result<&'static str, String> {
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

pub(super) fn resolve_type(parent: &str, field: &str, schema: &Value) -> Result<String, String> {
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

pub(super) fn emit_doc(out: &mut String, indent: &str, desc: Option<&str>) {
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

pub(super) fn to_pascal_case(s: &str) -> String {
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

pub(super) fn to_snake_case(s: &str) -> String {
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
