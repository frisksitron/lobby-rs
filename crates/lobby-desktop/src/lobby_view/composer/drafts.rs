//! Pure draft-text helpers for the composer: placeholder formatting, failed-send restoration,
//! and withdrawing a recovered draft without disturbing text typed since.

use std::time::Duration;

use lobby_client::copy;

/// A failed draft comes back into an empty composer only once the person has not typed for this
/// long, so a quick typist's next words never run into it (they go under it instead).
pub const RESTORE_AFTER_PAUSE: Duration = Duration::from_millis(700);

/// The longest Lobby name the composer's placeholder spells out. The placeholder cannot ellipsize
/// itself and would run into Send.
const PLACEHOLDER_NAME_MAX: usize = 28;

/// The composer's placeholder is the same whatever the connection does.
pub fn composer_placeholder(lobby: &str) -> String {
    let lobby = lobby.trim();
    if lobby.is_empty() {
        return copy::COMPOSER_PLACEHOLDER.to_owned();
    }
    let shown = if lobby.chars().count() > PLACEHOLDER_NAME_MAX {
        let cut: String = lobby.chars().take(PLACEHOLDER_NAME_MAX - 1).collect();
        let cut = match cut.rfind(' ') {
            Some(at) if at > 8 => &cut[..at],
            _ => cut.as_str(),
        };
        format!("{}…", cut.trim_end())
    } else {
        lobby.to_owned()
    };
    format!("{} {shown}", copy::COMPOSER_PLACEHOLDER)
}

/// The composer after a failed send. An empty composer gets the draft back as it was, caret at
/// its end. Otherwise the draft goes on its own line above what was typed since, with the caret
/// left where the person is typing.
pub fn restore_draft(current: &str, caret: usize, draft: &str) -> (String, usize) {
    if current.trim().is_empty() {
        (draft.to_owned(), draft.len())
    } else {
        (
            format!("{draft}\n{current}"),
            caret.min(current.len()) + draft.len() + 1,
        )
    }
}

pub fn withdraw_draft(current: &str, draft: &str) -> Option<String> {
    restored_draft_range(current, draft)
        .map(|range| format!("{}{}", &current[..range.start], &current[range.end..]))
}

pub(super) fn restored_draft_range(current: &str, draft: &str) -> Option<std::ops::Range<usize>> {
    if current == draft {
        return Some(0..current.len());
    }
    if let Some(rest) = current.strip_suffix(draft)
        && let Some(rest) = rest.strip_suffix('\n')
    {
        return Some(rest.len()..current.len());
    }
    if let Some(rest) = current.strip_prefix(draft)
        && let Some(rest) = rest.strip_prefix('\n')
    {
        return Some(0..current.len() - rest.len());
    }
    current
        .find(&format!("\n{draft}\n"))
        .map(|at| at..at + draft.len() + 1)
}
