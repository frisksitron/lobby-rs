//! Rust type emitters for branded scalars, string enums, objects, and discriminated unions.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

use serde_json::{Map, Value};

use super::{
    BOXED_FIELDS,
    ir::{
        check_supported_prop_keys, emit_doc, extract_union_variants, integer_type, resolve_type,
        to_pascal_case, to_snake_case,
    },
};

/// Returns `true` if the emitted scalar is a `@secret` type.
pub(super) fn emit_branded_scalar(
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
        writeln!(out).unwrap();
        writeln!(out, "    pub fn into_string(self) -> String {{").unwrap();
        writeln!(out, "        self.0.into_string()").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "impl Deref for {name} {{").unwrap();
        writeln!(out, "    type Target = str;").unwrap();
        writeln!(out, "    fn deref(&self) -> &str {{").unwrap();
        writeln!(out, "        &self.0").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "impl AsRef<str> for {name} {{").unwrap();
        writeln!(out, "    fn as_ref(&self) -> &str {{").unwrap();
        writeln!(out, "        &self.0").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "impl Borrow<str> for {name} {{").unwrap();
        writeln!(out, "    fn borrow(&self) -> &str {{").unwrap();
        writeln!(out, "        &self.0").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "impl From<String> for {name} {{").unwrap();
        writeln!(out, "    fn from(value: String) -> Self {{").unwrap();
        writeln!(out, "        Self(value.into_boxed_str())").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "impl From<&str> for {name} {{").unwrap();
        writeln!(out, "    fn from(value: &str) -> Self {{").unwrap();
        writeln!(out, "        Self(value.into())").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "impl From<{name}> for String {{").unwrap();
        writeln!(out, "    fn from(value: {name}) -> String {{").unwrap();
        writeln!(out, "        value.0.into_string()").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "impl PartialEq<str> for {name} {{").unwrap();
        writeln!(out, "    fn eq(&self, other: &str) -> bool {{").unwrap();
        writeln!(out, "        self.as_str() == other").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "impl PartialEq<&str> for {name} {{").unwrap();
        writeln!(out, "    fn eq(&self, other: &&str) -> bool {{").unwrap();
        writeln!(out, "        self.as_str() == *other").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "impl PartialEq<String> for {name} {{").unwrap();
        writeln!(out, "    fn eq(&self, other: &String) -> bool {{").unwrap();
        writeln!(out, "        self.as_str() == other.as_str()").unwrap();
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

pub(super) fn emit_string_enum(
    out: &mut String,
    name: &str,
    obj: &Map<String, Value>,
) -> Result<(), String> {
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

pub(super) fn emit_object(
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
            if BOXED_FIELDS.contains(&(name, field_name.as_str())) {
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

pub(super) fn emit_discriminated_union(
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

    let variants = extract_union_variants(name, tag_prop, mapping, sorted)?;
    let copy_attr = if copyable.contains(name) {
        "Copy, "
    } else {
        ""
    };
    if extensible {
        writeln!(
            out,
            "#[derive(Debug, Clone, {copy_attr}PartialEq, Eq, Serialize)]"
        )
        .unwrap();
    } else {
        writeln!(
            out,
            "#[derive(Debug, Clone, {copy_attr}PartialEq, Eq, Serialize, Deserialize)]"
        )
        .unwrap();
    }
    writeln!(out, "#[serde(tag = \"{tag_prop}\")]").unwrap();
    writeln!(out, "pub enum {name} {{").unwrap();

    for v in &variants {
        if v.fields.is_empty() {
            writeln!(out, "    #[serde(rename = \"{}\")]", v.tag).unwrap();
            writeln!(out, "    {},", v.ident).unwrap();
            continue;
        }
        writeln!(
            out,
            "    #[serde(rename = \"{}\", rename_all = \"camelCase\")]",
            v.tag
        )
        .unwrap();
        writeln!(out, "    {} {{", v.ident).unwrap();
        for f in &v.fields {
            if !f.required {
                writeln!(
                    out,
                    "        #[serde(default, skip_serializing_if = \"Option::is_none\")]"
                )
                .unwrap();
                writeln!(out, "        {}: Option<{}>,", f.snake, f.rust_ty).unwrap();
            } else {
                writeln!(out, "        {}: {},", f.snake, f.rust_ty).unwrap();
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
        for v in &variants {
            if v.fields.is_empty() {
                writeln!(out, "            \"{}\" => Ok(Self::{}),", v.tag, v.ident).unwrap();
                continue;
            }
            writeln!(out, "            \"{}\" => {{", v.tag).unwrap();
            writeln!(out, "                #[derive(Deserialize)]").unwrap();
            writeln!(out, "                #[serde(rename_all = \"camelCase\")]").unwrap();
            writeln!(out, "                struct Fields {{").unwrap();
            for f in &v.fields {
                if !f.required {
                    writeln!(out, "                    #[serde(default)]").unwrap();
                    writeln!(
                        out,
                        "                    {}: Option<{}>,",
                        f.snake, f.rust_ty
                    )
                    .unwrap();
                } else {
                    writeln!(out, "                    {}: {},", f.snake, f.rust_ty).unwrap();
                }
            }
            writeln!(out, "                }}").unwrap();
            writeln!(
                out,
                "                let f: Fields = serde_json::from_value(raw).map_err(serde::de::Error::custom)?;"
            )
            .unwrap();
            writeln!(out, "                Ok(Self::{} {{", v.ident).unwrap();
            for f in &v.fields {
                writeln!(out, "                    {}: f.{},", f.snake, f.snake).unwrap();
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
