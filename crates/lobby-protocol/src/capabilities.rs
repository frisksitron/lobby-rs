//! Typed Lobby v1 capability identifiers and the canonical `ink => screen_share => voice` ladder.

use std::fmt;

/// Optional feature capabilities advertised in `LobbyInfo.capabilities`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Capability {
    Emotes7tv,
    Push,
    Voice,
    ScreenShare,
    Ink,
}

impl Capability {
    pub const ALL: [Self; 5] = [
        Self::Emotes7tv,
        Self::Push,
        Self::Voice,
        Self::ScreenShare,
        Self::Ink,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Emotes7tv => "emotes_7tv",
            Self::Push => "push",
            Self::Voice => "voice",
            Self::ScreenShare => "screen_share",
            Self::Ink => "ink",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "emotes_7tv" => Some(Self::Emotes7tv),
            "push" => Some(Self::Push),
            "voice" => Some(Self::Voice),
            "screen_share" => Some(Self::ScreenShare),
            "ink" => Some(Self::Ink),
            _ => None,
        }
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Capabilities resolved from `LobbyInfo.capabilities` with the strict dependency ladder
/// enforced (`ink` requires `screen_share`, which requires `voice`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Capabilities {
    pub emotes_7tv: bool,
    pub push: bool,
    pub voice: bool,
    pub screen_share: bool,
    pub ink: bool,
}

impl Capabilities {
    pub const ALL: Self = Self {
        emotes_7tv: true,
        push: true,
        voice: true,
        screen_share: true,
        ink: true,
    };

    pub fn from_advertised(advertised: &[String]) -> Self {
        let has = |cap: Capability| advertised.iter().any(|c| c == cap.as_str());
        let voice = has(Capability::Voice);
        let screen_share = voice && has(Capability::ScreenShare);
        let ink = screen_share && has(Capability::Ink);
        Self {
            emotes_7tv: has(Capability::Emotes7tv),
            push: has(Capability::Push),
            voice,
            screen_share,
            ink,
        }
    }

    pub const fn has(self, cap: Capability) -> bool {
        match cap {
            Capability::Emotes7tv => self.emotes_7tv,
            Capability::Push => self.push,
            Capability::Voice => self.voice,
            Capability::ScreenShare => self.screen_share,
            Capability::Ink => self.ink,
        }
    }

    pub fn to_advertised(self) -> Vec<String> {
        Capability::ALL
            .into_iter()
            .filter(|&cap| self.has(cap))
            .map(|cap| cap.as_str().to_owned())
            .collect()
    }
}

/// Normalizes an advertised capability list in place so `ink => screen_share => voice` always
/// holds while preserving any unknown forward-compatible capability strings.
pub fn normalize_capabilities(raw: Vec<String>) -> Vec<String> {
    let resolved = Capabilities::from_advertised(&raw);
    let mut out = Vec::with_capacity(raw.len());
    for entry in raw {
        if let Some(cap) = Capability::parse(&entry) {
            if resolved.has(cap) && !out.iter().any(|existing| existing == &entry) {
                out.push(entry);
            }
        } else if !out.iter().any(|existing| existing == &entry) {
            out.push(entry);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_ladder_enforces_voice_share_ink_order() {
        let only_ink = Capabilities::from_advertised(&["ink".into(), "push".into()]);
        assert!(!only_ink.voice);
        assert!(!only_ink.screen_share);
        assert!(!only_ink.ink);
        assert!(only_ink.push);

        let voice_and_ink = Capabilities::from_advertised(&["voice".into(), "ink".into()]);
        assert!(voice_and_ink.voice);
        assert!(!voice_and_ink.screen_share);
        assert!(!voice_and_ink.ink);

        let normalized = normalize_capabilities(vec![
            "voice".into(),
            "ink".into(),
            "future_ext".into(),
            "voice".into(),
        ]);
        assert_eq!(normalized, vec!["voice", "future_ext"]);
    }
}
