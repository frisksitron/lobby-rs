//! Built-in window keyboard shortcuts. GPUI's shared keymap (including text and menu bindings)
//! stays untouched.

use std::{collections::BTreeMap, rc::Rc};

use gpui_kit::{
    Action, App, AsKeystroke as _, KeyBinding, KeyBindingContextPredicate, KeybindingKeystroke,
    Keystroke, OperatingSystem, PlatformKeyboardMapper, actions,
};
use tracing::warn;

use super::{Args, COMMANDS, Call, Id, Scope};

actions!(lobby, [BoundCommand]);

/// Validates every keystroke in `keystrokes` before constructing a [`KeyBinding`]. Logs a warning
/// and returns `None` on invalid or empty input instead of panicking inside `KeyBinding::new`.
pub(crate) fn parse_keybinding<A: Action>(
    keystrokes: &str,
    action: A,
    context: Option<&str>,
    cx: &App,
) -> Option<KeyBinding> {
    let mut any = false;
    for stroke in keystrokes.split_whitespace() {
        any = true;
        match Keystroke::parse_with_os(stroke, os()) {
            Ok(parsed) if !parsed.key.is_empty() => {}
            Ok(_) => {
                warn!(keystrokes, stroke, "skipping keybinding with empty key");
                return None;
            }
            Err(err) => {
                warn!(keystrokes, stroke, %err, "skipping invalid keybinding");
                return None;
            }
        }
    }
    if !any {
        warn!(keystrokes, "skipping empty keybinding");
        return None;
    }
    let predicate = match context {
        Some(ctx) => match KeyBindingContextPredicate::parse(ctx) {
            Ok(pred) => Some(Rc::new(pred)),
            Err(err) => {
                warn!(
                    keystrokes,
                    context = ctx,
                    %err,
                    "skipping keybinding with invalid context"
                );
                return None;
            }
        },
        None => None,
    };
    match KeyBinding::load(keystrokes, Box::new(action), predicate, false, None, cx) {
        Ok(binding) => Some(binding),
        Err(err) => {
            warn!(keystrokes, %err, "skipping unloadable keybinding");
            None
        }
    }
}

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
                match identity(key, mapper) {
                    Ok(canonical) => {
                        bindings.insert(
                            canonical,
                            Binding {
                                call: Call::new(command.id, Args::None),
                                scope: command.scope,
                            },
                        );
                    }
                    Err(err) => {
                        warn!(key, %err, "skipping invalid default command keybinding");
                    }
                }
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
                parse_keybinding(key, BoundCommand, None, cx).map(|key| LoadedBinding {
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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{NoAction, TestAppContext};

    #[gpui_kit::test]
    fn parse_keybinding_accepts_valid_and_skips_invalid(cx: &mut TestAppContext) {
        cx.update(|cx| {
            assert!(parse_keybinding("ctrl-k", NoAction, None, cx).is_some());
            assert!(parse_keybinding("ctrl--", NoAction, None, cx).is_some());
            assert!(parse_keybinding("ctrl-shift-8", NoAction, Some("Composer"), cx).is_some());
            assert!(parse_keybinding("", NoAction, None, cx).is_none());
            assert!(parse_keybinding("   ", NoAction, None, cx).is_none());
            assert!(parse_keybinding("notamod-x", NoAction, None, cx).is_none());
            assert!(parse_keybinding("ctrl-", NoAction, None, cx).is_none());
            assert!(parse_keybinding("ctrl-k", NoAction, Some("((broken"), cx).is_none());
        });
    }

    #[gpui_kit::test]
    fn all_default_command_keys_parse_and_load(cx: &mut TestAppContext) {
        cx.update(|cx| {
            for command in COMMANDS {
                for key in command.keys {
                    assert!(
                        parse_keybinding(key, BoundCommand, None, cx).is_some(),
                        "default key {key:?} for {:?} must parse",
                        command.id
                    );
                }
            }
        });
    }
}
