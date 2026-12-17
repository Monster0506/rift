//! Piece table backed by a Rope (AVL tree) for O(log N) insertion, deletion,
//! and line indexing, with immutable Original and append-only Add buffers.

use crate::character::{Character, C1_CONTROL_MIN};
use std::cmp::max;
use std::sync::Arc;

// Code point thresholds where a char's UTF-8 encoding grows past 1, 2, 3 bytes.
const UTF8_TWO_BYTE_MIN: u32 = 0x80;
const UTF8_THREE_BYTE_MIN: u32 = 0x800;
const UTF8_FOUR_BYTE_MIN: u32 = 0x1_0000;

/// UTF-8 length of a character, computed without a narrowing cast.
fn utf8_len(c: Character) -> u32 {
    match c {
        Character::Unicode(ch) => {
            let v = u32::from(ch);
            1 + u32::from(v >= UTF8_TWO_BYTE_MIN)
                + u32::from(v >= UTF8_THREE_BYTE_MIN)
                + u32::from(v >= UTF8_FOUR_BYTE_MIN)
        }
        Character::Control(b) if b >= C1_CONTROL_MIN => 2,
        Character::Byte(_) | Character::Tab | Character::Newline | Character::Control(_) => 1,
    }
}

const ADD_CHUNK_CHARS: usize = 1024;

#[derive(Debug)]
struct Source {
    chars: Vec<Character>,
    byte_prefix: Vec<u32>,
    newlines: Vec<usize>,
}

impl Clone for Source {
    fn clone(&self) -> Self {
        let capacity = self.chars.len().max(ADD_CHUNK_CHARS);
        let mut chars = Vec::with_capacity(capacity);
        chars.extend_from_slice(&self.chars);
        let mut byte_prefix = Vec::with_capacity(capacity + 1);
        byte_prefix.extend_from_slice(&self.byte_prefix);
        Self {
            chars,
            byte_prefix,
            newlines: self.newlines.clone(),
        }
    }
}

impl Source {
    fn new(chars: Vec<Character>) -> Self {
        let mut source = Self {
            chars: Vec::new(),
            byte_prefix: Vec::with_capacity(chars.len() + 1),
            newlines: Vec::new(),
        };
        source.byte_prefix.push(0);
        source.index(&chars);
        source.chars = chars;
        source
    }

    fn push(&mut self, text: &[Character]) {
        self.index(text);
        self.chars.extend_from_slice(text);
    }

    fn index(&mut self, text: &[Character]) {
        let base = self.chars.len();
        let mut bytes = *self.byte_prefix.last().unwrap();
        for (i, c) in text.iter().enumerate() {
            bytes += utf8_len(*c);
            self.byte_prefix.push(bytes);
            if *c == Character::Newline {
                self.newlines.push(base + i);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Sources<'a> {
    sealed: &'a [Arc<Source>],
    open: &'a Source,
}

impl<'a> Sources<'a> {
    fn get(self, index: usize) -> &'a Source {
        self.sealed.get(index).map_or(self.open, |source| source)
    }

    fn slice(self, piece: &Piece) -> &'a [Character] {
        &self.get(piece.source).chars[piece.start..piece.start + piece.len]
    }
}

#[derive(Clone, Debug)]
struct Piece {
    source: usize,
    start: usize,
    len: usize,
}

#[derive(Clone, Debug)]
struct Node {
    left: Option<Arc<Self>>,
    right: Option<Arc<Self>>,
    piece: Piece,

    // Metadata
    len: usize,      // Length in Characters of this subtree
    byte_len: usize, // Length in bytes (UTF-8) of this subtree
    newlines: usize, // Number of newlines in this subtree
    piece_newlines: usize,
    piece_byte_len: usize, // Cached byte length of the piece
    height: usize,         // Height for AVL balancing
}

/// A Piece Table backed by an AVL Tree (Rope).
#[derive(Clone, Debug)]
pub struct PieceTable {
    root: Option<Arc<Node>>,
    sealed: Arc<Vec<Arc<Source>>>,
    open: Arc<Source>,
}

impl PieceTable {
    #[must_use]
    pub fn new(original: Vec<Character>) -> Self {
        let len = original.len();
        let original = Source::new(original);
        let byte_len = original.byte_prefix[len] as usize;
        let newlines = original.newlines.len();
        let piece = Piece {
            source: 0,
            start: 0,
            len,
        };

        let root = if len > 0 {
            Some(Arc::new(Node {
                left: None,
                right: None,
                piece,
                len,
                byte_len,
                newlines,
                piece_newlines: newlines,
                piece_byte_len: byte_len,
                height: 1,
            }))
        } else {
            None
        };

        Self {
            root,
            sealed: Arc::new(vec![Arc::new(original)]),
            open: Arc::new(Source::new(Vec::new())),
        }
    }

    fn sources(&self) -> Sources<'_> {
        Sources {
            sealed: &self.sealed,
            open: &self.open,
        }
    }

    fn open_fits(&self, added: usize) -> bool {
        self.open.chars.is_empty() || self.open.chars.len() + added <= ADD_CHUNK_CHARS
    }

    fn push_add(&mut self, text: &[Character]) -> Piece {
        if !self.open_fits(text.len()) {
            let full = std::mem::replace(&mut self.open, Arc::new(Source::new(Vec::new())));
            Arc::make_mut(&mut self.sealed).push(full);
        }
        let open = Arc::make_mut(&mut self.open);
        let start = open.chars.len();
        open.push(text);
        Piece {
            source: self.sealed.len(),
            start,
            len: text.len(),
        }
    }

    #[must_use]
    pub(super) fn len(&self) -> usize {
        self.root.as_ref().map_or(0, |n| n.len)
    }

    #[must_use]
    pub(super) fn byte_len(&self) -> usize {
        self.root.as_ref().map_or(0, |n| n.byte_len)
    }

    #[must_use]
    pub(super) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[cfg(any(debug_assertions, test))]
    pub(super) fn check_invariants(&self) -> Vec<String> {
        let mut out = Vec::new();
        check_tree_metadata(self.root.as_deref(), &mut out);
        out
    }

    #[cfg(any(debug_assertions, test))]
    pub(super) fn check_newline_invariants(&self) -> Vec<String> {
        let mut out = Vec::new();
        let sources = self.sources();
        for index in 0..=self.sealed.len() {
            let source = sources.get(index);
            let actual = source
                .chars
                .iter()
                .enumerate()
                .filter(|(_, c)| **c == Character::Newline)
                .map(|(i, _)| i);
            if !actual.eq(source.newlines.iter().copied()) {
                out.push(format!(
                    "source {index} newline positions do not match its text"
                ));
            }
            if source.byte_prefix.len() != source.chars.len() + 1 {
                out.push(format!(
                    "source {index} byte prefix has {} entries for {} chars",
                    source.byte_prefix.len(),
                    source.chars.len()
                ));
            }
        }
        check_piece_newlines(self.root.as_deref(), sources, &mut out);
        out
    }

    #[must_use]
    pub(crate) fn chunks(&self) -> PieceTableChunkIterator<'_> {
        PieceTableChunkIterator::new(self.root.as_deref(), self.sources())
    }

    pub(super) fn insert(&mut self, pos: usize, text: &[Character]) {
        if text.is_empty() {
            return;
        }

        let (newlines, byte_len) = count_stats(text);

        if pos == self.len() && self.open_fits(text.len()) {
            let open = self.sealed.len();
            let add_end = self.open.chars.len();
            if let Some(root) = &mut self.root {
                if extend_last_piece(root, open, add_end, text.len(), newlines, byte_len) {
                    self.push_add(text);
                    #[cfg(debug_assertions)]
                    assert_tree_metadata(self.root.as_deref());
                    return;
                }
            }
        }

        let new_piece = self.push_add(text);

        let new_node = Arc::new(Node {
            left: None,
            right: None,
            piece: new_piece,
            len: text.len(),
            byte_len,
            newlines,
            piece_newlines: newlines,
            piece_byte_len: byte_len,
            height: 1,
        });

        self.root = Some(insert_node(self.root.take(), pos, new_node, self.sources()));

        #[cfg(debug_assertions)]
        assert_tree_metadata(self.root.as_deref());
    }

    /// Replace `count` characters starting at `pos` with `text` in one pass.
    pub(super) fn replace(&mut self, pos: usize, count: usize, text: &[Character]) {
        if count == 0 {
            self.insert(pos, text);
            return;
        }
        if text.is_empty() {
            self.delete(pos..pos + count);
            return;
        }

        let piece = self.push_add(text);
        let (new_nl, new_bytes) = count_stats(text);

        let new_node = Arc::new(Node {
            left: None,
            right: None,
            piece,
            len: text.len(),
            byte_len: new_bytes,
            newlines: new_nl,
            piece_newlines: new_nl,
            piece_byte_len: new_bytes,
            height: 1,
        });

        let (left, right_part) = split(self.root.take(), pos, self.sources());
        let (_, right) = split(right_part, count, self.sources());
        self.root = Some(join_with_root(left, new_node, right));

        #[cfg(debug_assertions)]
        assert_tree_metadata(self.root.as_deref());
    }

    pub(super) fn delete(&mut self, range: std::ops::Range<usize>) {
        let start = range.start;
        let end = range.end;
        if start >= end {
            return;
        }

        if end == self.len() {
            let count = end - start;
            let sources = Sources {
                sealed: &self.sealed,
                open: &self.open,
            };
            if let Some(root) = &mut self.root {
                if trim_last_piece(root, count, sources).is_some() {
                    #[cfg(debug_assertions)]
                    assert_tree_metadata(self.root.as_deref());
                    return;
                }
            }
        }

        let (left, right_part) = split(self.root.take(), start, self.sources());
        let (_, right) = split(right_part, end - start, self.sources());

        self.root = merge(left, right);

        #[cfg(debug_assertions)]
        assert_tree_metadata(self.root.as_deref());
    }

    #[must_use]
    pub(super) fn get_line_count(&self) -> usize {
        self.root.as_ref().map_or(0, |n| n.newlines) + 1
    }

    #[must_use]
    /// # Panics
    /// Panics if `pos` is not less than the buffer length.
    pub(super) fn char_at(&self, pos: usize) -> Character {
        assert!(pos < self.len(), "Index out of bounds");
        get_char_recursive(self.root.as_deref(), pos, self.sources())
    }

    #[must_use]
    pub(super) fn bytes_range(&self, range: std::ops::Range<usize>) -> Vec<u8> {
        let mut result = Vec::new();
        collect_bytes_range(self.root.as_deref(), range, self.sources(), &mut result);
        result
    }

    #[must_use]
    pub(super) fn line_start_offset(&self, line_idx: usize) -> usize {
        if line_idx == 0 {
            return 0;
        }
        if line_idx >= self.get_line_count() {
            return self.len();
        }
        find_nth_newline_end(self.root.as_deref(), line_idx, self.sources())
    }

    #[must_use]
    pub(super) fn line_at_char(&self, pos: usize) -> usize {
        if pos >= self.len() {
            return self.get_line_count() - 1;
        }
        get_line_at_pos(self.root.as_deref(), pos, self.sources())
    }

    #[must_use]
    pub(crate) fn line_starts(&self, first_line: usize) -> LineStarts<'_> {
        LineStarts::new(self.root.as_deref(), first_line, self.sources())
    }

    #[must_use]
    pub(super) fn char_to_byte(&self, char_index: usize) -> usize {
        if char_index >= self.len() {
            return self.byte_len();
        }
        get_byte_offset_recursive(self.root.as_deref(), char_index, self.sources())
    }

    /// Convert byte offset to character index (the char containing the byte, or starting at
    /// it). O(log n) to the target piece, then a binary search within it instead of a scan.
    #[must_use]
    pub(super) fn byte_to_char(&self, byte_offset: usize) -> usize {
        if byte_offset >= self.byte_len() {
            return self.len();
        }
        get_char_idx_recursive(self.root.as_deref(), byte_offset, self.sources())
    }

    /// Get an O(N) iterator over the characters
    #[must_use]
    pub(crate) fn iter(&self) -> PieceTableIterator<'_> {
        PieceTableIterator::new(self.root.as_deref(), self.sources())
    }

    /// Collect all logical bytes (UTF-8) from the buffer
    #[must_use]
    pub(crate) fn to_logical_bytes(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(self.byte_len());
        for c in self {
            c.encode_utf8(&mut buf);
        }
        buf
    }

    /// Get an iterator starting at a specific character index
    #[must_use]
    pub(super) fn iter_at(&self, start_pos: usize) -> PieceTableIterator<'_> {
        PieceTableIterator::new_at(self.root.as_deref(), start_pos, self.sources())
    }

    /// Get a chunk iterator starting at a specific character index
    #[must_use]
    pub(crate) fn iter_chunks_at(&self, start_pos: usize) -> PieceTableChunkIterator<'_> {
        PieceTableChunkIterator::new_at(self.root.as_deref(), start_pos, self.sources())
    }
}

impl<'a> IntoIterator for &'a PieceTable {
    type Item = Character;
    type IntoIter = PieceTableIterator<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// efficient O(N) iterator for `PieceTable`
// Max stack depth for AVL tree iterator. 64 is sufficient for 2^64 elements.
const MAX_STACK: usize = 64;

/// efficient O(N) iterator for `PieceTable`
#[derive(Clone)]
pub struct PieceTableIterator<'a> {
    // Fixed size stack to avoid allocation on clone
    stack: [Option<&'a Node>; MAX_STACK],
    stack_top: usize,
    current_piece: Option<&'a [Character]>,
    current_piece_idx: usize,
    sources: Sources<'a>,
}

impl<'a> PieceTableIterator<'a> {
    fn new(root: Option<&'a Node>, sources: Sources<'a>) -> Self {
        let mut iter = Self {
            stack: [None; MAX_STACK],
            stack_top: 0,
            current_piece: None,
            current_piece_idx: 0,
            sources,
        };
        if let Some(node) = root {
            iter.push_node(node);
        }
        iter
    }

    fn new_at(root: Option<&'a Node>, start_pos: usize, sources: Sources<'a>) -> Self {
        let mut iter = Self {
            stack: [None; MAX_STACK],
            stack_top: 0,
            current_piece: None,
            current_piece_idx: 0,
            sources,
        };

        let mut current = root;
        let mut remaining = start_pos;

        while let Some(node) = current {
            let left_len = node.left.as_ref().map_or(0, |n| n.len);

            if remaining < left_len {
                // Target is in left subtree
                iter.push_stack(node);
                current = node.left.as_deref();
            } else if remaining < left_len + node.piece.len {
                // Target is in this node's piece
                let offset = remaining - left_len;
                let slice = sources.slice(&node.piece);

                iter.current_piece = Some(slice);
                iter.current_piece_idx = offset;

                // Push right child to be processed after this piece
                if let Some(right) = &node.right {
                    iter.push_node(right);
                }

                // Stack already contains ancestors (from "going left")
                return iter;
            } else {
                // Target is in right subtree
                remaining -= left_len + node.piece.len;
                // Don't push this node since we're past it
                current = node.right.as_deref();
            }
        }

        iter
    }

    fn push_stack(&mut self, node: &'a Node) {
        if self.stack_top < MAX_STACK {
            self.stack[self.stack_top] = Some(node);
            self.stack_top += 1;
        } else {
            panic!("PieceTableIterator stack overflow");
        }
    }

    // Pushes node and traverses all the way left
    fn push_node(&mut self, mut node: &'a Node) {
        self.push_stack(node);
        while let Some(left) = &node.left {
            self.push_stack(left);
            node = left;
        }
    }

    const fn pop_stack(&mut self) -> Option<&'a Node> {
        if self.stack_top > 0 {
            self.stack_top -= 1;
            self.stack[self.stack_top]
        } else {
            None
        }
    }
}

impl Iterator for PieceTableIterator<'_> {
    type Item = Character;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(slice) = self.current_piece {
                if self.current_piece_idx < slice.len() {
                    let c = slice[self.current_piece_idx];
                    self.current_piece_idx += 1;
                    return Some(c);
                }
                self.current_piece = None;
            }

            let node = self.pop_stack()?;
            let slice = self.sources.slice(&node.piece);
            if !slice.is_empty() {
                self.current_piece = Some(slice);
                self.current_piece_idx = 0; // Start at 0
                                            // Loop again to consume from current_piece
            }
            // Empty pieces just traverse right
            if let Some(right) = &node.right {
                self.push_node(right);
            }
        }
    }
}

/// Iterator that yields chunks (&[Character]) instead of single characters.
/// This allows for vectorized/optimized processing of contiguous segments.
#[derive(Clone)]
pub struct PieceTableChunkIterator<'a> {
    stack: [Option<&'a Node>; MAX_STACK],
    stack_top: usize,
    current_piece: Option<&'a [Character]>,
    current_piece_idx: usize,
    sources: Sources<'a>,
}

impl<'a> PieceTableChunkIterator<'a> {
    fn new(root: Option<&'a Node>, sources: Sources<'a>) -> Self {
        Self::new_at(root, 0, sources)
    }

    fn new_at(root: Option<&'a Node>, start_pos: usize, sources: Sources<'a>) -> Self {
        // Same logic as PieceTableIterator::new_at, just creates ChunkIterator
        let mut iter = Self {
            stack: [None; MAX_STACK],
            stack_top: 0,
            current_piece: None,
            current_piece_idx: 0,
            sources,
        };

        let mut current = root;
        let mut remaining = start_pos;

        while let Some(node) = current {
            let left_len = node.left.as_ref().map_or(0, |n| n.len);

            if remaining < left_len {
                iter.push_stack(node);
                current = node.left.as_deref();
            } else if remaining < left_len + node.piece.len {
                let offset = remaining - left_len;
                let slice = sources.slice(&node.piece);

                iter.current_piece = Some(slice);
                iter.current_piece_idx = offset;

                if let Some(right) = &node.right {
                    iter.push_node(right);
                }
                return iter;
            } else {
                remaining -= left_len + node.piece.len;
                current = node.right.as_deref();
            }
        }
        iter
    }

    const fn push_stack(&mut self, node: &'a Node) {
        if self.stack_top < MAX_STACK {
            self.stack[self.stack_top] = Some(node);
            self.stack_top += 1;
        }
    }

    fn push_node(&mut self, mut node: &'a Node) {
        self.push_stack(node);
        while let Some(left) = &node.left {
            self.push_stack(left);
            node = left;
        }
    }

    const fn pop_stack(&mut self) -> Option<&'a Node> {
        if self.stack_top > 0 {
            self.stack_top -= 1;
            self.stack[self.stack_top]
        } else {
            None
        }
    }
}

impl<'a> Iterator for PieceTableChunkIterator<'a> {
    type Item = &'a [Character];

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            // If we have a current piece, check if there's rest of it
            if let Some(slice) = self.current_piece {
                if self.current_piece_idx < slice.len() {
                    let chunk = &slice[self.current_piece_idx..];
                    // Advance index to end effectively consuming the chunk
                    self.current_piece_idx = slice.len();
                    return Some(chunk);
                }
                self.current_piece = None;
            }

            // Fetch next piece from tree
            let node = self.pop_stack()?;
            let slice = self.sources.slice(&node.piece);
            if !slice.is_empty() {
                self.current_piece = Some(slice);
                self.current_piece_idx = 0;
                if let Some(right) = &node.right {
                    self.push_node(right);
                }
                // Loop again to consume
            } else if let Some(right) = &node.right {
                self.push_node(right);
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct LineStarts<'a> {
    stack: [Option<&'a Node>; MAX_STACK],
    stack_top: usize,
    pending_zero: bool,
    newlines: std::slice::Iter<'a, usize>,
    shift: usize,
    next_piece_start: usize,
    sources: Sources<'a>,
}

impl<'a> LineStarts<'a> {
    fn new(root: Option<&'a Node>, first_line: usize, sources: Sources<'a>) -> Self {
        let mut iter = Self {
            stack: [None; MAX_STACK],
            stack_top: 0,
            pending_zero: first_line == 0,
            newlines: [].iter(),
            shift: 0,
            next_piece_start: 0,
            sources,
        };
        let mut target = first_line.max(1);
        let mut base = 0;
        let mut current = root;
        while let Some(node) = current {
            let left_nl = node.left.as_ref().map_or(0, |n| n.newlines);
            let left_len = node.left.as_ref().map_or(0, |n| n.len);
            if target <= left_nl {
                iter.push_stack(node);
                current = node.left.as_deref();
                continue;
            }
            target -= left_nl;
            if target <= node.piece_newlines {
                let piece_start = base + left_len;
                iter.newlines = piece_newlines(node, sources)[target - 1..].iter();
                iter.shift = (piece_start + 1).wrapping_sub(node.piece.start);
                iter.next_piece_start = piece_start + node.piece.len;
                if let Some(right) = &node.right {
                    iter.push_node(right);
                }
                return iter;
            }
            target -= node.piece_newlines;
            base += left_len + node.piece.len;
            current = node.right.as_deref();
        }
        iter
    }

    fn push_stack(&mut self, node: &'a Node) {
        assert!(self.stack_top < MAX_STACK, "LineStarts stack overflow");
        self.stack[self.stack_top] = Some(node);
        self.stack_top += 1;
    }

    fn push_node(&mut self, mut node: &'a Node) {
        self.push_stack(node);
        while let Some(left) = &node.left {
            self.push_stack(left);
            node = left;
        }
    }

    const fn pop_stack(&mut self) -> Option<&'a Node> {
        if self.stack_top > 0 {
            self.stack_top -= 1;
            self.stack[self.stack_top]
        } else {
            None
        }
    }
}

impl Iterator for LineStarts<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        if self.pending_zero {
            self.pending_zero = false;
            return Some(0);
        }
        loop {
            if let Some(&pos) = self.newlines.next() {
                return Some(pos.wrapping_add(self.shift));
            }
            let node = self.pop_stack()?;
            let piece_start = self.next_piece_start;
            self.next_piece_start += node.piece.len;
            if node.piece_newlines > 0 {
                self.newlines = piece_newlines(node, self.sources).iter();
                self.shift = (piece_start + 1).wrapping_sub(node.piece.start);
            }
            if let Some(right) = &node.right {
                self.push_node(right);
            }
        }
    }
}

impl std::fmt::Display for PieceTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut chars = Vec::with_capacity(self.len());
        collect_chars(self.root.as_deref(), self.sources(), &mut chars);
        for ch in chars {
            ch.render(f)?;
        }
        Ok(())
    }
}

fn extend_last_piece(
    node: &mut Arc<Node>,
    open: usize,
    add_end: usize,
    added_len: usize,
    added_nl: usize,
    added_bytes: usize,
) -> bool {
    if node.right.is_some() {
        let node_mut = Arc::make_mut(node);
        let right = node_mut.right.as_mut().unwrap();
        if extend_last_piece(right, open, add_end, added_len, added_nl, added_bytes) {
            node_mut.len += added_len;
            node_mut.byte_len += added_bytes;
            node_mut.newlines += added_nl;
            return true;
        }
        return false;
    }

    // This is the rightmost node.
    if node.piece.source == open && node.piece.start + node.piece.len == add_end {
        let node_mut = Arc::make_mut(node);
        node_mut.piece.len += added_len;
        node_mut.piece_newlines += added_nl;
        node_mut.piece_byte_len += added_bytes;
        node_mut.len += added_len;
        node_mut.byte_len += added_bytes;
        node_mut.newlines += added_nl;
        true
    } else {
        false
    }
}

/// Attempt to shrink the rightmost piece by `count` chars from its tail.
fn trim_last_piece(
    node: &mut Arc<Node>,
    count: usize,
    sources: Sources<'_>,
) -> Option<(usize, usize)> {
    if node.right.is_some() {
        let node_mut = Arc::make_mut(node);
        let right = node_mut.right.as_mut()?;
        if let Some((removed_nl, removed_bytes)) = trim_last_piece(right, count, sources) {
            node_mut.len -= count;
            node_mut.byte_len -= removed_bytes;
            node_mut.newlines -= removed_nl;
            return Some((removed_nl, removed_bytes));
        }
        return None;
    }

    if node.piece.len > count {
        let slice = sources.slice(&node.piece);
        let (removed_nl, removed_bytes) = count_stats(&slice[node.piece.len - count..]);

        let node_mut = Arc::make_mut(node);
        node_mut.piece.len -= count;
        node_mut.piece_newlines -= removed_nl;
        node_mut.piece_byte_len -= removed_bytes;
        node_mut.len -= count;
        node_mut.byte_len -= removed_bytes;
        node_mut.newlines -= removed_nl;
        Some((removed_nl, removed_bytes))
    } else {
        None
    }
}

// --- Tree Operations ---

fn height(node: Option<&Arc<Node>>) -> usize {
    node.map_or(0, |n| n.height)
}

fn update(node: &mut Arc<Node>) {
    let left_len = node.left.as_ref().map_or(0, |n| n.len);
    let right_len = node.right.as_ref().map_or(0, |n| n.len);
    let left_byte_len = node.left.as_ref().map_or(0, |n| n.byte_len);
    let right_byte_len = node.right.as_ref().map_or(0, |n| n.byte_len);
    let left_nl = node.left.as_ref().map_or(0, |n| n.newlines);
    let right_nl = node.right.as_ref().map_or(0, |n| n.newlines);
    let h = 1 + max(height(node.left.as_ref()), height(node.right.as_ref()));

    let node_mut = Arc::make_mut(node);
    node_mut.len = left_len + node_mut.piece.len + right_len;
    node_mut.byte_len = left_byte_len + node_mut.piece_byte_len + right_byte_len;
    node_mut.newlines = left_nl + node_mut.piece_newlines + right_nl;
    node_mut.height = h;
}

fn balance(mut node: Arc<Node>) -> Arc<Node> {
    update(&mut node);
    let balance_factor =
        height(node.left.as_ref()).cast_signed() - height(node.right.as_ref()).cast_signed();

    if balance_factor > 1 {
        if height(node.left.as_ref().unwrap().left.as_ref())
            >= height(node.left.as_ref().unwrap().right.as_ref())
        {
            return rotate_right(node);
        }
        return rotate_left_right(node);
    } else if balance_factor < -1 {
        if height(node.right.as_ref().unwrap().right.as_ref())
            >= height(node.right.as_ref().unwrap().left.as_ref())
        {
            return rotate_left(node);
        }
        return rotate_right_left(node);
    }
    node
}

fn rotate_right(mut node: Arc<Node>) -> Arc<Node> {
    let mut new_root = Arc::make_mut(&mut node).left.take().unwrap();
    Arc::make_mut(&mut node).left = Arc::make_mut(&mut new_root).right.take();
    update(&mut node);
    Arc::make_mut(&mut new_root).right = Some(node);
    update(&mut new_root);
    new_root
}

fn rotate_left(mut node: Arc<Node>) -> Arc<Node> {
    let mut new_root = Arc::make_mut(&mut node).right.take().unwrap();
    Arc::make_mut(&mut node).right = Arc::make_mut(&mut new_root).left.take();
    update(&mut node);
    Arc::make_mut(&mut new_root).left = Some(node);
    update(&mut new_root);
    new_root
}

fn rotate_left_right(mut node: Arc<Node>) -> Arc<Node> {
    let left = Arc::make_mut(&mut node).left.take().unwrap();
    Arc::make_mut(&mut node).left = Some(rotate_left(left));
    rotate_right(node)
}

fn rotate_right_left(mut node: Arc<Node>) -> Arc<Node> {
    let right = Arc::make_mut(&mut node).right.take().unwrap();
    Arc::make_mut(&mut node).right = Some(rotate_right(right));
    rotate_left(node)
}

// --- Split and Merge ---

fn split(
    root: Option<Arc<Node>>,
    pos: usize,
    sources: Sources<'_>,
) -> (Option<Arc<Node>>, Option<Arc<Node>>) {
    let Some(mut node) = root else {
        return (None, None);
    };
    let left_len = node.left.as_ref().map_or(0, |n| n.len);

    if pos < left_len {
        // Split in left child
        let taken_left = Arc::make_mut(&mut node).left.take();
        let (l, r) = split(taken_left, pos, sources);
        Arc::make_mut(&mut node).left = r;
        update(&mut node);
        (l, Some(node))
    } else if pos > left_len + node.piece.len {
        // Split in right child
        let taken_right = Arc::make_mut(&mut node).right.take();
        let (l, r) = split(taken_right, pos - (left_len + node.piece.len), sources);
        Arc::make_mut(&mut node).right = l;
        update(&mut node);
        (Some(node), r)
    } else {
        // Split in this node's piece
        let offset = pos - left_len;
        let node_mut = Arc::make_mut(&mut node);
        let right_child = node_mut.right.take();
        let left_child = node_mut.left.take();

        if offset == 0 {
            let node_mut = Arc::make_mut(&mut node);
            node_mut.left = None;
            node_mut.right = right_child;
            update(&mut node);
            (left_child, Some(node))
        } else if offset == node.piece.len {
            let node_mut = Arc::make_mut(&mut node);
            node_mut.left = left_child;
            node_mut.right = None;
            update(&mut node);
            (Some(node), right_child)
        } else {
            // Actual split of the piece. `split_piece_stats` derives both halves'
            // stats from cached totals (smaller-half scan) instead of an O(piece_len) rescan.
            let slice = sources.slice(&node.piece);
            let ((nl1, bytes1), (nl2, bytes2)) =
                split_piece_stats(slice, offset, node.piece_newlines, node.piece_byte_len);

            let p1 = Piece {
                source: node.piece.source,
                start: node.piece.start,
                len: offset,
            };
            let p2 = Piece {
                source: node.piece.source,
                start: node.piece.start + offset,
                len: node.piece.len - offset,
            };

            let n1 = Arc::new(Node {
                left: left_child,
                right: None,
                piece: p1,
                len: 0,
                byte_len: 0,
                newlines: 0,
                piece_newlines: 0, // will update
                piece_byte_len: 0,
                height: 1, // will update
            });
            let mut n1 = n1;
            update_node_metadata(&mut n1, nl1, bytes1);

            let n2 = Arc::new(Node {
                left: None,
                right: right_child,
                piece: p2,
                len: 0,
                byte_len: 0,
                newlines: 0,
                piece_newlines: 0,
                piece_byte_len: 0,
                height: 1, // will update
            });
            let mut n2 = n2;
            update_node_metadata(&mut n2, nl2, bytes2);

            (Some(n1), Some(n2))
        }
    }
}

fn merge(left: Option<Arc<Node>>, right: Option<Arc<Node>>) -> Option<Arc<Node>> {
    match (left, right) {
        (None, r) => r,
        (l, None) => l,
        (Some(l), Some(r)) => {
            let (new_left, center) = delete_max(l);
            Some(join_with_root(new_left, center, Some(r)))
        }
    }
}

fn delete_max(mut node: Arc<Node>) -> (Option<Arc<Node>>, Arc<Node>) {
    let node_mut = Arc::make_mut(&mut node);
    if let Some(right) = node_mut.right.take() {
        let (new_right, max) = delete_max(right);
        Arc::make_mut(&mut node).right = new_right;
        (Some(balance(node)), max)
    } else {
        let left = node_mut.left.take();
        (left, node)
    }
}

fn join_with_root(
    left: Option<Arc<Node>>,
    mut center: Arc<Node>,
    right: Option<Arc<Node>>,
) -> Arc<Node> {
    let lh = height(left.as_ref());
    let rh = height(right.as_ref());

    if (lh.cast_signed() - rh.cast_signed()).abs() <= 1 {
        let center_mut = Arc::make_mut(&mut center);
        center_mut.left = left;
        center_mut.right = right;
        update(&mut center);
        center
    } else if lh > rh {
        let mut left_node = left.unwrap();
        let taken_right = Arc::make_mut(&mut left_node).right.take();
        let new_right = join_with_root(taken_right, center, right);
        Arc::make_mut(&mut left_node).right = Some(new_right);
        balance(left_node)
    } else {
        let mut right_node = right.unwrap();
        let taken_left = Arc::make_mut(&mut right_node).left.take();
        let new_left = join_with_root(left, center, taken_left);
        Arc::make_mut(&mut right_node).left = Some(new_left);
        balance(right_node)
    }
}

fn insert_node(
    root: Option<Arc<Node>>,
    pos: usize,
    new_node: Arc<Node>,
    sources: Sources<'_>,
) -> Arc<Node> {
    let (left, right) = split(root, pos, sources);
    join_with_root(left, new_node, right)
}

// --- Helpers ---

fn count_stats(chars: &[Character]) -> (usize, usize) {
    let mut newlines = 0;
    let mut byte_len = 0;
    for c in chars {
        if *c == Character::Newline {
            newlines += 1;
        }
        byte_len += c.len_utf8();
    }
    (newlines, byte_len)
}

fn piece_newlines<'a>(node: &Node, sources: Sources<'a>) -> &'a [usize] {
    let newlines = &sources.get(node.piece.source).newlines;
    let first = newlines.partition_point(|&p| p < node.piece.start);
    &newlines[first..first + node.piece_newlines]
}

fn update_node_metadata(node: &mut Arc<Node>, piece_nl: usize, piece_bytes: usize) {
    let left_len = node.left.as_ref().map_or(0, |n| n.len);
    let right_len = node.right.as_ref().map_or(0, |n| n.len);
    let left_byte_len = node.left.as_ref().map_or(0, |n| n.byte_len);
    let right_byte_len = node.right.as_ref().map_or(0, |n| n.byte_len);
    let left_nl = node.left.as_ref().map_or(0, |n| n.newlines);
    let right_nl = node.right.as_ref().map_or(0, |n| n.newlines);
    let h = 1 + max(height(node.left.as_ref()), height(node.right.as_ref()));

    let node_mut = Arc::make_mut(node);
    node_mut.len = left_len + node_mut.piece.len + right_len;
    node_mut.piece_newlines = piece_nl;
    node_mut.piece_byte_len = piece_bytes;
    node_mut.byte_len = left_byte_len + piece_bytes + right_byte_len;
    node_mut.newlines = left_nl + piece_nl + right_nl;
    node_mut.height = h;
}

/// (newlines, `byte_len`) for both halves of a piece split at `offset`,
/// scanning only the smaller half instead of an `O(piece_len)` rescan of the whole piece.
fn split_piece_stats(
    slice: &[Character],
    offset: usize,
    total_newlines: usize,
    total_bytes: usize,
) -> ((usize, usize), (usize, usize)) {
    if offset <= slice.len() - offset {
        let (nl1, bytes1) = count_stats(&slice[..offset]);
        ((nl1, bytes1), (total_newlines - nl1, total_bytes - bytes1))
    } else {
        let (nl2, bytes2) = count_stats(&slice[offset..]);
        ((total_newlines - nl2, total_bytes - bytes2), (nl2, bytes2))
    }
}

fn collect_chars(node: Option<&Node>, sources: Sources<'_>, out: &mut Vec<Character>) {
    if let Some(n) = node {
        collect_chars(n.left.as_deref(), sources, out);
        out.extend_from_slice(sources.slice(&n.piece));
        collect_chars(n.right.as_deref(), sources, out);
    }
}

fn get_char_recursive(node: Option<&Node>, pos: usize, sources: Sources<'_>) -> Character {
    let Some(node) = node else {
        debug_assert!(false, "rope traversal reached None unexpectedly");
        return Character::from('\0');
    };
    let left_len = node.left.as_ref().map_or(0, |n| n.len);

    if pos < left_len {
        get_char_recursive(node.left.as_deref(), pos, sources)
    } else if pos < left_len + node.piece.len {
        let offset = pos - left_len;
        let slice = sources.slice(&node.piece);
        slice[offset]
    } else {
        get_char_recursive(
            node.right.as_deref(),
            pos - left_len - node.piece.len,
            sources,
        )
    }
}

fn collect_bytes_range(
    node: Option<&Node>,
    range: std::ops::Range<usize>,
    sources: Sources<'_>,
    out: &mut Vec<u8>,
) {
    if let Some(n) = node {
        let left_len = n.left.as_ref().map_or(0, |n| n.len);
        let piece_len = n.piece.len;
        let current_len = left_len + piece_len;

        // Check intersection with left child
        if range.start < left_len {
            let l_start = range.start;
            let l_end = std::cmp::min(range.end, left_len);
            collect_bytes_range(n.left.as_deref(), l_start..l_end, sources, out);
        }

        // Check intersection with current piece
        if range.end > left_len && range.start < current_len {
            let p_start = std::cmp::max(range.start, left_len) - left_len;
            let p_end = std::cmp::min(range.end, current_len) - left_len;

            let slice = sources.slice(&n.piece);
            for ch in &slice[p_start..p_end] {
                ch.encode_utf8(out);
            }
        }

        // Check intersection with right child
        if range.end > current_len {
            let r_start = std::cmp::max(range.start, current_len) - current_len;
            let r_end = range.end - current_len;
            collect_bytes_range(n.right.as_deref(), r_start..r_end, sources, out);
        }
    }
}

fn find_nth_newline_end(root: Option<&Node>, mut target: usize, sources: Sources<'_>) -> usize {
    let mut base = 0;
    let mut current = root;
    while let Some(node) = current {
        let left_nl = node.left.as_ref().map_or(0, |n| n.newlines);
        let left_len = node.left.as_ref().map_or(0, |n| n.len);
        if target <= left_nl {
            current = node.left.as_deref();
            continue;
        }
        target -= left_nl;
        if target <= node.piece_newlines {
            let pos = piece_newlines(node, sources)[target - 1];
            return base + left_len + pos - node.piece.start + 1;
        }
        target -= node.piece_newlines;
        base += left_len + node.piece.len;
        current = node.right.as_deref();
    }
    debug_assert!(false, "rope traversal reached None unexpectedly");
    base
}

fn get_line_at_pos(root: Option<&Node>, mut pos: usize, sources: Sources<'_>) -> usize {
    let mut line = 0;
    let mut current = root;
    while let Some(node) = current {
        let left_len = node.left.as_ref().map_or(0, |n| n.len);
        if pos < left_len {
            current = node.left.as_deref();
            continue;
        }
        line += node.left.as_ref().map_or(0, |n| n.newlines);
        pos -= left_len;
        if pos < node.piece.len {
            let end = node.piece.start + pos;
            return line + piece_newlines(node, sources).partition_point(|&p| p < end);
        }
        line += node.piece_newlines;
        pos -= node.piece.len;
        current = node.right.as_deref();
    }
    debug_assert!(false, "rope traversal reached None unexpectedly");
    line
}

fn get_byte_offset_recursive(node: Option<&Node>, char_pos: usize, sources: Sources<'_>) -> usize {
    let Some(node) = node else {
        debug_assert!(false, "rope traversal reached None unexpectedly");
        return 0;
    };
    let left_len = node.left.as_ref().map_or(0, |n| n.len);
    let left_byte_len = node.left.as_ref().map_or(0, |n| n.byte_len);

    if char_pos < left_len {
        get_byte_offset_recursive(node.left.as_deref(), char_pos, sources)
    } else if char_pos < left_len + node.piece.len {
        let offset = char_pos - left_len;
        let prefix = &sources.get(node.piece.source).byte_prefix;
        let piece_bytes = (prefix[node.piece.start + offset] - prefix[node.piece.start]) as usize;
        left_byte_len + piece_bytes
    } else {
        // In right child
        left_byte_len
            + node.piece_byte_len
            + get_byte_offset_recursive(
                node.right.as_deref(),
                char_pos - left_len - node.piece.len,
                sources,
            )
    }
}

fn get_char_idx_recursive(node: Option<&Node>, byte_pos: usize, sources: Sources<'_>) -> usize {
    let Some(node) = node else {
        debug_assert!(false, "rope traversal reached None unexpectedly");
        return 0;
    };
    let left_byte_len = node.left.as_ref().map_or(0, |n| n.byte_len);
    let left_len = node.left.as_ref().map_or(0, |n| n.len);

    if byte_pos < left_byte_len {
        get_char_idx_recursive(node.left.as_deref(), byte_pos, sources)
    } else if byte_pos < left_byte_len + node.piece_byte_len {
        let target_in_piece = u32::try_from(byte_pos - left_byte_len).unwrap_or(u32::MAX);
        let prefix = &sources.get(node.piece.source).byte_prefix;
        let base = prefix[node.piece.start];
        let target_absolute = base + target_in_piece;
        let hi = node.piece.start + node.piece.len;
        // Rightmost index i (0-based within the piece) with prefix[i] <= target_absolute.
        let idx = prefix[node.piece.start..=hi].partition_point(|&p| p <= target_absolute);
        left_len + idx.saturating_sub(1)
    } else {
        // In right child
        left_len
            + node.piece.len
            + get_char_idx_recursive(
                node.right.as_deref(),
                byte_pos - left_byte_len - node.piece_byte_len,
                sources,
            )
    }
}
#[cfg(any(debug_assertions, test))]
fn check_tree_metadata(node: Option<&Node>, out: &mut Vec<String>) {
    if let Some(n) = node {
        let left_len = n.left.as_ref().map_or(0, |l| l.len);
        let right_len = n.right.as_ref().map_or(0, |r| r.len);
        if n.len != left_len + n.piece.len + right_len {
            out.push(format!(
                "rope node len corrupt: node.len={} left.len={} piece.len={} right.len={}",
                n.len, left_len, n.piece.len, right_len
            ));
        }

        let left_nl = n.left.as_ref().map_or(0, |l| l.newlines);
        let right_nl = n.right.as_ref().map_or(0, |r| r.newlines);
        if n.newlines != left_nl + n.piece_newlines + right_nl {
            out.push(format!(
                "rope node newlines corrupt: node.newlines={} left.newlines={} piece_newlines={} right.newlines={}",
                n.newlines, left_nl, n.piece_newlines, right_nl
            ));
        }

        let left_byte_len = n.left.as_ref().map_or(0, |l| l.byte_len);
        let right_byte_len = n.right.as_ref().map_or(0, |r| r.byte_len);
        if n.byte_len != left_byte_len + n.piece_byte_len + right_byte_len {
            out.push(format!(
                "rope node byte_len corrupt: node.byte_len={} left.byte_len={} piece_byte_len={} right.byte_len={}",
                n.byte_len, left_byte_len, n.piece_byte_len, right_byte_len
            ));
        }

        check_tree_metadata(n.left.as_deref(), out);
        check_tree_metadata(n.right.as_deref(), out);
    }
}

#[cfg(any(debug_assertions, test))]
fn check_piece_newlines(node: Option<&Node>, sources: Sources<'_>, out: &mut Vec<String>) {
    if let Some(n) = node {
        let newlines = &sources.get(n.piece.source).newlines;
        let first = newlines.partition_point(|&p| p < n.piece.start);
        let end = newlines.partition_point(|&p| p < n.piece.start + n.piece.len);
        if end - first != n.piece_newlines {
            out.push(format!(
                "piece {:?} lists {} newline positions but piece_newlines={}",
                n.piece,
                end - first,
                n.piece_newlines
            ));
        }
        check_piece_newlines(n.left.as_deref(), sources, out);
        check_piece_newlines(n.right.as_deref(), sources, out);
    }
}

#[cfg(debug_assertions)]
fn assert_tree_metadata(node: Option<&Node>) {
    if let Some(n) = node {
        let left_len = n.left.as_ref().map_or(0, |l| l.len);
        let right_len = n.right.as_ref().map_or(0, |r| r.len);
        assert_eq!(
            n.len,
            left_len + n.piece.len + right_len,
            "len metadata corrupt"
        );

        let left_nl = n.left.as_ref().map_or(0, |l| l.newlines);
        let right_nl = n.right.as_ref().map_or(0, |r| r.newlines);
        assert_eq!(
            n.newlines,
            left_nl + n.piece_newlines + right_nl,
            "newlines metadata corrupt"
        );

        let left_byte_len = n.left.as_ref().map_or(0, |l| l.byte_len);
        let right_byte_len = n.right.as_ref().map_or(0, |r| r.byte_len);
        assert_eq!(
            n.byte_len,
            left_byte_len + n.piece_byte_len + right_byte_len,
            "byte_len metadata corrupt"
        );

        assert_tree_metadata(n.left.as_deref());
        assert_tree_metadata(n.right.as_deref());
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

#[cfg(test)]
mod conversion_tests;

#[cfg(test)]
mod iterator_tests;

#[cfg(test)]
mod logical_bytes_tests;
