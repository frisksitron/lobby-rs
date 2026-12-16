//! Clean bidirectional Markdown ↔ HTML conversion for Pidgin's IMHTML widget.

use crate::protocol::{Message, percent_encode_segment};

/// Escapes HTML special characters so untrusted Lobby message text never injects markup.
pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Converts Pidgin's outgoing IMHTML message string into clean Lobby Markdown.
pub fn html_to_markdown(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<'
            && let Some(end_rel) = html[i..].find('>')
        {
            let tag_raw = html[i + 1..i + end_rel].trim();
            let tag = tag_raw
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches('/')
                .to_ascii_lowercase();
            match tag.as_str() {
                "br" => out.push('\n'),
                "b" | "/b" | "strong" | "/strong" => out.push_str("**"),
                "i" | "/i" | "em" | "/em" => out.push('*'),
                "s" | "/s" | "strike" | "/strike" => out.push_str("~~"),
                "code" | "/code" => out.push('`'),
                _ => {}
            }
            i += end_rel + 1;
            continue;
        }
        if bytes[i] == b'&'
            && let Some(semi_rel) = html[i..].find(';')
            && semi_rel <= 10
        {
            let ent = &html[i + 1..i + semi_rel];
            let decoded = match ent {
                "lt" => Some('<'),
                "gt" => Some('>'),
                "amp" => Some('&'),
                "quot" => Some('"'),
                "apos" | "#39" => Some('\''),
                "nbsp" => Some(' '),
                _ => None,
            };
            if let Some(c) = decoded {
                out.push(c);
                i += semi_rel + 1;
                continue;
            }
        }
        let ch = html[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out.trim().to_owned()
}

/// Renders Lobby Markdown text safely to Pidgin IMHTML.
pub fn markdown_to_html(md: &str) -> String {
    let escaped = escape_html(md);
    // Inline formatting on already-escaped text: code spans first, then bold, then italic.
    let mut out = String::with_capacity(escaped.len() + 16);
    let chars: Vec<char> = escaped.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\n' {
            out.push_str("<br>");
            i += 1;
        } else if chars[i] == '`'
            && let Some(end) = chars[i + 1..].iter().position(|&c| c == '`')
            && end > 0
        {
            out.push_str("<code>");
            for &c in &chars[i + 1..i + 1 + end] {
                out.push(c);
            }
            out.push_str("</code>");
            i += end + 2;
        } else if i + 1 < chars.len()
            && chars[i] == '*'
            && chars[i + 1] == '*'
            && let Some(end) = find_double(&chars[i + 2..], '*')
            && end > 0
        {
            out.push_str("<b>");
            for &c in &chars[i + 2..i + 2 + end] {
                out.push(c);
            }
            out.push_str("</b>");
            i += end + 4;
        } else if chars[i] == '*'
            && let Some(end) = chars[i + 1..].iter().position(|&c| c == '*')
            && end > 0
        {
            out.push_str("<i>");
            for &c in &chars[i + 1..i + 1 + end] {
                out.push(c);
            }
            out.push_str("</i>");
            i += end + 2;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn find_double(slice: &[char], target: char) -> Option<usize> {
    slice
        .windows(2)
        .position(|w| w[0] == target && w[1] == target)
}

/// Formats a complete Lobby Message (reply quote + body + attachment links) as Pidgin IMHTML.
pub fn render_message_html(origin: &str, msg: &Message) -> String {
    let mut parts = Vec::new();
    if let Some(reply) = &msg.reply_to {
        if reply.deleted {
            parts.push("<i>&gt; [deleted message]</i>".to_owned());
        } else {
            let who = reply
                .author
                .as_ref()
                .map(|a| escape_html(&a.username))
                .unwrap_or_else(|| "unknown".to_owned());
            let snippet = reply
                .content
                .as_deref()
                .map(|s| {
                    let short: String = s.chars().take(80).collect();
                    escape_html(&short)
                })
                .unwrap_or_default();
            parts.push(format!("<i>&gt; {who}: {snippet}</i>"));
        }
    }
    if !msg.content.is_empty() {
        let mut body = markdown_to_html(&msg.content);
        if msg.edited_at.is_some() {
            body.push_str(" <i>(edited)</i>");
        }
        parts.push(body);
    }
    for att in &msg.attachments {
        let url = format!("{origin}/media/{}", percent_encode_segment(&att.id));
        let esc_url = escape_html(&url);
        let esc_name = escape_html(&att.name);
        parts.push(format!(
            "[attachment: <a href=\"{esc_url}\">{esc_name}</a> ({} B)]",
            att.size
        ));
    }
    parts.join("<br>")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_to_markdown_strips_tags_and_unescapes_entities() {
        assert_eq!(
            html_to_markdown("<b>hi</b> &lt;script&gt;<br><i>line 2</i> &amp; &quot;ok&quot;"),
            "**hi** <script>\n*line 2* & \"ok\""
        );
    }

    #[test]
    fn markdown_to_html_escapes_html_and_formats_inline() {
        assert_eq!(
            markdown_to_html("**bold** *it* `x < 1`\n<b>raw</b>"),
            "<b>bold</b> <i>it</i> <code>x &lt; 1</code><br>&lt;b&gt;raw&lt;/b&gt;"
        );
    }
}
