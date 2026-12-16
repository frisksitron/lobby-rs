//! Emitters for `SseEvent`, `Operation`, typed path builders, and generated parity tests.

use std::{collections::BTreeMap, fmt::Write as _};

use serde_json::{Map, Value};

use super::{
    BOXED_VARIANTS,
    ir::{ParityCase, extract_operations, parse_ref, to_pascal_case, to_snake_case},
};

pub(super) fn emit_sse_events(out: &mut String, sse_schema: &Value) -> Result<(), String> {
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

pub(super) fn emit_operations(out: &mut String, paths: &Map<String, Value>) -> Result<(), String> {
    let ops = extract_operations(paths)?;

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
        "    pub const fn capability(self) -> Option<crate::Capability> {{"
    )
    .unwrap();
    writeln!(out, "        match self {{").unwrap();
    for op in &ops {
        match &op.capability {
            Some(cap) => {
                let variant = match cap.as_str() {
                    "emotes_7tv" => "Emotes7tv",
                    "push" => "Push",
                    "voice" => "Voice",
                    "screen_share" => "ScreenShare",
                    "ink" => "Ink",
                    other => return Err(format!("{}: unknown capability `{other}`", op.ident)),
                };
                writeln!(
                    out,
                    "            Operation::{} => Some(crate::Capability::{variant}),",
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
        let (fmt_lit, fmt_args) = format_path_expr(&op.path, &op.params)?;
        writeln!(out, "        format!({fmt_lit:?}, {})", fmt_args.join(", ")).unwrap();
        writeln!(out, "    }}").unwrap();
    }
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();
    Ok(())
}

fn format_path_expr(
    template: &str,
    params: &[(String, String)],
) -> Result<(String, Vec<String>), String> {
    let mut fmt_str = String::new();
    let mut args = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        fmt_str.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let close = after
            .find('}')
            .ok_or_else(|| format!("unclosed path parameter in `{template}`"))?;
        let pname = &after[..close];
        let arg = to_snake_case(pname);
        let ty = params
            .iter()
            .find(|(n, _)| n == pname)
            .map(|(_, ty)| ty.as_str());
        fmt_str.push_str("{}");
        if matches!(ty, Some("crate::MessageId")) {
            args.push(format!("percent_encode_segment(&{arg}.to_string())"));
        } else {
            args.push(format!("percent_encode_segment({arg}.as_str())"));
        }
        rest = &after[close + 1..];
    }
    fmt_str.push_str(rest);
    Ok((fmt_str, args))
}

pub(super) fn emit_generated_tests(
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
