//! A Message's Markdown for display. The renderer (gpui-component's Markdown view) reads a wider
//! dialect than Messages are written in: it draws raw HTML, loads images and joins the lines of a
//! paragraph. So the content is parsed in the chat dialect and written back as Markdown that the
//! renderer cannot misread: every character of text escaped, a line break a hard break, links only
//! to absolute http, https and mailto URLs, and what chat has no construct for (raw HTML, images,
//! tables, task boxes, math, footnotes) as its text.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeSet, HashMap, HashSet},
    ops::Range,
};

use lobby_protocol::{EVERYONE, Emote, EmoteName, SevenTvId, Username, content};
use markdown::mdast::{List, Node};

use crate::{compose::longest_run, links::is_external_link};

/// The scheme of a mention in the Markdown for the renderer: `[\@Alice](<lobby-mention:alice>)`.
/// A link a Member types never keeps it (`is_external_link`), so only this module writes one.
pub const MENTION_SCHEME: &str = "lobby-mention:";

/// The scheme of a 7TV emote in the Markdown for the renderer:
/// `[\:catJAM\:](<lobby-emote:01F6...?w=64&h=64>)`.
pub const EMOTE_SCHEME: &str = "lobby-emote:";

/// Most inline `:name:` emotes rendered in a single Message, so a wall of hundreds of emotes
/// never stalls layout or animation. Any beyond this stay plain text.
pub const MESSAGE_EMOTES_MAX: usize = 64;

/// One Lobby emote entry used when resolving `:name:` tokens in chat messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmoteEntry {
    pub name: EmoteName,
    pub id: SevenTvId,
    pub width: u16,
    pub height: u16,
}

/// The `:name:` emotes available in a Lobby, keyed by lowercase name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmoteMap(HashMap<String, EmoteEntry>);

impl EmoteMap {
    pub fn of<'a>(emotes: impl IntoIterator<Item = &'a Emote>) -> Self {
        let map = emotes
            .into_iter()
            .map(|e| {
                (
                    e.name.as_str().to_lowercase(),
                    EmoteEntry {
                        name: e.name.clone(),
                        id: e.seven_tv_id.clone(),
                        width: e.width,
                        height: e.height,
                    },
                )
            })
            .collect();
        Self(map)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get(&self, name: &str) -> Option<&EmoteEntry> {
        self.0.get(&name.to_lowercase())
    }

    /// True if any emote in the map starts with `prefix` (case-insensitive).
    pub fn has_prefix(&self, prefix: &str) -> bool {
        let lower = prefix.to_lowercase();
        self.0.keys().any(|k| k.starts_with(&lower))
    }
}

/// A `:name:` emote token in plain text that [`EmoteMap`] resolves.
pub(crate) struct EmoteMatch<'a> {
    pub range: Range<usize>,
    pub entry: &'a EmoteEntry,
}

/// One piece of plain text split around `:name:` emotes (used for single-line reply previews).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmoteSegment<'a> {
    Text(&'a str),
    Emote(&'a EmoteEntry),
}

/// Splits `text` into alternating plain-text slices and resolved `:name:` emotes, rendering at
/// most `max_emotes` emotes. Truncated emote tokens at the end of a preview (`:peepoGigg…`) and
/// emotes past `max_emotes` collapse to `"…"` instead of leaking raw `:name:` text.
pub fn split_emotes<'a>(
    text: &'a str,
    emotes: &'a EmoteMap,
    max_emotes: usize,
) -> Vec<EmoteSegment<'a>> {
    if text.is_empty() {
        return Vec::new();
    }
    if emotes.is_empty() || max_emotes == 0 || !text.contains(':') {
        return vec![EmoteSegment::Text(text)];
    }
    let mut parts = Vec::new();
    let mut cursor = 0;
    for (count, found) in emotes_in(text, emotes).enumerate() {
        if count >= max_emotes {
            let before = text[cursor..found.range.start].trim_end();
            if !before.is_empty() {
                parts.push(EmoteSegment::Text(before));
            }
            parts.push(EmoteSegment::Text("…"));
            return parts;
        }
        if found.range.start > cursor {
            parts.push(EmoteSegment::Text(&text[cursor..found.range.start]));
        }
        parts.push(EmoteSegment::Emote(found.entry));
        cursor = found.range.end;
    }
    if cursor < text.len() {
        let tail = &text[cursor..];
        if let Some(clean) = strip_truncated_emote_tail(tail, emotes) {
            if !clean.is_empty() {
                parts.push(EmoteSegment::Text(clean));
            }
            parts.push(EmoteSegment::Text("…"));
        } else {
            parts.push(EmoteSegment::Text(tail));
        }
    }
    parts
}

/// If `tail` ends with a snippet ellipsis right after an unclosed `:<prefix>` that begins an
/// emote in `emotes`, returns the text before that partial token (trimmed of trailing spaces).
fn strip_truncated_emote_tail<'a>(tail: &'a str, emotes: &EmoteMap) -> Option<&'a str> {
    let before_dots = tail
        .strip_suffix('…')
        .or_else(|| tail.strip_suffix("..."))?;
    let colon = before_dots.rfind(':')?;
    let prefix = &before_dots[colon + 1..];
    if !prefix.chars().all(is_name_char) {
        return None;
    }
    if prefix.is_empty() || emotes.has_prefix(prefix) {
        Some(before_dots[..colon].trim_end())
    } else {
        None
    }
}

/// All `:name:` emote tokens in `value`, in order.
pub(crate) fn emotes_in<'a>(
    value: &'a str,
    emotes: &'a EmoteMap,
) -> impl Iterator<Item = EmoteMatch<'a>> {
    let mut after = 0;
    std::iter::from_fn(move || {
        if emotes.is_empty() {
            return None;
        }
        while let Some(start) = value[after..].find(':').map(|i| i + after) {
            let body_start = start + 1;
            let name_len = value[body_start..]
                .find(|c| !is_name_char(c))
                .unwrap_or(value.len() - body_start);
            let body_end = body_start + name_len;
            if name_len > 0 && value.as_bytes().get(body_end) == Some(&b':') {
                let candidate = &value[body_start..body_end];
                if let Some(entry) = emotes.get(candidate) {
                    let end = body_end + 1;
                    after = end;
                    return Some(EmoteMatch {
                        range: start..end,
                        entry,
                    });
                }
            }
            // Advance past the opening colon; if another colon follows at body_end it could start
            // the next `:emote:`.
            after = body_start;
        }
        None
    })
}

/// The usernames a Message can mention: the current Members', lowercase, and `everyone`. `@name`
/// of a Member who left stays text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MentionNames(HashSet<String>);

impl MentionNames {
    pub fn of<'a>(names: impl IntoIterator<Item = &'a Username>) -> Self {
        let mut names: HashSet<String> = names
            .into_iter()
            .map(|n| n.as_str().to_lowercase())
            .collect();
        names.insert(EVERYONE.to_owned());
        Self(names)
    }
}

/// An `@name` in some text that [`MentionNames`] holds: the bytes from the `@` to the end of the
/// name, and the name as typed.
pub(crate) struct Mention<'a> {
    pub range: Range<usize>,
    pub name: &'a str,
}

/// The mentions in `value`, in order: the `@` has no name character before it, and the whole run
/// of name characters after it is a name in `names` (any case).
pub(crate) fn mentions_in<'a>(
    value: &'a str,
    names: &'a MentionNames,
) -> impl Iterator<Item = Mention<'a>> {
    let mut after = 0;
    std::iter::from_fn(move || {
        while let Some(at) = value[after..].find('@').map(|i| i + after) {
            after = at + 1;
            let boundary = value[..at]
                .chars()
                .next_back()
                .is_none_or(|c| !is_name_char(c));
            let name_len = value[after..]
                .find(|c| !is_name_char(c))
                .unwrap_or(value.len() - after);
            let name = &value[after..after + name_len];
            if boundary && names.0.contains(&name.to_lowercase()) {
                after += name_len;
                return Some(Mention {
                    range: at..after,
                    name,
                });
            }
        }
        None
    })
}

/// A Message's content, parsed once: Markdown for the renderer and the plain text it reads as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageText {
    pub markdown: String,
    pub plain: String,
    ends_in_paragraph: bool,
    emote_only: bool,
    mentions: BTreeSet<String>,
}

impl MessageText {
    /// Content with nothing to read once parsed ("-", "1.", "> ") shows as typed.
    pub fn of(text: &str) -> MessageText {
        MessageText::of_in(text, &MentionNames::default())
    }

    /// Like [`MessageText::of`], and `@name` is a mention when `name` is in `names`, no letter,
    /// digit, `_` or `-` comes before the `@`, and the whole run of those after it is the name
    /// (any case). Code, code blocks and links hold none.
    pub fn of_in(text: &str, names: &MentionNames) -> MessageText {
        MessageText::of_in_with_emotes(text, names, &EmoteMap::default())
    }

    /// Like [`MessageText::of_in`], and `:name:` tokens matching `emotes` become inline emotes
    /// outside code, code blocks and links.
    pub fn of_in_with_emotes(text: &str, names: &MentionNames, emotes: &EmoteMap) -> MessageText {
        let root = content::parse(text).ok();
        let plain = root.as_ref().map_or_else(|| text.to_owned(), plain_of);
        let Some(root) = root.filter(|_| !plain.trim().is_empty()) else {
            let plain = if plain.trim().is_empty() {
                text.trim().to_owned()
            } else {
                plain
            };
            return MessageText {
                markdown: literal(text),
                ends_in_paragraph: !plain.is_empty(),
                emote_only: false,
                plain,
                mentions: BTreeSet::new(),
            };
        };
        let mut defs = HashMap::new();
        collect_definitions(&root, &mut defs);
        let writer = Writer {
            defs,
            names,
            emotes,
            mentioned: RefCell::default(),
            in_link: Cell::new(false),
            emote_count: Cell::new(0),
            has_other_content: Cell::new(false),
        };
        let markdown = writer.blocks(children(&root), "\n\n");
        let top = children(&root);
        let non_empty_blocks: Vec<&Node> = top
            .iter()
            .filter(|node| !writer.block(node).trim().is_empty())
            .collect();
        let ends_in_paragraph = non_empty_blocks
            .last()
            .is_some_and(|node| matches!(node, Node::Paragraph(_)));
        let single_paragraph =
            non_empty_blocks.len() == 1 && matches!(non_empty_blocks[0], Node::Paragraph(_));
        let emote_count = writer.emote_count.get();
        let emote_only =
            single_paragraph && (1..=8).contains(&emote_count) && !writer.has_other_content.get();
        MessageText {
            markdown,
            plain,
            ends_in_paragraph,
            emote_only,
            mentions: writer.mentioned.into_inner(),
        }
    }

    /// Whether the Message mentions the Member with this username, by name or as `@everyone`.
    pub fn mentions(&self, username: &Username) -> bool {
        self.mentions.contains(&username.as_str().to_lowercase())
            || self.mentions.contains(EVERYONE)
    }

    /// Whether the last displayed top-level block is a paragraph, with room for inline content.
    pub fn ends_in_paragraph(&self) -> bool {
        self.ends_in_paragraph
    }

    /// Whether the Message consists solely of 1–8 emotes (rendered jumbo-sized in the feed).
    pub fn is_emote_only(&self) -> bool {
        self.emote_only
    }
}

fn children(node: &Node) -> &[Node] {
    node.children().map_or(&[], Vec::as_slice)
}

fn literal(text: &str) -> String {
    text.trim()
        .split("\n\n")
        .map(|paragraph| {
            paragraph
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| escape(l.trim_end()))
                .collect::<Vec<_>>()
                .join("\\\n")
        })
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn collect_definitions(node: &Node, defs: &mut HashMap<String, String>) {
    if let Node::Definition(d) = node {
        defs.entry(d.identifier.clone())
            .or_insert_with(|| d.url.clone());
    }
    for child in children(node) {
        collect_definitions(child, defs);
    }
}

struct Writer<'a> {
    defs: HashMap<String, String>,
    names: &'a MentionNames,
    emotes: &'a EmoteMap,
    /// Lowercase names of the mentions written so far.
    mentioned: RefCell<BTreeSet<String>>,
    /// Inside a link's words, where a mention or emote would nest a link in a link.
    in_link: Cell<bool>,
    emote_count: Cell<usize>,
    has_other_content: Cell<bool>,
}

impl Writer<'_> {
    fn blocks(&self, nodes: &[Node], sep: &str) -> String {
        nodes
            .iter()
            .map(|n| self.block(n))
            .filter(|b| !b.trim().is_empty())
            .collect::<Vec<_>>()
            .join(sep)
    }

    fn block(&self, node: &Node) -> String {
        match node {
            Node::Paragraph(p) => self.inlines(&p.children),
            Node::Heading(h) => {
                let text = self.inlines(&h.children).replace("\\\n", " ");
                format!("{} {text}", "#".repeat(usize::from(h.depth)))
            }
            Node::ThematicBreak(_) => "***".to_owned(),
            Node::Blockquote(b) => self
                .blocks(&b.children, "\n\n")
                .lines()
                .map(|l| {
                    if l.is_empty() {
                        ">".to_owned()
                    } else {
                        format!("> {l}")
                    }
                })
                .collect::<Vec<_>>()
                .join("\n"),
            Node::List(list) => self.list(list),
            Node::Code(code) => {
                let fence = "`".repeat(longest_run(&code.value, '`').max(2) + 1);
                format!("{fence}\n{}\n{fence}", code.value)
            }
            Node::Table(table) => table
                .children
                .iter()
                .map(|row| {
                    children(row)
                        .iter()
                        .map(|cell| self.inlines(children(cell)))
                        .collect::<Vec<_>>()
                        .join(" \\| ")
                })
                .collect::<Vec<_>>()
                .join("\n\n"),
            Node::Definition(_) => String::new(),
            Node::Html(h) => literal(&h.value),
            Node::Math(m) => literal(&m.value),
            Node::Toml(t) => literal(&t.value),
            Node::Yaml(y) => literal(&y.value),
            Node::Root(_) | Node::FootnoteDefinition(_) | Node::ListItem(_) => {
                self.blocks(children(node), "\n\n")
            }
            inline => self.inlines(std::slice::from_ref(inline)),
        }
    }

    fn list(&self, list: &List) -> String {
        // The renderer numbers every list from 1: one that starts elsewhere keeps its numbers
        // as text.
        if let Some(start) = list.start.filter(|&s| list.ordered && s != 1) {
            return list
                .children
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    let n = u64::from(start) + i as u64;
                    format!("{n}\\. {}", self.blocks(children(item), "\n\n"))
                })
                .collect::<Vec<_>>()
                .join("\n\n");
        }
        let sep = if list.spread { "\n\n" } else { "\n" };
        let mut lines = Vec::new();
        for (i, item) in list.children.iter().enumerate() {
            let marker = if list.ordered {
                format!("{}. ", i + 1)
            } else {
                "- ".to_owned()
            };
            let (checked, spread) = match item {
                Node::ListItem(li) => (li.checked, li.spread),
                _ => (None, false),
            };
            let box_ = match checked {
                Some(true) => "☑ ",
                Some(false) => "☐ ",
                None => "",
            };
            let body = self.blocks(children(item), if spread { "\n\n" } else { "\n" });
            let pad = " ".repeat(marker.len());
            let mut item_lines = vec![];
            for (j, line) in body.lines().enumerate() {
                item_lines.push(match j {
                    0 => format!("{marker}{box_}{line}"),
                    _ if line.is_empty() => String::new(),
                    _ => format!("{pad}{line}"),
                });
            }
            if item_lines.is_empty() {
                item_lines.push(format!("{marker}{box_}").trim_end().to_owned());
            }
            lines.push(item_lines.join("\n"));
        }
        lines.join(sep)
    }

    fn inlines(&self, nodes: &[Node]) -> String {
        let mut out = String::new();
        for node in nodes {
            self.inline(node, &mut out);
        }
        trim_breaks(out)
    }

    fn inline(&self, node: &Node, out: &mut String) {
        match node {
            Node::Text(t) => self.words(&t.value, out),
            Node::Break(_) => out.push_str("\\\n"),
            Node::InlineCode(c) => {
                self.has_other_content.set(true);
                code_span(&c.value, out);
            }
            Node::Emphasis(e) => self.emphasis(&e.children, "*", out),
            Node::Strong(s) => self.emphasis(&s.children, "**", out),
            Node::Delete(d) => self.emphasis(&d.children, "~~", out),
            Node::Link(l) => {
                self.has_other_content.set(true);
                self.link(&l.url, &l.children, out);
            }
            Node::LinkReference(r) => {
                self.has_other_content.set(true);
                let url = self.defs.get(&r.identifier).map_or("", String::as_str);
                self.link(url, &r.children, out);
            }
            Node::Image(i) => {
                self.has_other_content.set(true);
                let words = if i.alt.trim().is_empty() {
                    &i.url
                } else {
                    &i.alt
                };
                let mut label = String::new();
                text(words, &mut label);
                link_to(&i.url, &label, out);
            }
            Node::ImageReference(i) => {
                self.has_other_content.set(true);
                text(&i.alt, out);
            }
            Node::Html(h) => {
                self.has_other_content.set(true);
                text(&h.value, out);
            }
            Node::InlineMath(m) => {
                self.has_other_content.set(true);
                text(&m.value, out);
            }
            Node::FootnoteReference(f) => {
                self.has_other_content.set(true);
                text(
                    &format!("[^{}]", f.label.as_ref().unwrap_or(&f.identifier)),
                    out,
                );
            }
            other => {
                for child in children(other) {
                    self.inline(child, out);
                }
            }
        }
    }

    /// The markers around the words, with edge spaces moved outside (`** x**` is not bold).
    fn emphasis(&self, nodes: &[Node], marker: &str, out: &mut String) {
        let mut inner = String::new();
        for node in nodes {
            self.inline(node, &mut inner);
        }
        let trimmed = inner.trim();
        if trimmed.is_empty() {
            out.push_str(&inner);
            return;
        }
        if inner.starts_with(' ') {
            out.push(' ');
        }
        out.push_str(marker);
        out.push_str(trimmed);
        out.push_str(marker);
        if inner.ends_with(' ') {
            out.push(' ');
        }
    }

    /// Text with each mention and `:emote:` written as a custom-scheme link for the renderer.
    fn words(&self, value: &str, out: &mut String) {
        let mut plain_from = 0;
        if !self.in_link.get() {
            enum Token<'a> {
                Mention(Mention<'a>),
                Emote(EmoteMatch<'a>),
            }
            impl Token<'_> {
                fn start(&self) -> usize {
                    match self {
                        Token::Mention(m) => m.range.start,
                        Token::Emote(e) => e.range.start,
                    }
                }
            }
            let mut tokens: Vec<Token<'_>> = mentions_in(value, self.names)
                .map(Token::Mention)
                .chain(emotes_in(value, self.emotes).map(Token::Emote))
                .collect();
            tokens.sort_by_key(Token::start);
            for token in tokens {
                if token.start() < plain_from {
                    continue;
                }
                let gap = &value[plain_from..token.start()];
                if !gap.trim().is_empty() {
                    self.has_other_content.set(true);
                }
                text(gap, out);
                match token {
                    Token::Mention(Mention { range, name }) => {
                        self.has_other_content.set(true);
                        let lower = name.to_lowercase();
                        out.push_str(&format!(
                            "[{}](<{MENTION_SCHEME}{lower}>)",
                            escape(&format!("@{name}"))
                        ));
                        self.mentioned.borrow_mut().insert(lower);
                        plain_from = range.end;
                    }
                    Token::Emote(EmoteMatch { range, entry }) => {
                        let count = self.emote_count.get();
                        if count >= MESSAGE_EMOTES_MAX {
                            self.has_other_content.set(true);
                            text(&value[range.start..range.end], out);
                        } else {
                            self.emote_count.set(count + 1);
                            out.push_str(&format!(
                                "[{}](<{EMOTE_SCHEME}{}?w={}&h={}>)",
                                escape(&format!(":{}:", entry.name)),
                                entry.id,
                                entry.width,
                                entry.height,
                            ));
                        }
                        plain_from = range.end;
                    }
                }
            }
        }
        let rest = &value[plain_from..];
        if !rest.trim().is_empty() {
            self.has_other_content.set(true);
        }
        text(rest, out);
    }

    fn link(&self, url: &str, nodes: &[Node], out: &mut String) {
        let mut words = String::new();
        let was_in_link = self.in_link.replace(true);
        for node in nodes {
            self.inline(node, &mut words);
        }
        self.in_link.set(was_in_link);
        if words.trim().is_empty() {
            words.clear();
            text(url, &mut words);
        }
        link_to(url, &words, out);
    }
}

pub(crate) fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-')
}

fn link_to(url: &str, words: &str, out: &mut String) {
    if !is_external_link(url) {
        out.push_str(words);
        return;
    }
    let mut href = String::new();
    for c in url.trim().chars() {
        match c {
            // What would end or escape inside `<...>`.
            '<' => href.push_str("%3C"),
            '>' => href.push_str("%3E"),
            ' ' => href.push_str("%20"),
            '\\' => href.push_str("%5C"),
            '\n' | '\r' => {}
            c => href.push(c),
        }
    }
    out.push_str(&format!("[{words}](<{href}>)"));
}

fn text(value: &str, out: &mut String) {
    for (i, line) in value.split('\n').enumerate() {
        if i > 0 {
            out.push_str("\\\n");
        }
        out.push_str(&escape(line.strip_suffix('\r').unwrap_or(line)));
    }
}

/// Every ASCII punctuation character escaped: CommonMark allows it for all of them, and it keeps
/// text text (no emphasis, lists, headings, HTML, entities or autolinks out of what was typed).
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn code_span(code: &str, out: &mut String) {
    let code = code.replace('\n', " ");
    if code.is_empty() {
        return;
    }
    let ticks = "`".repeat(longest_run(&code, '`') + 1);
    let pad = if code.starts_with(['`', ' ']) || code.ends_with(['`', ' ']) {
        " "
    } else {
        ""
    };
    out.push_str(&format!("{ticks}{pad}{code}{pad}{ticks}"));
}

/// A hard break at the end of a paragraph would show as a backslash.
fn trim_breaks(mut s: String) -> String {
    loop {
        let trimmed = s.trim_end_matches([' ', '\n']);
        match trimmed.strip_suffix('\\') {
            // An escaped backslash ("\\") is text, not a break.
            Some(t) if !t.ends_with('\\') => s = t.to_owned(),
            _ => return trimmed.to_owned(),
        }
    }
}

fn plain_of(root: &Node) -> String {
    let mut out = String::new();
    plain(root, &mut out);
    out.trim_end_matches('\n').to_owned()
}

fn plain(node: &Node, out: &mut String) {
    match node {
        Node::Text(t) => out.push_str(&t.value),
        Node::InlineCode(c) => out.push_str(&c.value),
        Node::Code(c) => out.push_str(&c.value),
        Node::Html(h) => out.push_str(&h.value),
        Node::Math(m) => out.push_str(&m.value),
        Node::InlineMath(m) => out.push_str(&m.value),
        Node::Break(_) => out.push('\n'),
        Node::Image(i) => out.push_str(&i.alt),
        Node::ImageReference(i) => out.push_str(&i.alt),
        Node::FootnoteReference(f) => {
            out.push_str(&format!("[^{}]", f.label.as_ref().unwrap_or(&f.identifier)));
        }
        Node::Definition(_) | Node::Toml(_) | Node::Yaml(_) | Node::ThematicBreak(_) => {}
        Node::TableRow(row) => {
            for (i, cell) in row.children.iter().enumerate() {
                if i > 0 {
                    out.push_str(" | ");
                }
                plain(cell, out);
            }
        }
        other => {
            if let Node::ListItem(li) = other {
                match li.checked {
                    Some(true) => out.push_str("☑ "),
                    Some(false) => out.push_str("☐ "),
                    None => {}
                }
            }
            for child in children(other) {
                plain(child, out);
            }
        }
    }
    let ends_block = matches!(
        node,
        Node::Paragraph(_) | Node::Heading(_) | Node::Code(_) | Node::TableRow(_) | Node::Math(_)
    );
    if ends_block && !out.ends_with('\n') {
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn as_rendered(content: &str) -> Node {
        markdown::to_mdast(
            &MessageText::of(content).markdown,
            &markdown::ParseOptions::gfm(),
        )
        .unwrap()
    }

    fn any(node: &Node, f: &dyn Fn(&Node) -> bool) -> bool {
        f(node) || children(node).iter().any(|c| any(c, f))
    }

    #[test]
    fn markdown_reaches_the_renderer_and_plain_text_safely() {
        for content in [
            "<b>x</b>",
            "<img src=\"http://e/x.png\">",
            "<a href=\"javascript:alert(1)\">x</a>",
            "![x](http://e/x.png)",
            "![x][r]\n\n[r]: http://e/x.png",
            "two\nlines",
            "> quoted\n> lines",
            "- item\n  continued",
        ] {
            let rendered = as_rendered(content);
            assert!(
                !any(&rendered, &|n| matches!(
                    n,
                    Node::Html(_) | Node::Image(_) | Node::ImageReference(_)
                )),
                "{content:?}: {rendered:?}"
            );
            assert!(
                !any(
                    &rendered,
                    &|n| matches!(n, Node::Text(t) if t.value.contains('\n'))
                ),
                "{content:?} keeps a soft break: {rendered:?}"
            );
            assert!(
                !any(
                    &rendered,
                    &|n| matches!(n, Node::Link(l) if !is_external_link(&l.url))
                ),
                "{content:?}: {rendered:?}"
            );
        }
        assert!(any(&as_rendered("two\nlines"), &|n| matches!(
            n,
            Node::Break(_)
        )));

        let deep = ">".repeat(1000) + " x";
        let text = MessageText::of(&deep);
        assert_eq!((text.markdown, text.plain), (escape(&deep), deep));

        for (content, plain) in [
            ("**hi** see `x`\n\n- one\n- two", "hi see x\none\ntwo"),
            ("two\nlines", "two\nlines"),
            ("[link](https://e.x)", "link"),
            ("<b>raw</b>", "<b>raw</b>"),
            ("![cat](http://e/x.png)", "cat"),
            ("```\ncode\n```\nafter", "code\nafter"),
            ("-", "-"),
            ("  padded \n\n", "padded"),
        ] {
            assert_eq!(MessageText::of(content).plain, plain, "{content:?}");
        }
        for (content, paragraph) in [
            ("hello", true),
            ("two\nlines", true),
            ("hello\n\n[r]: https://example.com", true),
            ("```\ncode\n```", false),
            ("```\ncode", false),
            ("```\ncode\n```\nafter", true),
            ("- one\n- two", false),
            ("> quote", false),
            ("# heading", false),
            ("", false),
        ] {
            assert_eq!(
                MessageText::of(content).ends_in_paragraph(),
                paragraph,
                "{content:?}"
            );
        }
        let typed_marker = MessageText::of("[](lobby-meta:)");
        assert_eq!(typed_marker.markdown, "\\[\\]\\(lobby\\-meta\\:\\)");
        assert!(!any(&as_rendered("[](lobby-meta:)"), &|n| matches!(
            n,
            Node::Link(_)
        )));
    }

    #[test]
    fn a_mention_is_a_current_member_at_a_word_boundary_outside_code_and_links() {
        let names = MentionNames::of(&[
            Username::parse("Alice").unwrap(),
            Username::parse("bob-b").unwrap(),
        ]);
        let alice = Username::parse("alice").unwrap();
        let chip = |content: &str| {
            MessageText::of_in(content, &names)
                .markdown
                .matches(MENTION_SCHEME)
                .count()
        };
        for (content, chips) in [
            ("hey @alice", 1),
            ("hey @ALICE, @bob-b!", 2),
            ("**@alice**\nand @alice's", 2),
            ("@alice", 1),
            ("mail me@alice.com", 0),
            ("@alicex", 0),
            ("@carol", 0),
            ("@bob", 0),
            ("`@alice`", 0),
            ("```\n@alice\n```", 0),
            ("[@alice](https://e.x/@alice)", 0),
            ("[x](lobby-mention:alice)", 0),
            ("a_@alice", 0),
            ("@everyone and @EveryOne", 2),
            ("@everyones", 0),
            ("`@everyone`", 0),
            ("[@everyone](https://e.x)", 0),
        ] {
            assert_eq!(chip(content), chips, "{content:?}");
            let text = MessageText::of_in(content, &names);
            assert_eq!(
                text.mentions(&alice),
                text.markdown.contains("mention:alice")
                    || text.markdown.contains("mention:everyone")
            );
            assert_eq!(text.plain, MessageText::of(content).plain, "{content:?}");
        }
        assert!(!MessageText::of("@alice @everyone").mentions(&alice));
        assert!(MessageText::of_in("@everyone", &names).mentions(&Username::parse("zed").unwrap()));
        assert!(!MessageText::of_in("@alice", &names).mentions(&Username::parse("zed").unwrap()));
    }

    #[test]
    fn emotes_render_outside_code_and_links_and_detect_emote_only() {
        let emote = Emote {
            name: "catJAM".parse().unwrap(),
            seven_tv_id: "01F6MQ33FG000FFJ97ZB8MWV52".parse().unwrap(),
            width: 64,
            height: 64,
            animated: true,
            added_by: "usr_9f0e7a9c1b2d3e4f5a6b7c8d".parse().unwrap(),
            created_at: lobby_protocol::UnixMs(1),
        };
        let emotes = EmoteMap::of([&emote]);
        let names = MentionNames::of(&[Username::parse("alice").unwrap()]);

        let solo = MessageText::of_in_with_emotes(":catJAM: :catjam:", &names, &emotes);
        assert_eq!(solo.markdown.matches(EMOTE_SCHEME).count(), 2);
        assert!(solo.is_emote_only());
        assert_eq!(solo.plain, ":catJAM: :catjam:");

        let mixed = MessageText::of_in_with_emotes("hey @alice :catJAM:!", &names, &emotes);
        assert_eq!(mixed.markdown.matches(EMOTE_SCHEME).count(), 1);
        assert_eq!(mixed.markdown.matches(MENTION_SCHEME).count(), 1);
        assert!(!mixed.is_emote_only());

        let jammed = MessageText::of_in_with_emotes(":catJAM::catJAM:", &names, &emotes);
        assert_eq!(jammed.markdown.matches(EMOTE_SCHEME).count(), 2);
        assert!(jammed.is_emote_only());

        for none in [
            ":unknown:",
            "`:catJAM:`",
            "```\n:catJAM:\n```",
            "[:catJAM:](https://example.com)",
            "https://example.com/:catJAM:",
        ] {
            let t = MessageText::of_in_with_emotes(none, &names, &emotes);
            assert_eq!(t.markdown.matches(EMOTE_SCHEME).count(), 0, "{none:?}");
            assert!(!t.is_emote_only(), "{none:?}");
        }

        let parts = split_emotes("hi :catJAM: :catjam: :catJAM: bye", &emotes, 2);
        assert_eq!(parts.len(), 5);
        assert!(matches!(parts[0], EmoteSegment::Text("hi ")));
        assert!(matches!(parts[1], EmoteSegment::Emote(_)));
        assert!(matches!(parts[2], EmoteSegment::Text(" ")));
        assert!(matches!(parts[3], EmoteSegment::Emote(_)));
        assert!(matches!(parts[4], EmoteSegment::Text("…")));

        let cut = split_emotes(":catJAM: :catJ…", &emotes, 16);
        assert_eq!(cut.len(), 2);
        assert!(matches!(cut[0], EmoteSegment::Emote(_)));
        assert!(matches!(cut[1], EmoteSegment::Text("…")));

        let cut_after_text = split_emotes("nice :catJ…", &emotes, 16);
        assert_eq!(cut_after_text.len(), 2);
        assert!(matches!(cut_after_text[0], EmoteSegment::Text("nice")));
        assert!(matches!(cut_after_text[1], EmoteSegment::Text("…")));

        let not_emote = split_emotes("meet at 10:30", &emotes, 16);
        assert_eq!(not_emote, vec![EmoteSegment::Text("meet at 10:30")]);
    }
}
