//! Inline search-match highlighting for the chat feed's `TextView::markdown`.

use gpui_kit::{
    App, FontWeight, ParentElement as _, Styled as _, Window,
    base::{
        InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin,
        markdown_ast::Node,
    },
    div,
};

use crate::kit::ActiveTheme as _;
use crate::scale::{CONTROL_RADIUS, u};
use crate::ui;

const PLUGIN_NAME: &str = "lobby-hit";
const HIT_SCHEME: &str = "lobby-hit:";

/// Extracts lowercase, deduplicated search terms (longest first) from a raw query.
pub(super) fn search_terms(query: &str) -> Vec<String> {
    let mut terms: Vec<String> = query
        .split_whitespace()
        .map(|t| {
            t.chars()
                .filter(|c| !c.is_control())
                .collect::<String>()
                .to_lowercase()
        })
        .filter(|t| !t.is_empty() && t.chars().any(char::is_alphanumeric))
        .collect();
    terms.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    terms.dedup();
    terms
}

/// Wraps case-insensitive matches of `terms` in `[match](lobby-hit:)` outside code spans, fenced
/// code blocks, and Markdown link targets.
pub(super) fn highlight_markdown(markdown: &str, terms: &[String]) -> String {
    if terms.is_empty() || markdown.is_empty() {
        return markdown.to_owned();
    }
    let bytes = markdown.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len + 32);
    let mut i = 0;
    let mut seg_start = 0;
    let mut in_fence = false;

    while i < len {
        // Fenced code blocks at start of line.
        if (i == 0 || bytes[i - 1] == b'\n') && markdown[i..].starts_with("```") {
            if in_fence {
                out.push_str(&markdown[seg_start..i]);
            } else {
                flush_segment(&mut out, &markdown[seg_start..i], terms);
            }
            let line_end = markdown[i..].find('\n').map_or(len, |off| i + off + 1);
            out.push_str(&markdown[i..line_end]);
            in_fence = !in_fence;
            i = line_end;
            seg_start = i;
            continue;
        }
        if in_fence {
            i += 1;
            continue;
        }
        // Inline code spans: skip matching backtick runs verbatim.
        if bytes[i] == b'`' {
            flush_segment(&mut out, &markdown[seg_start..i], terms);
            let tick_start = i;
            while i < len && bytes[i] == b'`' {
                i += 1;
            }
            let ticks = &markdown[tick_start..i];
            if let Some(close) = markdown[i..].find(ticks) {
                let end = i + close + ticks.len();
                out.push_str(&markdown[tick_start..end]);
                i = end;
            } else {
                out.push_str(ticks);
            }
            seg_start = i;
            continue;
        }
        // Markdown links `[label](url)`: skip the whole link so we never nest links or break URLs.
        if bytes[i] == b'['
            && let Some(end) = skip_markdown_link(markdown, i)
        {
            flush_segment(&mut out, &markdown[seg_start..i], terms);
            out.push_str(&markdown[i..end]);
            i = end;
            seg_start = i;
            continue;
        }
        i += 1;
    }
    if in_fence {
        out.push_str(&markdown[seg_start..]);
    } else {
        flush_segment(&mut out, &markdown[seg_start..], terms);
    }
    out
}

fn skip_markdown_link(s: &str, open_bracket: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = open_bracket + 1;
    let mut depth = 1usize;
    while i < bytes.len() && depth > 0 {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => i += 2,
            b'[' => {
                depth += 1;
                i += 1;
            }
            b']' => {
                depth -= 1;
                i += 1;
            }
            b'\n' => return None,
            _ => i += 1,
        }
    }
    if depth != 0 || i >= bytes.len() || bytes[i] != b'(' {
        return None;
    }
    i += 1;
    let mut parens = 1usize;
    while i < bytes.len() && parens > 0 {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => i += 2,
            b'(' => {
                parens += 1;
                i += 1;
            }
            b')' => {
                parens -= 1;
                i += 1;
            }
            b'\n' => return None,
            _ => i += 1,
        }
    }
    (parens == 0).then_some(i)
}

fn flush_segment(out: &mut String, segment: &str, terms: &[String]) {
    if segment.is_empty() {
        return;
    }
    // Map each char in `segment` to its start byte offset and lowercase chars so Unicode case
    // folding (even when byte lengths differ) never slices mid-character.
    let chars: Vec<(usize, char)> = segment.char_indices().collect();
    let mut lower = String::with_capacity(segment.len());
    let mut orig_pos: Vec<usize> = Vec::with_capacity(segment.len());
    for &(byte_ix, ch) in &chars {
        for lc in ch.to_lowercase() {
            let start = lower.len();
            lower.push(lc);
            for _ in start..lower.len() {
                orig_pos.push(byte_ix);
            }
        }
    }
    orig_pos.push(segment.len());

    let mut pos = 0usize;
    let mut last_orig = 0usize;
    while pos < lower.len() {
        let mut matched_len = 0usize;
        for term in terms {
            if lower[pos..].starts_with(term.as_str()) {
                matched_len = term.len();
                break;
            }
        }
        if matched_len > 0 {
            let orig_start = orig_pos[pos];
            let orig_end = orig_pos[pos + matched_len];
            if orig_start >= last_orig && orig_end > orig_start {
                out.push_str(&segment[last_orig..orig_start]);
                let raw = &segment[orig_start..orig_end];
                out.push('[');
                for c in raw.chars() {
                    if matches!(c, '[' | ']' | '\\') {
                        out.push('\\');
                    }
                    out.push(c);
                }
                out.push_str("](lobby-hit:)");
                last_orig = orig_end;
            }
            pos += matched_len;
        } else {
            let ch = lower[pos..].chars().next().expect("non-empty slice");
            pos += ch.len_utf8();
        }
    }
    out.push_str(&segment[last_orig..]);
}

pub(super) struct SearchHighlight {
    mine: bool,
}

impl SearchHighlight {
    pub(super) fn new(mine: bool) -> Self {
        Self { mine }
    }
}

impl MarkdownPlugin for SearchHighlight {
    fn name(&self) -> &str {
        PLUGIN_NAME
    }

    fn parse(&self, node: &Node, _: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Link(link) = node else { return None };
        if link.url != HIT_SCHEME {
            return None;
        }
        let words: String = link
            .children
            .iter()
            .filter_map(|c| match c {
                Node::Text(t) => Some(t.value.as_str()),
                _ => None,
            })
            .collect();
        Some(MarkdownNode::new(PLUGIN_NAME, ()).text(words))
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let fill = if self.mine {
            gpui_kit::white().opacity(0.28)
        } else {
            cx.theme().warning.opacity(0.32)
        };
        let words = node.as_text().to_owned();
        Some(InlineElement::new(
            div()
                .flex()
                .items_center()
                .h(context.line_height())
                .px(u(2.))
                .rounded(u(ui::nested_radius(CONTROL_RADIUS, 4.)))
                .bg(fill)
                .text_size(context.font_size())
                .line_height(context.line_height())
                .font_weight(FontWeight::SEMIBOLD)
                .child(words),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_matches_outside_code_and_links() {
        let terms = search_terms("rock fuel");
        let md = "Check **Rocket** `rocket` [rocket](https://rocket.test) and fuel!";
        let got = highlight_markdown(md, &terms);
        assert_eq!(
            got,
            "Check **[Rock](lobby-hit:)et** `rocket` [rocket](https://rocket.test) and [fuel](lobby-hit:)!"
        );
    }

    #[test]
    fn skips_fenced_code_blocks_and_handles_unicode() {
        let terms = search_terms("café");
        let md = "```\ncafé\n```\nMeet at CAFÉ now";
        let got = highlight_markdown(md, &terms);
        assert_eq!(got, "```\ncafé\n```\nMeet at [CAFÉ](lobby-hit:) now");
    }
}
