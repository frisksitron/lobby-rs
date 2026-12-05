//! A whole key file is accepted or refused. Its resolved bindings replace the window's own
//! collection; GPUI's shared keymap, including the kit's text and menu bindings, is untouched.

use std::collections::{BTreeMap, HashMap};

use gpui_kit::{
    App, AsKeystroke as _, DummyKeyboardMapper, KeyBinding, KeybindingKeystroke, Keystroke,
    OperatingSystem, PlatformKeyboardMapper, actions,
};
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

use super::{Args, COMMANDS, Call, Id, Scope};

pub(crate) const KEYS_FILE: &str = "keys.json";
pub(crate) const KEYS_CHECKED_FILE: &str = "keys.checked.json";

actions!(lobby, [BoundCommand]);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum KeysError {
    #[error("Keys were not applied. keys.json could not be read: {0}.")]
    Unreadable(String),
    #[error("Keys were not applied. keys.json must be a JSON object: {0}.")]
    Json(String),
    #[error("Keys were not applied. Key \"{key}\": {problem}")]
    Key { key: String, problem: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Binding {
    call: Call,
    scope: Scope,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Keys(BTreeMap<String, Binding>);

impl Default for Keys {
    fn default() -> Self {
        Self::defaults(&DummyKeyboardMapper)
    }
}

impl Keys {
    pub(crate) fn defaults(mapper: &dyn PlatformKeyboardMapper) -> Self {
        Self::defaults_resolved(&|key| identity(key, mapper))
    }

    fn defaults_resolved(resolve: &impl Fn(&str) -> Result<String, String>) -> Self {
        let mut bindings = BTreeMap::new();
        for command in COMMANDS {
            for key in command.keys {
                bindings.insert(
                    resolve(key).expect("default keys parse"),
                    Binding {
                        call: Call::new(command.id, Args::None),
                        scope: command.scope,
                    },
                );
            }
        }
        for place in 1..=9 {
            bindings.insert(
                format!("ctrl-{place}"),
                Binding {
                    call: Call::new(Id::LobbySwitch, Args::Place(place)),
                    scope: Scope::Window,
                },
            );
        }
        Self(bindings)
    }
}

fn os() -> OperatingSystem {
    if cfg!(target_os = "macos") {
        OperatingSystem::Mac
    } else if cfg!(target_os = "windows") {
        OperatingSystem::Windows
    } else {
        OperatingSystem::Linux
    }
}

fn key(source: &str) -> Result<String, String> {
    if source.split_whitespace().count() != 1 || source.trim() != source {
        return Err("Use one GPUI keystroke, such as ctrl-shift-m.".into());
    }
    let parsed = Keystroke::parse_with_os(source, os()).map_err(|e| e.to_string())?;
    let modifiers = parsed.modifiers;
    if modifiers.function && !cfg!(target_os = "macos") {
        return Err("GPUI cannot report Fn on this platform. Choose another modifier.".into());
    }
    if parsed.key.is_empty() || parsed.key_char.is_some() {
        return Err("Use one GPUI keystroke, such as ctrl-shift-m.".into());
    }
    if !(modifiers.control || modifiers.platform || modifiers.alt || modifiers.function) {
        return Err("Text fields need this key. Use Ctrl, Alt or Cmd with a key.".into());
    }
    let canonical = spelling(&parsed);
    let editing = [
        "a",
        "c",
        "v",
        "x",
        "y",
        "z",
        "left",
        "right",
        "up",
        "down",
        "home",
        "end",
        "backspace",
        "delete",
        "enter",
        "tab",
        "escape",
        "space",
    ];
    let format_key = modifiers.shift && matches!(parsed.key.as_str(), "c" | "x");
    if editing.contains(&parsed.key.as_str())
        && !format_key
        && !modifiers.alt
        && !modifiers.function
        && (modifiers.control || modifiers.platform)
    {
        return Err("Text fields and menus need this editing key. Choose another key.".into());
    }
    Ok(canonical)
}

fn spelling(parsed: &Keystroke) -> String {
    let modifiers = parsed.modifiers;
    format!(
        "{}{}{}{}{}{}",
        if modifiers.control { "ctrl-" } else { "" },
        if modifiers.alt { "alt-" } else { "" },
        if modifiers.shift { "shift-" } else { "" },
        if modifiers.platform { "cmd-" } else { "" },
        if modifiers.function { "fn-" } else { "" },
        parsed.key.to_ascii_lowercase()
    )
}

fn identity(source: &str, mapper: &dyn PlatformKeyboardMapper) -> Result<String, String> {
    let parsed = Keystroke::parse_with_os(source, os()).map_err(|e| e.to_string())?;
    let mapped = KeybindingKeystroke::new_with_mapper(parsed, false, mapper);
    Ok(spelling(mapped.as_keystroke()))
}

struct KeyEntries(Vec<(String, Value)>);

impl<'de> Deserialize<'de> for KeyEntries {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entries;
        impl<'de> Visitor<'de> for Entries {
            type Value = KeyEntries;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a JSON object of keys")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(KeyEntries(entries))
            }
        }
        deserializer.deserialize_map(Entries)
    }
}

impl Keys {
    #[cfg(test)]
    pub(crate) fn parse(text: &str) -> Result<Self, KeysError> {
        Self::parse_with_mapper(text, &DummyKeyboardMapper)
    }

    pub(crate) fn parse_with_mapper(
        text: &str,
        mapper: &dyn PlatformKeyboardMapper,
    ) -> Result<Self, KeysError> {
        Self::parse_resolved(text, &|key| identity(key, mapper))
    }

    fn parse_resolved(
        text: &str,
        resolve: &impl Fn(&str) -> Result<String, String>,
    ) -> Result<Self, KeysError> {
        let entries: KeyEntries =
            serde_json::from_str(text).map_err(|e| KeysError::Json(e.to_string()))?;
        let mut keys = Self::defaults_resolved(resolve);
        let mut seen = HashMap::new();
        for (written, value) in entries.0 {
            let wrong = |problem| KeysError::Key {
                key: written.clone(),
                problem,
            };
            let key = resolve(&key(&written).map_err(wrong)?).map_err(wrong)?;
            if let Some(previous) = seen.insert(key.clone(), written.clone()) {
                return Err(wrong(format!(
                    "This is the same keystroke as \"{previous}\" in the file. Choose one spelling."
                )));
            }
            if value.is_null() {
                keys.0.remove(&key);
                continue;
            }
            let call = if let Some(name) = value.as_str() {
                Call::parse(name, &json!({}))
            } else if let Some(object) = value.as_object() {
                if object.keys().any(|k| k != "command" && k != "args") {
                    return Err(wrong("Use only command and args in a binding.".into()));
                }
                let name = object
                    .get("command")
                    .and_then(Value::as_str)
                    .ok_or_else(|| wrong("Give command a command name.".into()))?;
                Call::parse(name, object.get("args").unwrap_or(&json!({})))
            } else {
                return Err(wrong(
                    "Use a command name, {command, args}, or null to unbind.".into(),
                ));
            }
            .map_err(|e| wrong(e.to_string()))?;
            keys.0.insert(
                key,
                Binding {
                    call,
                    scope: Scope::Window,
                },
            );
        }
        Ok(keys)
    }

    pub(crate) fn report_value(&self, problem: Option<&KeysError>) -> Value {
        let resolved: BTreeMap<_, _> = self
            .0
            .iter()
            .map(|(key, binding)| {
                let mut value = binding.call.value();
                value["scope"] = json!(match binding.scope {
                    Scope::Window => "window",
                    Scope::Composer => "composer",
                });
                (key, value)
            })
            .collect();
        json!({"problem": problem.map(ToString::to_string), "resolved": resolved})
    }

    pub(crate) fn load(&self, cx: &App) -> Vec<LoadedBinding> {
        self.0
            .iter()
            .filter_map(|(key, binding)| {
                KeyBinding::load(key, Box::new(BoundCommand), None, false, None, cx)
                    .ok()
                    .map(|key| LoadedBinding {
                        key,
                        binding: binding.clone(),
                    })
            })
            .collect()
    }
}

pub(crate) struct LoadedBinding {
    key: KeyBinding,
    binding: Binding,
}

impl LoadedBinding {
    pub(crate) fn matches(&self, key: &Keystroke) -> bool {
        self.key.match_keystrokes(std::slice::from_ref(key)) == Some(false)
    }

    pub(crate) fn needs_composer(&self) -> bool {
        self.binding.scope == Scope::Composer
    }

    pub(crate) fn call(&self) -> &Call {
        &self.binding.call
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn calls_keys_and_reports_share_the_table() {
        let mut names = HashSet::new();
        for command in COMMANDS {
            assert!(names.insert(command.name));
            assert_eq!(command.id.command().name, command.name);
        }
        let own = Keys::default();
        for (key, binding) in &own.0 {
            assert_eq!(super::key(key).unwrap(), *key);
            let call = &binding.call;
            assert_eq!(
                Call::parse(call.id.command().name, &call.args.value()).unwrap(),
                *call
            );
        }
        let saved = Keys::parse(
            r#"{"ctrl-shift-m":"voice.mute",
            "ctrl-1":{"command":"lobby.switch","args":{"place":1}},
            "ctrl-alt-left":null}"#,
        )
        .unwrap();
        let report = saved.report_value(None);
        assert_eq!(report["problem"], Value::Null);
        assert_eq!(report["resolved"]["ctrl-shift-m"]["command"], "voice.mute");
        assert_eq!(report["resolved"]["ctrl-1"]["args"]["place"], 1);
        assert!(report["resolved"].get("ctrl-alt-left").is_none());
        assert_eq!(report["resolved"]["ctrl-,"]["command"], "settings.open");
        assert_eq!(Keys::parse("{}").unwrap(), own);
    }

    #[test]
    fn overrides_unbinds_and_duplicates_use_the_mapped_key() {
        for mapped in ["ctrl-+", "ctrl-="] {
            let resolve = |key: &str| {
                if key == "ctrl-shift-=" {
                    Ok(mapped.into())
                } else {
                    identity(key, &DummyKeyboardMapper)
                }
            };
            let keys = Keys::parse_resolved(r#"{"ctrl-shift-=":"voice.mute"}"#, &resolve).unwrap();
            let report = keys.report_value(None);
            assert_eq!(report["resolved"][mapped]["command"], "voice.mute");
            assert!(report["resolved"].get("ctrl-shift-=").is_none());
            for spelling in [mapped, "ctrl-shift-="] {
                let keys =
                    Keys::parse_resolved(&json!({spelling: null}).to_string(), &resolve).unwrap();
                assert!(keys.report_value(None)["resolved"].get(mapped).is_none());
            }
            let problem = Keys::parse_resolved(
                &json!({mapped: "voice.mute", "ctrl-shift-=": "voice.deafen"}).to_string(),
                &resolve,
            )
            .unwrap_err()
            .to_string();
            assert!(problem.contains(mapped) && problem.contains("ctrl-shift-="));
        }
    }

    #[test]
    fn every_problem_names_the_key_and_what_it_may_be() {
        for (input, expected) in [
            ("{", "JSON"),
            ("[]", "JSON object"),
            (r#"{"ctrl-m":"voice.mut"}"#, "voice.mute"),
            (r#"{"ctrl-1":"lobby.switch"}"#, "place"),
            (
                r#"{"ctrl-1":{"command":"lobby.switch","args":{"place":0}}}"#,
                "positive",
            ),
            (
                r#"{"ctrl-1":{"command":"lobby.switch","args":{"place":1,"address":"x"}}}"#,
                "OR address",
            ),
            (
                r#"{"ctrl-m":{"command":"voice.mute","args":{"member":"bob"}}}"#,
                "none",
            ),
            (
                r#"{"ctrl-m":{"command":"member.volume","args":{"member":"bob","percent":201}}}"#,
                "0 to 200",
            ),
            (
                r#"{"ctrl-m":{"command":"watch.start","args":{"member":""}}}"#,
                "member: name",
            ),
            (
                r#"{"ctrl-m":{"command":"voice.mute","wat":1}}"#,
                "only command and args",
            ),
            (r#"{"ctrl-m":{"args":{}}}"#, "command name"),
            (r#"{"ctrl-m":7}"#, "null to unbind"),
            (r#"{"ctrl-foo-bar":"voice.mute"}"#, "Invalid keystroke"),
            (r#"{"ctrl-k ctrl-m":"voice.mute"}"#, "one GPUI keystroke"),
            (r#"{"m":"voice.mute"}"#, "Text fields need"),
            (r#"{"enter":"voice.mute"}"#, "Text fields need"),
            (r#"{"ctrl-c":"voice.mute"}"#, "editing key"),
            (r#"{"CTRL-m":null,"ctrl-m":null}"#, "same keystroke"),
            (
                r#"{"ctrl-m":"voice.mute","ctrl-m":"voice.deafen"}"#,
                "ctrl-m",
            ),
            #[cfg(not(target_os = "macos"))]
            (r#"{"fn-m":"voice.mute"}"#, "Fn"),
        ] {
            let problem = Keys::parse(input).unwrap_err().to_string();
            assert!(problem.contains(expected), "{input}: {problem}");
            if let Ok(Value::Object(object)) = serde_json::from_str(input) {
                assert!(object.keys().any(|key| problem.contains(key)), "{problem}");
            }
        }
    }

    #[test]
    fn the_guide_is_the_same_table_including_arguments_and_words() {
        let guide = include_str!("../../custom/AGENTS.md");
        let table = guide
            .split("<!-- commands:start -->")
            .nth(1)
            .unwrap()
            .split("<!-- commands:end -->")
            .next()
            .unwrap();
        let rows: Vec<_> = table.lines().filter(|l| l.starts_with("| `")).collect();
        assert_eq!(rows.len(), COMMANDS.len());
        for command in COMMANDS {
            let row = format!(
                "| `{}` | {} | {} | {} |",
                command.name,
                command.arguments.description(),
                command.line,
                command.reach.words()
            );
            assert!(rows.contains(&row.as_str()), "guide omits or changes {row}");
        }
    }
}
