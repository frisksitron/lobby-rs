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
    let mut link_href: Option<String> = None;
    let mut link_text = String::new();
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
                "br" => push_target(&mut out, &mut link_href, &mut link_text, "\n"),
                "/p" | "/div" => {
                    if link_href.is_none() && !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
                "b" | "/b" | "strong" | "/strong" => {
                    push_target(&mut out, &mut link_href, &mut link_text, "**");
                }
                "i" | "/i" | "em" | "/em" => {
                    push_target(&mut out, &mut link_href, &mut link_text, "*");
                }
                "s" | "/s" | "strike" | "/strike" => {
                    push_target(&mut out, &mut link_href, &mut link_text, "~~");
                }
                "code" | "/code" => {
                    push_target(&mut out, &mut link_href, &mut link_text, "`");
                }
                "a" => {
                    if let Some(href) = extract_href(tag_raw) {
                        link_href = Some(href);
                        link_text.clear();
                    }
                }
                "/a" => {
                    if let Some(href) = link_href.take() {
                        let label = link_text.trim();
                        if label.is_empty() || label == href {
                            out.push_str(&href);
                        } else {
                            out.push('[');
                            out.push_str(label);
                            out.push_str("](");
                            out.push_str(&href);
                            out.push(')');
                        }
                        link_text.clear();
                    }
                }
                _ => {}
            }
            i += end_rel + 1;
            continue;
        }
        if bytes[i] == b'&'
            && let Some(semi_rel) = html[i..].find(';')
            && semi_rel <= 12
        {
            let ent = &html[i + 1..i + semi_rel];
            if let Some(c) = decode_html_entity(ent) {
                push_char_target(&mut out, &mut link_href, &mut link_text, c);
                i += semi_rel + 1;
                continue;
            }
        }
        let ch = html[i..].chars().next().unwrap();
        push_char_target(&mut out, &mut link_href, &mut link_text, ch);
        i += ch.len_utf8();
    }
    if let Some(href) = link_href {
        out.push_str(&href);
    }
    out.trim().to_owned()
}

fn push_target(out: &mut String, link_href: &mut Option<String>, link_text: &mut String, s: &str) {
    if link_href.is_some() {
        link_text.push_str(s);
    } else {
        out.push_str(s);
    }
}

fn push_char_target(
    out: &mut String,
    link_href: &mut Option<String>,
    link_text: &mut String,
    c: char,
) {
    if link_href.is_some() {
        link_text.push(c);
    } else {
        out.push(c);
    }
}

fn extract_href(tag_raw: &str) -> Option<String> {
    let lower = tag_raw.to_ascii_lowercase();
    let pos = lower.find("href=")?;
    let rest = tag_raw[pos + 5..].trim_start();
    let raw = if let Some(after) = rest.strip_prefix('"') {
        after.split('"').next()?
    } else if let Some(after) = rest.strip_prefix('\'') {
        after.split('\'').next()?
    } else {
        rest.split_whitespace().next()?
    };
    let mut unescaped = String::with_capacity(raw.len());
    let mut i = 0;
    let b = raw.as_bytes();
    while i < b.len() {
        if b[i] == b'&'
            && let Some(semi) = raw[i..].find(';')
            && semi <= 12
            && let Some(c) = decode_html_entity(&raw[i + 1..i + semi])
        {
            unescaped.push(c);
            i += semi + 1;
            continue;
        }
        let ch = raw[i..].chars().next().unwrap();
        unescaped.push(ch);
        i += ch.len_utf8();
    }
    (!unescaped.is_empty()).then_some(unescaped)
}

fn decode_html_entity(ent: &str) -> Option<char> {
    match ent {
        "lt" => Some('<'),
        "gt" => Some('>'),
        "amp" => Some('&'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        s if s.starts_with("#x") || s.starts_with("#X") => u32::from_str_radix(&s[2..], 16)
            .ok()
            .and_then(char::from_u32),
        s if s.starts_with('#') => s[1..].parse::<u32>().ok().and_then(char::from_u32),
        _ => None,
    }
}

/// Renders Lobby Markdown text safely to Pidgin IMHTML.
pub fn markdown_to_html(md: &str) -> String {
    let mut out = String::with_capacity(md.len() + 16);
    let chars: Vec<char> = md.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\n' {
            out.push_str("<br>");
            i += 1;
        } else if i + 2 < chars.len()
            && chars[i] == '`'
            && chars[i + 1] == '`'
            && chars[i + 2] == '`'
            && let Some(end) = find_triple(&chars[i + 3..], '`')
        {
            let mut inner = &chars[i + 3..i + 3 + end];
            // Strip optional language tag line after opening fence.
            if let Some(nl) = inner.iter().position(|&c| c == '\n') {
                inner = &inner[nl + 1..];
            }
            if inner.last() == Some(&'\n') {
                inner = &inner[..inner.len() - 1];
            }
            out.push_str("<code>");
            let code_text: String = inner.iter().collect();
            out.push_str(&escape_html(&code_text).replace('\n', "<br>"));
            out.push_str("</code>");
            i += end + 6;
        } else if chars[i] == '`'
            && let Some(end) = chars[i + 1..].iter().position(|&c| c == '`')
            && end > 0
        {
            out.push_str("<code>");
            let span: String = chars[i + 1..i + 1 + end].iter().collect();
            out.push_str(&escape_html(&span));
            out.push_str("</code>");
            i += end + 2;
        } else if chars[i] == '['
            && let Some((label, url, consumed)) = parse_markdown_link(&chars[i..])
        {
            out.push_str("<a href=\"");
            out.push_str(&escape_html(&url));
            out.push_str("\">");
            out.push_str(&escape_html(&label));
            out.push_str("</a>");
            i += consumed;
        } else if i + 1 < chars.len()
            && chars[i] == '*'
            && chars[i + 1] == '*'
            && let Some(end) = find_double(&chars[i + 2..], '*')
            && end > 0
        {
            out.push_str("<b>");
            let span: String = chars[i + 2..i + 2 + end].iter().collect();
            out.push_str(&escape_html(&span));
            out.push_str("</b>");
            i += end + 4;
        } else if i + 1 < chars.len()
            && chars[i] == '~'
            && chars[i + 1] == '~'
            && let Some(end) = find_double(&chars[i + 2..], '~')
            && end > 0
        {
            out.push_str("<s>");
            let span: String = chars[i + 2..i + 2 + end].iter().collect();
            out.push_str(&escape_html(&span));
            out.push_str("</s>");
            i += end + 4;
        } else if chars[i] == '*'
            && i + 1 < chars.len()
            && !chars[i + 1].is_whitespace()
            && let Some(end) = chars[i + 1..].iter().position(|&c| c == '*')
            && end > 0
            && !chars[i + end].is_whitespace()
        {
            out.push_str("<i>");
            let span: String = chars[i + 1..i + 1 + end].iter().collect();
            out.push_str(&escape_html(&span));
            out.push_str("</i>");
            i += end + 2;
        } else {
            match chars[i] {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&#39;"),
                c => out.push(c),
            }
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

fn find_triple(slice: &[char], target: char) -> Option<usize> {
    slice
        .windows(3)
        .position(|w| w[0] == target && w[1] == target && w[2] == target)
}

fn parse_markdown_link(slice: &[char]) -> Option<(String, String, usize)> {
    let close_bracket = slice[1..].iter().position(|&c| c == ']')? + 1;
    if close_bracket <= 1 || slice.get(close_bracket + 1) != Some(&'(') {
        return None;
    }
    let url_start = close_bracket + 2;
    let close_paren = slice[url_start..].iter().position(|&c| c == ')')? + url_start;
    let label: String = slice[1..close_bracket].iter().collect();
    let url: String = slice[url_start..close_paren].iter().collect();
    if !(url.starts_with("http://") || url.starts_with("https://"))
        || url.chars().any(char::is_whitespace)
    {
        return None;
    }
    Some((label, url, close_paren + 1))
}

fn format_bytes(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    const GB: u64 = 1024 * MB;
    if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.1} KB", bytes as f64 / KB as f64)
    } else {
        format!("{bytes} B")
    }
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
                    let flat: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
                    let mut chars = flat.chars();
                    let short: String = chars.by_ref().take(80).collect();
                    if chars.next().is_some() {
                        format!("{}…", escape_html(&short))
                    } else {
                        escape_html(&short)
                    }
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
            "[attachment: <a href=\"{esc_url}\">{esc_name}</a> ({})]",
            format_bytes(att.size)
        ));
    }
    if msg.content.is_empty() && msg.edited_at.is_some() {
        parts.push("<i>(edited)</i>".to_owned());
    }
    parts.join("<br>")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_to_markdown_strips_tags_links_and_unescapes_entities() {
        assert_eq!(
            html_to_markdown(
                "<b>hi</b> &lt;script&gt;<br><i>line 2</i> &amp; &quot;ok&quot; &#x27;"
            ),
            "**hi** <script>\n*line 2* & \"ok\" '"
        );
        assert_eq!(
            html_to_markdown("<p>one</p><p><a href=\"https://example.com\">site</a></p>"),
            "one\n[site](https://example.com)"
        );
        assert_eq!(
            html_to_markdown("<a href=\"https://example.com\">https://example.com</a>"),
            "https://example.com"
        );
    }

    #[test]
    fn markdown_to_html_escapes_html_and_formats_inline() {
        assert_eq!(
            markdown_to_html("**bold** *it* ~~gone~~ `x < 1`\n<b>raw</b>"),
            "<b>bold</b> <i>it</i> <s>gone</s> <code>x &lt; 1</code><br>&lt;b&gt;raw&lt;/b&gt;"
        );
        assert_eq!(markdown_to_html("2 * 3 * 4"), "2 * 3 * 4");
        assert_eq!(
            markdown_to_html("[docs](https://example.com/a?b=1&c=2)"),
            "<a href=\"https://example.com/a?b=1&amp;c=2\">docs</a>"
        );
        assert_eq!(
            markdown_to_html("```rust\nlet x = 1 < 2;\n```"),
            "<code>let x = 1 &lt; 2;</code>"
        );
    }
}
