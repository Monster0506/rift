use super::source::Source;
use super::ParseOutcome;
use crate::buffer::TextBuffer;
use crate::job_manager::jobs::syntax::SyntaxParseResult;
use crate::syntax::loader::LoadedLanguage;
use std::collections::btree_map::Entry;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;
use streaming_iterator::StreamingIterator;
use tree_sitter::{InputEdit, Parser, Query, QueryCursor, Tree};

/// Target highlight chunk size; each chunk extends to the next line start.
const CHUNK_BYTES: usize = 4096;

type Highlight = (Range<usize>, u32);

// Highlight chunks

struct Chunk {
    range: Range<usize>,
    items: Vec<Highlight>,
}

impl Chunk {
    fn truncate(&mut self, end: usize) {
        let len = end - self.range.start;
        let keep = self.items.partition_point(|(r, _)| r.start < len);
        self.items.truncate(keep);
        if let Some((last, _)) = self.items.last_mut() {
            last.end = last.end.min(len);
        }
        self.range.end = end;
    }

    fn split_off(&mut self, at: usize) -> Self {
        let offset = at - self.range.start;
        let first = self.items.partition_point(|(r, _)| r.end <= offset);
        let items = self.items[first..]
            .iter()
            .map(|(r, capture)| (r.start.saturating_sub(offset)..r.end - offset, *capture))
            .collect();
        let tail = Self {
            range: at..self.range.end,
            items,
        };
        self.truncate(at);
        tail
    }

    fn extend_clipped(&self, out: &mut Vec<Highlight>, range: &Range<usize>) {
        let base = self.range.start;
        let first = self
            .items
            .partition_point(|(r, _)| base + r.end <= range.start);
        for (r, capture) in &self.items[first..] {
            let start = (base + r.start).max(range.start);
            if start >= range.end {
                break;
            }
            let end = (base + r.end).min(range.end);
            match out.last_mut() {
                Some((last, c)) if last.end == start && c == capture => last.end = end,
                _ => out.push((start..end, *capture)),
            }
        }
    }
}

#[derive(Default)]
struct ChunkCache {
    chunks: Vec<Chunk>,
}

impl ChunkCache {
    fn invalidate(&mut self, range: Range<usize>) -> bool {
        if range.is_empty() {
            return false;
        }
        let first = self.chunks.partition_point(|c| c.range.end <= range.start);
        let last = first + self.chunks[first..].partition_point(|c| c.range.start < range.end);
        if first == last {
            return false;
        }

        let tail = (self.chunks[last - 1].range.end > range.end)
            .then(|| self.chunks[last - 1].split_off(range.end));
        let keep_head = self.chunks[first].range.start < range.start;
        if keep_head {
            self.chunks[first].truncate(range.start);
        }
        self.chunks
            .splice(first + usize::from(keep_head)..last, tail);
        true
    }

    fn edit(&mut self, old: Range<usize>, new_end: usize) -> bool {
        let mut changed = self.invalidate(old.clone());
        if new_end != old.end {
            let after = self.chunks.partition_point(|c| c.range.start < old.end);
            for chunk in &mut self.chunks[after..] {
                chunk.range =
                    chunk.range.start - old.end + new_end..chunk.range.end - old.end + new_end;
            }
            changed |= after < self.chunks.len();
        }
        changed
    }

    fn clear(&mut self) {
        self.chunks.clear();
    }

    fn highlights(
        &mut self,
        source: Source,
        tree: &Tree,
        query: &Query,
        range: Range<usize>,
    ) -> Vec<Highlight> {
        let range = range.start..range.end.min(source.len());
        let mut out = Vec::new();
        if range.is_empty() {
            return out;
        }

        let mut pos = source.line_start(range.start);
        let mut index = self.chunks.partition_point(|c| c.range.end <= pos);
        while pos < range.end {
            if self.chunks.get(index).is_none_or(|c| c.range.start > pos) {
                let prev_end = index.checked_sub(1).map_or(0, |i| self.chunks[i].range.end);
                let next_start = self
                    .chunks
                    .get(index)
                    .map_or(source.len(), |c| c.range.start);
                let grid = pos / CHUNK_BYTES;
                let start = source
                    .next_line_start(grid * CHUNK_BYTES)
                    .max(prev_end)
                    .min(pos);
                let end = source
                    .next_line_start((grid + 1) * CHUNK_BYTES)
                    .min(next_start);
                self.chunks
                    .insert(index, query_chunk(source, tree, query, start..end));
            }
            let chunk = &self.chunks[index];
            chunk.extend_clipped(&mut out, &range);
            pos = chunk.range.end;
            index += 1;
        }
        out
    }
}

fn line_span(source: Source, range: &Range<usize>) -> Range<usize> {
    source.line_start(range.start)..source.next_line_start(range.end + 1)
}

fn query_chunk(source: Source, tree: &Tree, query: &Query, bounds: Range<usize>) -> Chunk {
    crate::perf_span!(
        "syntax_highlight_chunk",
        crate::perf::PerfFields {
            bytes: Some(u32::try_from(bounds.len()).unwrap_or(u32::MAX)),
            ..Default::default()
        }
    );

    let mut cursor = QueryCursor::new();
    cursor.set_byte_range(bounds.clone());
    let mut matches = cursor.matches(query, tree.root_node(), source.node_text());
    let mut found = Vec::new();
    while let Some(m) = matches.next() {
        for capture in m.captures() {
            found.push((capture.node.byte_range(), capture.index, m.pattern_index));
        }
    }

    let items = flatten_highlights(found)
        .into_iter()
        .filter_map(|(r, capture)| {
            let clipped = r.start.max(bounds.start)..r.end.min(bounds.end);
            (!clipped.is_empty()).then(|| {
                (
                    clipped.start - bounds.start..clipped.end - bounds.start,
                    capture,
                )
            })
        })
        .collect();
    Chunk {
        range: bounds,
        items,
    }
}

/// Parses `buffer` straight from its piece table, for callers without a `Syntax`.
pub(crate) fn parse_buffer(
    parser: &mut Parser,
    buffer: &TextBuffer,
    old_tree: Option<&Tree>,
) -> Option<Tree> {
    Source::new(buffer).parse(parser, old_tree, None)
}

// Injection layer

/// A single embedded-language layer (e.g. TypeScript inside a Svelte `<script>`).
struct InjectedLayer {
    language: tree_sitter::Language,
    language_name: String,
    highlights_query: Option<Arc<Query>>,
    tree: Option<Tree>,
    highlights: ChunkCache,
}

impl InjectedLayer {
    fn new(
        language: tree_sitter::Language,
        language_name: String,
        highlights_query: Option<Arc<Query>>,
    ) -> Self {
        Self {
            language,
            language_name,
            highlights_query,
            tree: None,
            highlights: ChunkCache::default(),
        }
    }

    #[cfg(test)]
    fn uncached(&self) -> Self {
        Self {
            language: self.language.clone(),
            language_name: self.language_name.clone(),
            highlights_query: self.highlights_query.clone(),
            tree: self.tree.clone(),
            highlights: ChunkCache::default(),
        }
    }

    /// Returns whether highlights the renderer may have seen were dropped.
    fn reset(&mut self) -> bool {
        self.highlights.clear();
        self.tree.take().is_some()
    }

    fn reparse(&mut self, source: Source, ranges: &[Range<usize>]) -> bool {
        if ranges.is_empty() {
            return self.reset();
        }

        let ts_ranges: Vec<tree_sitter::Range> = ranges
            .iter()
            .map(|r| tree_sitter::Range {
                start_byte: r.start,
                end_byte: r.end,
                start_point: source.point(r.start),
                end_point: source.point(r.end),
            })
            .collect();

        let mut parser = Parser::new();
        if parser.set_language(&self.language).is_err()
            || parser.set_included_ranges(&ts_ranges).is_err()
        {
            return false;
        }
        let Some(new_tree) = source.parse(&mut parser, self.tree.as_ref(), None) else {
            return false;
        };

        self.highlights.clear();
        self.tree = Some(new_tree);
        true
    }

    fn highlights_named(
        &mut self,
        source: Source,
        range: Range<usize>,
    ) -> Vec<(Range<usize>, String)> {
        let Self {
            tree: Some(tree),
            highlights_query: Some(query),
            highlights,
            ..
        } = self
        else {
            return Vec::new();
        };

        let names = query.capture_names();
        highlights
            .highlights(source, tree, query, range)
            .into_iter()
            .filter_map(|(r, capture)| {
                names
                    .get(capture as usize)
                    .map(|name| (r, (*name).to_string()))
            })
            .collect()
    }
}

// Syntax

/// Per-document syntax state: the host grammar plus injection layers
/// (sub-regions re-parsed with a different grammar, e.g. TS inside `<script>`).
pub(crate) struct Syntax {
    pub(crate) language: tree_sitter::Language,
    pub(crate) tree: Option<Tree>,
    pub(crate) highlights_query: Option<Arc<Query>>,
    pub(crate) language_name: String,
    highlights: ChunkCache,
    /// Keeps `language`'s backing dynamic library alive for as long as this
    /// `Syntax` (and any `Tree`/`Parser` derived from it) may exist.
    lib: Option<Arc<libloading::Library>>,

    // --- Static injection support (Svelte, HTML: capture name = language name) ---
    pub(crate) injections_query: Option<Arc<Query>>,
    injection_capture_langs: Vec<(u32, String)>,
    injection_layers: Vec<InjectedLayer>,

    // Dynamic injection support (Markdown: injection.language + injection.content)
    /// Layers created on demand, cached by language name so queries/trees are reused.
    dynamic_injection_layers: BTreeMap<String, InjectedLayer>,

    /// Optional loader used to create dynamic injection layers.
    language_loader: Option<Arc<super::loader::LanguageLoader>>,

    highlights_generation: u64,
    /// Same as `highlights_generation`, for every injection layer.
    injection_generation: u64,
}

fn next_generation() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Syntax {
    /// Create a new Syntax instance (no injections).
    pub(crate) fn new(loaded: LoadedLanguage, highlights_query: Option<Arc<Query>>) -> Self {
        Self {
            language: loaded.language,
            tree: None,
            highlights_query,
            language_name: loaded.name,
            highlights: ChunkCache::default(),
            lib: loaded.lib,
            injections_query: None,
            injection_capture_langs: Vec::new(),
            injection_layers: Vec::new(),
            dynamic_injection_layers: BTreeMap::new(),
            language_loader: None,
            highlights_generation: next_generation(),
            injection_generation: next_generation(),
        }
    }

    #[cfg(test)]
    pub(crate) fn uncached(&self) -> Self {
        Self {
            language: self.language.clone(),
            tree: self.tree.clone(),
            highlights_query: self.highlights_query.clone(),
            language_name: self.language_name.clone(),
            highlights: ChunkCache::default(),
            lib: self.lib.clone(),
            injections_query: self.injections_query.clone(),
            injection_capture_langs: self.injection_capture_langs.clone(),
            injection_layers: self
                .injection_layers
                .iter()
                .map(InjectedLayer::uncached)
                .collect(),
            dynamic_injection_layers: self
                .dynamic_injection_layers
                .iter()
                .map(|(name, layer)| (name.clone(), layer.uncached()))
                .collect(),
            language_loader: self.language_loader.clone(),
            highlights_generation: next_generation(),
            injection_generation: next_generation(),
        }
    }

    #[must_use]
    pub(crate) const fn highlights_generation(&self) -> u64 {
        self.highlights_generation
    }

    #[must_use]
    pub(crate) const fn injection_generation(&self) -> u64 {
        self.injection_generation
    }

    /// The library keeping this syntax's `language` alive, if it came
    /// from a dynamically loaded grammar. Clone it into anything that outlives `self`.
    #[must_use]
    pub(crate) fn lib(&self) -> Option<Arc<libloading::Library>> {
        self.lib.clone()
    }

    /// Attach an injections query and pre-built injection layers (static protocol).
    fn set_injections(
        &mut self,
        injections_query: Arc<Query>,
        capture_langs: Vec<(u32, String)>,
        layers: Vec<InjectedLayer>,
    ) {
        self.injections_query = Some(injections_query);
        self.injection_capture_langs = capture_langs;
        self.injection_layers = layers;
        self.injection_generation = next_generation();
    }

    // Update from background job result

    pub(crate) fn update_from_result(&mut self, result: SyntaxParseResult, buffer: &TextBuffer) {
        if result.language_name != self.language_name {
            return;
        }
        if let Some(tree) = result.tree {
            self.apply_tree(tree, Source::new(buffer));
        }
    }

    /// Discard all cached trees and highlights after a non-incremental change (e.g. undo/redo).
    pub(crate) fn invalidate_trees(&mut self) {
        self.tree = None;
        self.highlights.clear();
        self.highlights_generation = next_generation();
        for layer in &mut self.injection_layers {
            layer.reset();
        }
        for layer in self.dynamic_injection_layers.values_mut() {
            layer.reset();
        }
        self.injection_generation = next_generation();
    }

    pub(crate) fn notify_edit(
        &mut self,
        buffer: &TextBuffer,
        start_byte: usize,
        old_end_byte: usize,
        new_end_byte: usize,
        old_end_point: (usize, usize),
    ) {
        let source = Source::new(buffer);
        let edit = InputEdit {
            start_byte,
            old_end_byte,
            new_end_byte,
            start_position: source.point(start_byte),
            old_end_position: tree_sitter::Point {
                row: old_end_point.0,
                column: old_end_point.1,
            },
            new_end_position: source.point(new_end_byte),
        };

        let lines = line_span(source, &(start_byte..new_end_byte));
        let old_lines = lines.start..lines.end - new_end_byte + old_end_byte;

        if let Some(tree) = &mut self.tree {
            tree.edit(&edit);
        }
        if self.highlights.edit(old_lines.clone(), lines.end) {
            self.highlights_generation = next_generation();
        }

        let mut injections_dropped = false;
        for layer in self
            .injection_layers
            .iter_mut()
            .chain(self.dynamic_injection_layers.values_mut())
        {
            if let Some(tree) = &mut layer.tree {
                tree.edit(&edit);
            }
            injections_dropped |= layer.highlights.edit(old_lines.clone(), lines.end);
        }
        if injections_dropped {
            self.injection_generation = next_generation();
        }
    }

    // Parsing

    /// Time-budgeted incremental parse, aborting if it exceeds `budget`. On
    /// `Aborted`, the tree is untouched; caller falls back to a background job.
    pub(crate) fn try_incremental_parse(
        &mut self,
        buffer: &TextBuffer,
        budget: std::time::Duration,
    ) -> ParseOutcome {
        use std::ops::ControlFlow;
        use std::time::Instant;
        let source = Source::new(buffer);
        crate::perf_span!(
            "syntax_reparse",
            crate::perf::PerfFields {
                bytes: Some(u32::try_from(source.len()).unwrap_or(u32::MAX)),
                ..Default::default()
            }
        );

        let mut parser = Parser::new();
        if parser.set_language(&self.language).is_err() {
            return ParseOutcome::NoLanguage;
        }

        let deadline = Instant::now() + budget;
        let mut parse_progress = |_state: &tree_sitter::ParseState| {
            if Instant::now() >= deadline {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        };
        let options = tree_sitter::ParseOptions::new().progress_callback(&mut parse_progress);
        let Some(tree) = source.parse(&mut parser, self.tree.as_ref(), Some(options)) else {
            return ParseOutcome::Aborted;
        };

        self.apply_tree(tree, source);
        ParseOutcome::Completed
    }

    /// Incremental parse of the host grammar, then injection layers.
    /// Returns `true` if host parsing succeeded.
    #[cfg(test)]
    pub(crate) fn incremental_parse(&mut self, buffer: &TextBuffer) -> bool {
        let mut parser = Parser::new();
        if parser.set_language(&self.language).is_err() {
            return false;
        }

        let source = Source::new(buffer);
        let Some(tree) = source.parse(&mut parser, self.tree.as_ref(), None) else {
            return false;
        };
        self.apply_tree(tree, source);
        true
    }

    fn apply_tree(&mut self, tree: Tree, source: Source) {
        self.highlights.clear();
        self.highlights_generation = next_generation();
        self.tree = Some(tree);
        self.parse_injections(source);
    }

    /// Dispatch to static or dynamic injection parsing depending on the query.
    fn parse_injections(&mut self, source: Source) {
        let Some(tree) = self.tree.clone() else {
            return;
        };
        let Some(query) = self.injections_query.clone() else {
            return;
        };

        // Detect protocol: dynamic uses injection.language + injection.content captures.
        let cap_names = query.capture_names();
        let lang_idx = cap_names
            .iter()
            .position(|n| *n == "injection.language")
            .and_then(|i| u32::try_from(i).ok());
        let content_idx = cap_names
            .iter()
            .position(|n| *n == "injection.content")
            .and_then(|i| u32::try_from(i).ok());

        let dropped = if let (Some(li), Some(ci)) = (lang_idx, content_idx) {
            self.parse_dynamic_injections(source, &tree, &query, li, ci)
        } else {
            self.parse_static_injections(source, &tree, &query)
        };
        if dropped {
            self.injection_generation = next_generation();
        }
    }

    /// Static injection protocol: capture name IS the target language name.
    /// Used by Svelte (`@typescript`, `@css`) and HTML (`@javascript`, `@css`).
    fn parse_static_injections(&mut self, source: Source, tree: &Tree, query: &Query) -> bool {
        let mut layer_ranges: Vec<Vec<Range<usize>>> =
            vec![Vec::new(); self.injection_layers.len()];
        let mut cursor = QueryCursor::new();
        let mut matches = cursor.matches(query, tree.root_node(), source.node_text());
        while let Some(m) = matches.next() {
            for cap in m.captures() {
                let Some((_, lang_name)) = self
                    .injection_capture_langs
                    .iter()
                    .find(|(idx, _)| *idx == cap.index)
                else {
                    continue;
                };
                for (li, layer) in self.injection_layers.iter().enumerate() {
                    if layer.language_name == *lang_name {
                        layer_ranges[li].push(cap.node.byte_range());
                    }
                }
            }
        }

        let mut dropped = false;
        for (layer, mut ranges) in self.injection_layers.iter_mut().zip(layer_ranges) {
            sort_included_ranges(&mut ranges);
            dropped |= layer.reparse(source, &ranges);
        }
        dropped
    }

    /// Dynamic injection protocol used by Markdown: `injection.language`
    /// names the language, `injection.content` gives the byte range to parse.
    fn parse_dynamic_injections(
        &mut self,
        source: Source,
        tree: &Tree,
        query: &Query,
        lang_cap_idx: u32,
        content_cap_idx: u32,
    ) -> bool {
        let Some(loader) = self.language_loader.clone() else {
            return false;
        };

        let mut by_lang: BTreeMap<String, Vec<Range<usize>>> = BTreeMap::new();
        for (range, lang) in collect_injections(query, tree, source, lang_cap_idx, content_cap_idx)
        {
            by_lang.entry(lang).or_default().push(range);
        }

        // Drop cached layers for languages no longer present in this document.
        let layer_count = self.dynamic_injection_layers.len();
        self.dynamic_injection_layers
            .retain(|lang_name, _| by_lang.contains_key(lang_name));
        let mut dropped = self.dynamic_injection_layers.len() != layer_count;

        for (lang_name, mut ranges) in by_lang {
            let layer = match self.dynamic_injection_layers.entry(lang_name) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let Some(layer) = new_dynamic_layer(&loader, entry.key()) else {
                        continue;
                    };
                    entry.insert(layer)
                }
            };
            sort_included_ranges(&mut ranges);
            dropped |= layer.reparse(source, &ranges);
        }
        dropped
    }

    // Highlight queries

    pub(crate) fn highlights(
        &mut self,
        buffer: &TextBuffer,
        range: Range<usize>,
    ) -> Vec<Highlight> {
        let (Some(tree), Some(query)) = (&self.tree, &self.highlights_query) else {
            return Vec::new();
        };
        self.highlights
            .highlights(Source::new(buffer), tree, query, range)
    }

    pub(crate) fn injection_highlights_named(
        &mut self,
        buffer: &TextBuffer,
        range: Range<usize>,
    ) -> Vec<(Range<usize>, String)> {
        let source = Source::new(buffer);
        let mut result: Vec<(Range<usize>, String)> = self
            .injection_layers
            .iter_mut()
            .chain(self.dynamic_injection_layers.values_mut())
            .flat_map(|layer| layer.highlights_named(source, range.clone()))
            .collect();

        result.sort_by_key(|(r, _)| r.start);
        result
    }

    /// Capture names from the host grammar's query.
    #[must_use]
    pub(crate) fn capture_names(&self) -> &[&str] {
        if let Some(query) = &self.highlights_query {
            query.capture_names()
        } else {
            &[]
        }
    }

    #[must_use]
    #[cfg(feature = "plugins")]
    pub(crate) fn uses_language(&self, lang_name: &str) -> bool {
        self.language_name == lang_name
            || self
                .injection_layers
                .iter()
                .any(|l| l.language_name == lang_name)
            || self.dynamic_injection_layers.contains_key(lang_name)
    }

    #[must_use]
    #[cfg(feature = "plugins")]
    pub(crate) fn snapshot(
        &self,
        buf: u64,
        buffer: &TextBuffer,
    ) -> Option<super::snapshot::BufferSyntax> {
        use super::snapshot::{BufferSyntax, SnapshotText, SyntaxSnapshot};
        use std::rc::Rc;

        let tree = self.tree.clone()?;
        let text = Rc::new(SnapshotText::Buffer(buffer.clone()));
        let host = Rc::new(SyntaxSnapshot::new(
            Some(buf),
            self.language_name.clone(),
            tree,
            Rc::clone(&text),
        ));
        let injected = self
            .injection_layers
            .iter()
            .chain(self.dynamic_injection_layers.values())
            .filter_map(|layer| {
                Some(Rc::new(SyntaxSnapshot::new(
                    Some(buf),
                    layer.language_name.clone(),
                    layer.tree.clone()?,
                    Rc::clone(&text),
                )))
            })
            .collect();
        Some(BufferSyntax { host, injected })
    }
}

/// `set_included_ranges` requires sorted, non-overlapping ranges.
fn sort_included_ranges(ranges: &mut Vec<Range<usize>>) {
    ranges.sort_by(|a, b| a.start.cmp(&b.start).then(a.end.cmp(&b.end)));
    ranges.dedup();
}

/// Collects `(range, language)` pairs for every dynamic injection match.
fn collect_injections(
    query: &Query,
    tree: &Tree,
    source: Source,
    lang_cap_idx: u32,
    content_cap_idx: u32,
) -> Vec<(Range<usize>, String)> {
    let mut found: Vec<(Range<usize>, String)> = Vec::new();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, tree.root_node(), source.node_text());

    while let Some(m) = matches.next() {
        let mut lang_name: Option<String> = None;
        let mut content_range: Option<Range<usize>> = None;

        for cap in m.captures() {
            if cap.index == lang_cap_idx {
                let text = source.text(cap.node.byte_range());
                lang_name = Some(normalize_lang_name(
                    std::str::from_utf8(&text).unwrap_or("").trim(),
                ));
            } else if cap.index == content_cap_idx {
                content_range = Some(cap.node.byte_range());
            }
        }

        // Some patterns (e.g. markdown HTML blocks/frontmatter) supply the
        // language via `#set! injection.language "x"` instead of a capture.
        if lang_name.is_none() {
            for prop in query.property_settings(m.pattern_index) {
                if &*prop.key == "injection.language" {
                    if let Some(v) = &prop.value {
                        lang_name = Some(normalize_lang_name(v));
                    }
                }
            }
        }

        if let (Some(lang), Some(range)) = (lang_name, content_range) {
            if !lang.is_empty() {
                found.push((range, lang));
            }
        }
    }
    found
}

/// Creates an unparsed dynamic injection layer for `lang_name`.
fn new_dynamic_layer(
    loader: &super::loader::LanguageLoader,
    lang_name: &str,
) -> Option<InjectedLayer> {
    let lang_loaded = loader.load_language(lang_name).ok()?;
    let highlights_query = loader
        .load_query(lang_name, "highlights")
        .ok()
        .and_then(|src| Query::new(&lang_loaded.language, &src).ok())
        .map(Arc::new);
    Some(InjectedLayer::new(
        lang_loaded.language,
        lang_name.to_owned(),
        highlights_query,
    ))
}

// Public factory

/// Build a `Syntax` with injection layers pre-configured from the loader:
/// pre-created for static grammars (Svelte/HTML), lazy for dynamic ones (Markdown).
pub(crate) fn build_syntax(
    loaded: LoadedLanguage,
    highlights_query: Option<Arc<Query>>,
    language_loader: &Arc<super::loader::LanguageLoader>,
) -> Syntax {
    let mut syntax = Syntax::new(loaded, highlights_query);
    syntax.language_loader = Some(language_loader.clone());

    if let Some(inj_src) = language_loader.load_injections_query(&syntax.language_name) {
        if let Ok(inj_query) = Query::new(&syntax.language, &inj_src) {
            let inj_query = Arc::new(inj_query);
            let cap_names: Vec<String> = inj_query
                .capture_names()
                .iter()
                .map(std::string::ToString::to_string)
                .collect();

            let is_dynamic = cap_names.contains(&"injection.language".to_string());

            if is_dynamic {
                // Dynamic protocol (e.g. Markdown): layers are created at parse time.
                syntax.injections_query = Some(inj_query);
            } else {
                // Static protocol (e.g. Svelte, HTML): pre-create one layer per capture.
                let mut capture_langs: Vec<(u32, String)> = Vec::new();
                let mut layers: Vec<InjectedLayer> = Vec::new();

                for (idx, name) in (0_u32..).zip(cap_names.iter()) {
                    if let Ok(lang_loaded) = language_loader.load_language(name) {
                        let lang_name = lang_loaded.name.clone();
                        let layer_query = language_loader
                            .load_query(&lang_name, "highlights")
                            .ok()
                            .and_then(|src| Query::new(&lang_loaded.language, &src).ok())
                            .map(Arc::new);

                        capture_langs.push((idx, lang_name.clone()));
                        layers.push(InjectedLayer::new(
                            lang_loaded.language,
                            lang_name,
                            layer_query,
                        ));
                    }
                }

                syntax.set_injections(inj_query, capture_langs, layers);
            }
        }
    }

    syntax
}

// Helpers

/// Normalize common language tag aliases used in fenced code blocks.
fn normalize_lang_name(name: &str) -> String {
    match name {
        "rs" => "rust".to_string(),
        "py" | "python3" => "python".to_string(),
        "js" | "mjs" | "cjs" => "javascript".to_string(),
        "ts" => "typescript".to_string(),
        "sh" | "bash" | "zsh" => "bash".to_string(),
        "rb" => "ruby".to_string(),
        "yml" => "yaml".to_string(),
        "md" | "markdown" => "markdown".to_string(),
        other => other.to_lowercase(),
    }
}

fn flatten_highlights(mut found: Vec<(Range<usize>, u32, usize)>) -> Vec<Highlight> {
    found.sort_by(|a, b| {
        a.0.start
            .cmp(&b.0.start)
            .then(b.0.end.cmp(&a.0.end))
            .then(a.2.cmp(&b.2))
    });

    let mut out: Vec<Highlight> = Vec::new();
    let mut open: Vec<(usize, u32)> = Vec::new();
    let mut pos = 0;
    for (range, capture, _) in found {
        emit_open(&mut out, &mut open, &mut pos, range.start);
        pos = pos.max(range.start);
        open.push((range.end, capture));
    }
    emit_open(&mut out, &mut open, &mut pos, usize::MAX);
    out
}

fn emit_open(
    out: &mut Vec<Highlight>,
    open: &mut Vec<(usize, u32)>,
    pos: &mut usize,
    target: usize,
) {
    while let Some(&(end, capture)) = open.last() {
        if end <= *pos {
            open.pop();
            continue;
        }
        if *pos >= target {
            break;
        }
        let seg_end = end.min(target);
        match out.last_mut() {
            Some(last) if last.0.end == *pos && last.1 == capture => last.0.end = seg_end,
            _ => out.push((*pos..seg_end, capture)),
        }
        *pos = seg_end;
    }
}
