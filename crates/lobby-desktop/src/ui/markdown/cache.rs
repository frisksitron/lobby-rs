//! Bounded per-window parsed Markdown and shaped-text layout cache.

use std::{
    cell::RefCell,
    collections::VecDeque,
    hash::{Hash as _, Hasher as _},
    rc::Rc,
};

use gpui::{App, FocusHandle, Global, Hsla, SharedString, TextRun, Window, WindowId};
use rustc_hash::{FxHashMap, FxHasher};

use super::{
    Block, MarkdownPlugin, RichTextLayoutCache, SelectableBlock, collect_selectable_blocks,
    parse_markdown,
};

/// Bounded per-window parsed Markdown + shaped-text cache so scrolling past thousands of messages
/// never leaks memory while visible rows skip re-parsing, re-highlighting, and re-shaping.
const MAX_CACHED_DOCS: usize = 128;

pub(super) fn color_bits(color: Hsla) -> [u32; 4] {
    [
        color.h.to_bits(),
        color.s.to_bits(),
        color.l.to_bits(),
        color.a.to_bits(),
    ]
}

pub(super) fn hash_plugins(plugins: &[Rc<dyn MarkdownPlugin>]) -> u64 {
    let mut hasher = FxHasher::default();
    plugins.len().hash(&mut hasher);
    for plugin in plugins {
        plugin.name().hash(&mut hasher);
        plugin.cache_key().hash(&mut hasher);
    }
    hasher.finish()
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct DocCacheKey {
    pub(super) view_id: SharedString,
    pub(super) source: SharedString,
    pub(super) plugins_hash: u64,
    pub(super) font_family: SharedString,
    pub(super) mono_font_family: SharedString,
    pub(super) font_weight_bits: u32,
    pub(super) font_size_bits: u32,
    pub(super) mono_font_size_bits: u32,
    pub(super) fg_bits: [u32; 4],
    pub(super) muted_bits: [u32; 4],
    pub(super) link_bits: [u32; 4],
    pub(super) dark: bool,
}

#[derive(Clone)]
pub(super) struct CachedDoc {
    pub(super) blocks: Rc<Vec<Block>>,
    pub(super) selectable_blocks: Rc<Vec<SelectableBlock>>,
    pub(super) block_caches: Vec<Rc<RefCell<RichTextLayoutCache>>>,
    pub(super) code_runs: Rc<RefCell<FxHashMap<usize, Vec<TextRun>>>>,
}

#[derive(Default)]
pub(super) struct WindowDocCache {
    /// One stable `FocusHandle` per `view_id` so sibling Markdown views never overwrite each
    /// other's GPUI dispatch node (which would break `Ctrl/Cmd+C` on all but the last message).
    focus_handles: FxHashMap<SharedString, FocusHandle>,
    entries: FxHashMap<DocCacheKey, CachedDoc>,
    order: VecDeque<DocCacheKey>,
}

impl WindowDocCache {
    pub(super) fn get_or_parse(
        &mut self,
        key: DocCacheKey,
        source: &str,
        plugins: &[Rc<dyn MarkdownPlugin>],
    ) -> CachedDoc {
        if let Some(entry) = self.entries.get(&key) {
            return entry.clone();
        }
        let blocks = Rc::new(parse_markdown(source, plugins));
        let mut selectable = Vec::new();
        collect_selectable_blocks(&blocks, &mut selectable);
        let block_count = selectable.len();
        let selectable_blocks = Rc::new(selectable);
        let block_caches: Vec<_> = (0..block_count)
            .map(|_| Rc::new(RefCell::new(RichTextLayoutCache::default())))
            .collect();
        let code_runs = Rc::new(RefCell::new(FxHashMap::default()));
        let doc = CachedDoc {
            blocks,
            selectable_blocks,
            block_caches,
            code_runs,
        };

        self.entries.insert(key.clone(), doc.clone());
        self.order.push_back(key);
        while self.order.len() > MAX_CACHED_DOCS {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
                if !self.entries.keys().any(|k| k.view_id == oldest.view_id) {
                    self.focus_handles.remove(&oldest.view_id);
                }
            }
        }
        doc
    }
}

#[derive(Default)]
pub(super) struct MarkdownDocCache {
    by_window: FxHashMap<WindowId, WindowDocCache>,
}

// global: bounded per-window parsed Markdown and shaped-text cache shared across list slots
impl Global for MarkdownDocCache {}

impl MarkdownDocCache {
    pub(super) fn get_or_parse(
        window: &Window,
        cx: &mut App,
        key: DocCacheKey,
        source: &str,
        plugins: &[Rc<dyn MarkdownPlugin>],
        need_focus: bool,
    ) -> (CachedDoc, Option<FocusHandle>) {
        let wid = window.window_handle().window_id();
        if cx.try_global::<Self>().is_none() {
            cx.set_global(Self::default());
        }
        let needs_entry = !cx.global::<Self>().by_window.contains_key(&wid);
        if needs_entry {
            let open_windows: Vec<WindowId> = cx.windows().iter().map(|h| h.window_id()).collect();
            let by_window = &mut cx.global_mut::<Self>().by_window;
            by_window.retain(|id, _| open_windows.contains(id));
            by_window.insert(wid, WindowDocCache::default());
        }
        let view_id = key.view_id.clone();
        let needs_focus = need_focus
            && !cx
                .global::<Self>()
                .by_window
                .get(&wid)
                .is_some_and(|cache| cache.focus_handles.contains_key(&view_id));
        if needs_focus {
            let handle = cx.focus_handle();
            cx.global_mut::<Self>()
                .by_window
                .get_mut(&wid)
                .expect("inserted above")
                .focus_handles
                .insert(view_id.clone(), handle);
        }
        let win_cache = cx
            .global_mut::<Self>()
            .by_window
            .get_mut(&wid)
            .expect("inserted above");
        let focus = need_focus
            .then(|| win_cache.focus_handles.get(&view_id).cloned())
            .flatten();
        let doc = win_cache.get_or_parse(key, source, plugins);
        (doc, focus)
    }
}
