//! Built-in window keyboard shortcuts. GPUI's shared keymap (including text and menu bindings)
//! stays untouched.

use std::collections::BTreeMap;

use gpui_kit::{
    App, AsKeystroke as _, KeyBinding, KeybindingKeystroke, Keystroke, OperatingSystem,
    PlatformKeyboardMapper, actions,
};

use super::{Args, COMMANDS, Call, Id, Scope};

actions!(lobby, [BoundCommand]);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Binding {
    call: Call,
    scope: Scope,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Keys(BTreeMap<String, Binding>);

impl Keys {
    pub(crate) fn defaults(mapper: &dyn PlatformKeyboardMapper) -> Self {
        let mut bindings = BTreeMap::new();
        for command in COMMANDS {
            for key in command.keys {
                bindings.insert(
                    identity(key, mapper).expect("default keys parse"),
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

fn os() -> OperatingSystem {
    if cfg!(target_os = "macos") {
        OperatingSystem::Mac
    } else if cfg!(target_os = "windows") {
        OperatingSystem::Windows
    } else {
        OperatingSystem::Linux
    }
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
