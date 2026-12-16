//! OpenAPI 3.1 JSON Schema validator for black-box conformance testing.
//!
//! Supports the exact OpenAPI 3.1 schema subset emitted by `spec/` and fails closed on any
//! unknown schema keyword so spec additions are never silently skipped.

use std::collections::{BTreeSet, HashMap};

use regex::Regex;
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{path}: {message}")]
pub struct SchemaViolation {
    pub path: String,
    pub message: String,
}

pub struct Validator {
    schemas: HashMap<String, Value>,
    patterns: HashMap<String, Regex>,
}

impl Validator {
    pub fn from_openapi_json(spec_json: &str) -> Result<Self, String> {
        let doc: Value =
            serde_json::from_str(spec_json).map_err(|e| format!("invalid OpenAPI JSON: {e}"))?;
        let map = doc
            .pointer("/components/schemas")
            .and_then(Value::as_object)
            .ok_or("missing /components/schemas")?;
        let mut schemas = HashMap::with_capacity(map.len());
        let mut patterns = HashMap::new();
        for (name, schema) in map {
            collect_patterns(schema, &mut patterns)?;
            schemas.insert(name.clone(), schema.clone());
        }
        Ok(Self { schemas, patterns })
    }

    pub fn validate(&self, schema_name: &str, value: &Value) -> Result<(), Vec<SchemaViolation>> {
        let Some(schema) = self.schemas.get(schema_name) else {
            return Err(vec![SchemaViolation {
                path: "$".to_owned(),
                message: format!("unknown schema `{schema_name}`"),
            }]);
        };
        let mut errors = Vec::new();
        self.check_schema("$", schema, value, &mut errors);
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    pub fn validate_sse_event(
        &self,
        event_name: &str,
        value: &Value,
    ) -> Result<(), Vec<SchemaViolation>> {
        let Some(sse) = self.schemas.get("SseEvents") else {
            return Err(vec![SchemaViolation {
                path: "$".to_owned(),
                message: "missing SseEvents schema".to_owned(),
            }]);
        };
        let Some(prop) = sse
            .get("properties")
            .and_then(Value::as_object)
            .and_then(|p| p.get(event_name))
        else {
            return Err(vec![SchemaViolation {
                path: "$".to_owned(),
                message: format!("unknown SSE event `{event_name}` in SseEvents"),
            }]);
        };
        let mut errors = Vec::new();
        self.check_schema("$", prop, value, &mut errors);
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    fn check_schema(
        &self,
        path: &str,
        schema: &Value,
        value: &Value,
        errors: &mut Vec<SchemaViolation>,
    ) {
        let Some(obj) = schema.as_object() else {
            errors.push(SchemaViolation {
                path: path.to_owned(),
                message: "schema is not an object".to_owned(),
            });
            return;
        };

        if let Some(ref_str) = obj.get("$ref").and_then(Value::as_str) {
            let Some(target) = ref_str.strip_prefix("#/components/schemas/") else {
                errors.push(SchemaViolation {
                    path: path.to_owned(),
                    message: format!("unsupported $ref `{ref_str}`"),
                });
                return;
            };
            let Some(target_schema) = self.schemas.get(target) else {
                errors.push(SchemaViolation {
                    path: path.to_owned(),
                    message: format!("dangling $ref `{ref_str}`"),
                });
                return;
            };
            self.check_schema(path, target_schema, value, errors);
            return;
        }

        if let Err(msg) = check_known_keywords(obj) {
            errors.push(SchemaViolation {
                path: path.to_owned(),
                message: msg,
            });
            return;
        }

        if let Some(one_of) = obj.get("oneOf").and_then(Value::as_array) {
            self.check_one_of(path, obj, one_of, value, errors);
            return;
        }

        if let Some(allowed) = obj.get("enum").and_then(Value::as_array) {
            if !allowed.iter().any(|candidate| candidate == value) {
                errors.push(SchemaViolation {
                    path: path.to_owned(),
                    message: format!("value {value} not in enum {allowed:?}"),
                });
            }
            return;
        }

        match obj.get("type").and_then(Value::as_str) {
            Some("string") => self.check_string(path, obj, value, errors),
            Some("integer") => self.check_integer(path, obj, value, errors),
            Some("boolean") => {
                if !value.is_boolean() {
                    errors.push(SchemaViolation {
                        path: path.to_owned(),
                        message: format!("expected boolean, got {value}"),
                    });
                }
            }
            Some("array") => self.check_array(path, obj, value, errors),
            Some("object") => self.check_object(path, obj, value, errors),
            other => errors.push(SchemaViolation {
                path: path.to_owned(),
                message: format!("unsupported schema type {other:?}"),
            }),
        }
    }

    fn check_one_of(
        &self,
        path: &str,
        obj: &Map<String, Value>,
        one_of: &[Value],
        value: &Value,
        errors: &mut Vec<SchemaViolation>,
    ) {
        if let Some(disc) = obj.get("discriminator").and_then(Value::as_object)
            && let Some(prop) = disc.get("propertyName").and_then(Value::as_str)
            && let Some(mapping) = disc.get("mapping").and_then(Value::as_object)
        {
            let Some(tag) = value.get(prop).and_then(Value::as_str) else {
                errors.push(SchemaViolation {
                    path: path.to_owned(),
                    message: format!("missing string discriminator `{prop}`"),
                });
                return;
            };
            let Some(target) = mapping.get(tag).and_then(Value::as_str) else {
                errors.push(SchemaViolation {
                    path: path.to_owned(),
                    message: format!("unknown discriminator `{prop}={tag}`"),
                });
                return;
            };
            let ref_schema = serde_json::json!({ "$ref": target });
            self.check_schema(path, &ref_schema, value, errors);
            return;
        }

        let mut matched = 0usize;
        for variant in one_of {
            let mut sub = Vec::new();
            self.check_schema(path, variant, value, &mut sub);
            if sub.is_empty() {
                matched += 1;
            }
        }
        if matched != 1 {
            errors.push(SchemaViolation {
                path: path.to_owned(),
                message: format!("expected exactly 1 oneOf match, got {matched}"),
            });
        }
    }

    fn check_string(
        &self,
        path: &str,
        obj: &Map<String, Value>,
        value: &Value,
        errors: &mut Vec<SchemaViolation>,
    ) {
        let Some(s) = value.as_str() else {
            errors.push(SchemaViolation {
                path: path.to_owned(),
                message: format!("expected string, got {value}"),
            });
            return;
        };
        if let Some(min_len) = obj.get("minLength").and_then(Value::as_u64)
            && (s.chars().count() as u64) < min_len
        {
            errors.push(SchemaViolation {
                path: path.to_owned(),
                message: format!(
                    "string length {} is less than minLength {min_len}",
                    s.chars().count()
                ),
            });
        }
        if let Some(max_len) = obj.get("maxLength").and_then(Value::as_u64)
            && (s.chars().count() as u64) > max_len
        {
            errors.push(SchemaViolation {
                path: path.to_owned(),
                message: format!(
                    "string length {} exceeds maxLength {max_len}",
                    s.chars().count()
                ),
            });
        }
        if let Some(pat) = obj.get("pattern").and_then(Value::as_str)
            && let Some(re) = self.patterns.get(pat)
            && !re.is_match(s)
        {
            errors.push(SchemaViolation {
                path: path.to_owned(),
                message: format!("string {s:?} does not match pattern `{pat}`"),
            });
        }
    }

    fn check_integer(
        &self,
        path: &str,
        obj: &Map<String, Value>,
        value: &Value,
        errors: &mut Vec<SchemaViolation>,
    ) {
        let Some(num) = value.as_number() else {
            errors.push(SchemaViolation {
                path: path.to_owned(),
                message: format!("expected integer, got {value}"),
            });
            return;
        };
        if num.is_f64() && !num.is_i64() && !num.is_u64() {
            errors.push(SchemaViolation {
                path: path.to_owned(),
                message: format!("expected integer, got float {value}"),
            });
            return;
        }
        let format_ok = match obj.get("format").and_then(Value::as_str) {
            Some("uint8") => num.as_u64().is_some_and(|n| u8::try_from(n).is_ok()),
            Some("uint16") => num.as_u64().is_some_and(|n| u16::try_from(n).is_ok()),
            Some("uint32") => num.as_u64().is_some_and(|n| u32::try_from(n).is_ok()),
            Some("uint64") => num.as_u64().is_some(),
            Some("int32") => num.as_i64().is_some_and(|n| i32::try_from(n).is_ok()),
            Some("int64") | None => num.as_i64().is_some(),
            Some(other) => {
                errors.push(SchemaViolation {
                    path: path.to_owned(),
                    message: format!("unsupported integer format `{other}`"),
                });
                return;
            }
        };
        if !format_ok {
            errors.push(SchemaViolation {
                path: path.to_owned(),
                message: format!(
                    "integer {value} out of range for format {:?}",
                    obj.get("format").and_then(Value::as_str)
                ),
            });
            return;
        }
        if let Some(min) = obj.get("minimum").and_then(Value::as_i64) {
            let below = num.as_i64().is_some_and(|v| v < min)
                || (min > 0 && num.as_u64().is_some_and(|v| v < min as u64));
            if below {
                errors.push(SchemaViolation {
                    path: path.to_owned(),
                    message: format!("integer {value} is less than minimum {min}"),
                });
            }
        }
        if let Some(max) = obj.get("maximum").and_then(Value::as_u64) {
            let above = num.as_u64().is_some_and(|v| v > max);
            if above {
                errors.push(SchemaViolation {
                    path: path.to_owned(),
                    message: format!("integer {value} exceeds maximum {max}"),
                });
            }
        }
    }

    fn check_array(
        &self,
        path: &str,
        obj: &Map<String, Value>,
        value: &Value,
        errors: &mut Vec<SchemaViolation>,
    ) {
        let Some(arr) = value.as_array() else {
            errors.push(SchemaViolation {
                path: path.to_owned(),
                message: format!("expected array, got {value}"),
            });
            return;
        };
        let Some(items) = obj.get("items") else {
            errors.push(SchemaViolation {
                path: path.to_owned(),
                message: "array schema missing `items`".to_owned(),
            });
            return;
        };
        for (i, elem) in arr.iter().enumerate() {
            let elem_path = format!("{path}[{i}]");
            self.check_schema(&elem_path, items, elem, errors);
        }
    }

    fn check_object(
        &self,
        path: &str,
        obj: &Map<String, Value>,
        value: &Value,
        errors: &mut Vec<SchemaViolation>,
    ) {
        let Some(map) = value.as_object() else {
            errors.push(SchemaViolation {
                path: path.to_owned(),
                message: format!("expected object, got {value}"),
            });
            return;
        };
        let required: BTreeSet<&str> = obj
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        for req in &required {
            if !map.contains_key(*req) {
                errors.push(SchemaViolation {
                    path: format!("{path}.{req}"),
                    message: "missing required property".to_owned(),
                });
            }
        }
        if let Some(props) = obj.get("properties").and_then(Value::as_object) {
            for (k, prop_schema) in props {
                if let Some(v) = map.get(k) {
                    if v.is_null() {
                        errors.push(SchemaViolation {
                            path: format!("{path}.{k}"),
                            message: "optional fields must be absent, never null".to_owned(),
                        });
                    } else {
                        self.check_schema(&format!("{path}.{k}"), prop_schema, v, errors);
                    }
                }
            }
        }
    }
}

fn check_known_keywords(obj: &Map<String, Value>) -> Result<(), String> {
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
        "default",
        "x-lobby-extensible",
        "x-lobby-examples-valid",
        "x-lobby-examples-invalid",
    ];
    for key in obj.keys() {
        if !ALLOWED.contains(&key.as_str()) {
            return Err(format!("unsupported OpenAPI schema keyword `{key}`"));
        }
    }
    Ok(())
}

fn collect_patterns(schema: &Value, out: &mut HashMap<String, Regex>) -> Result<(), String> {
    if let Some(obj) = schema.as_object() {
        if let Some(pat) = obj.get("pattern").and_then(Value::as_str)
            && !out.contains_key(pat)
        {
            let re = Regex::new(pat).map_err(|e| format!("invalid regex `{pat}`: {e}"))?;
            out.insert(pat.to_owned(), re);
        }
        for v in obj.values() {
            collect_patterns(v, out)?;
        }
    } else if let Some(arr) = schema.as_array() {
        for v in arr {
            collect_patterns(v, out)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn validates_embedded_openapi_spec_and_rejects_null_optional_fields() {
        let validator = Validator::from_openapi_json(crate::OPENAPI_JSON).unwrap();
        let valid_lobby = json!({
            "instanceId": "lby_0123456789abcdef01234567",
            "name": "Friends",
            "uploadMaxBytes": 1024,
            "magicCodeSends": 3,
            "joinRequestsEnabled": true,
            "setUp": true,
            "protocolVersion": 1,
            "serverVersion": "0.5.2",
            "capabilities": ["voice"]
        });
        assert!(validator.validate("LobbyInfo", &valid_lobby).is_ok());

        let with_null_icon = json!({
            "instanceId": "lby_0123456789abcdef01234567",
            "name": "Friends",
            "icon": null,
            "uploadMaxBytes": 1024,
            "magicCodeSends": 3,
            "joinRequestsEnabled": true,
            "setUp": true,
            "protocolVersion": 1,
            "serverVersion": "0.5.2",
            "capabilities": []
        });
        let errs = validator
            .validate("LobbyInfo", &with_null_icon)
            .unwrap_err();
        assert!(errs[0].message.contains("never null"), "{errs:?}");
    }
}
