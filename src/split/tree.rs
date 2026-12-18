use std::collections::BTreeMap;

use crate::document::DocumentId;

use crate::split::navigation::Direction;
use crate::split::window::{Window, WindowId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SplitDirection {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy)]
struct SplitPlacement {
    new_first: bool,
    first_ratio: f64,
}

pub(crate) fn cells_to_f64(cells: usize) -> f64 {
    f64::from(u32::try_from(cells).unwrap_or(u32::MAX))
}

#[derive(Clone)]
pub(crate) enum SplitNode {
    Leaf(WindowId),
    Split {
        direction: SplitDirection,
        ratio: f64,
        first: Box<Self>,
        second: Box<Self>,
    },
}

pub(crate) struct SplitTree {
    root: SplitNode,
    windows: BTreeMap<WindowId, Window>,
    closing: BTreeMap<WindowId, Window>,
    pub(super) focused_window: WindowId,
    previous_window: Option<WindowId>,
    next_window_id: WindowId,
    plugin_ids: std::cell::RefCell<Vec<WindowId>>,
    forced_id: Option<WindowId>,
}

impl SplitTree {
    #[must_use]
    pub(crate) fn new(doc_id: DocumentId, viewport_rows: usize, viewport_cols: usize) -> Self {
        let window_id = WindowId::new(1);
        let window = Window::new(doc_id, viewport_rows, viewport_cols);
        let mut windows = BTreeMap::new();
        windows.insert(window_id, window);

        Self {
            root: SplitNode::Leaf(window_id),
            windows,
            closing: BTreeMap::new(),
            focused_window: window_id,
            previous_window: None,
            next_window_id: WindowId::new(2),
            plugin_ids: std::cell::RefCell::new(Vec::new()),
            forced_id: None,
        }
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn refill_plugin_ids(&self, unused: &[u64]) -> Vec<u64> {
        let mut reserved = self.plugin_ids.borrow_mut();
        reserved.retain(|id| !unused.contains(&id.get()));
        let mut ids = Vec::with_capacity(32);
        let mut id = self.next_window_id;
        while ids.len() < 32 {
            if !reserved.contains(&id) {
                reserved.push(id);
                ids.push(id.get());
            }
            id = id.next();
        }
        ids.reverse();
        ids
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn claim_plugin_id(&mut self, id: WindowId) -> bool {
        let mut reserved = self.plugin_ids.borrow_mut();
        let Some(index) = reserved.iter().position(|&held| held == id) else {
            return false;
        };
        reserved.swap_remove(index);
        drop(reserved);
        self.forced_id = Some(id);
        true
    }

    #[cfg(feature = "plugins")]
    pub(crate) const fn abandon_plugin_id(&mut self) {
        self.forced_id = None;
    }

    fn allocate_id(&self) -> WindowId {
        let reserved = self.plugin_ids.borrow();
        let mut id = self.next_window_id;
        while reserved.contains(&id) {
            id = id.next();
        }
        id
    }

    pub(super) fn split(
        &mut self,
        direction: SplitDirection,
        target_id: WindowId,
        new_doc_id: DocumentId,
        viewport_rows: usize,
        viewport_cols: usize,
    ) -> Option<WindowId> {
        self.split_with_order(
            direction,
            target_id,
            new_doc_id,
            viewport_rows,
            viewport_cols,
            SplitPlacement {
                new_first: false,
                first_ratio: 0.5,
            },
        )
    }

    pub(super) fn split_before_with_ratio(
        &mut self,
        direction: SplitDirection,
        target_id: WindowId,
        new_doc_id: DocumentId,
        viewport_rows: usize,
        viewport_cols: usize,
        first_ratio: f64,
    ) -> Option<WindowId> {
        self.split_with_order(
            direction,
            target_id,
            new_doc_id,
            viewport_rows,
            viewport_cols,
            SplitPlacement {
                new_first: true,
                first_ratio,
            },
        )
    }

    fn split_with_order(
        &mut self,
        direction: SplitDirection,
        target_id: WindowId,
        new_doc_id: DocumentId,
        viewport_rows: usize,
        viewport_cols: usize,
        placement: SplitPlacement,
    ) -> Option<WindowId> {
        if !self.windows.contains_key(&target_id) || !Self::is_leaf(&self.root, target_id) {
            return None;
        }

        let new_id = self.forced_id.take().unwrap_or_else(|| self.allocate_id());
        self.next_window_id = self.next_window_id.max(new_id.next());

        self.windows.insert(
            new_id,
            Window::new(new_doc_id, viewport_rows, viewport_cols),
        );

        self.root = Self::replace_leaf(
            std::mem::replace(&mut self.root, SplitNode::Leaf(WindowId::new(0))),
            target_id,
            direction,
            new_id,
            placement.new_first,
            placement.first_ratio,
        );

        Some(new_id)
    }

    fn is_leaf(node: &SplitNode, target_id: WindowId) -> bool {
        match node {
            SplitNode::Leaf(id) => *id == target_id,
            SplitNode::Split { first, second, .. } => {
                Self::is_leaf(first, target_id) || Self::is_leaf(second, target_id)
            }
        }
    }

    fn replace_leaf(
        node: SplitNode,
        target_id: WindowId,
        direction: SplitDirection,
        new_id: WindowId,
        new_first: bool,
        first_ratio: f64,
    ) -> SplitNode {
        match node {
            SplitNode::Leaf(id) if id == target_id => {
                let (first, second) = if new_first {
                    (SplitNode::Leaf(new_id), SplitNode::Leaf(id))
                } else {
                    (SplitNode::Leaf(id), SplitNode::Leaf(new_id))
                };
                SplitNode::Split {
                    direction,
                    ratio: first_ratio,
                    first: Box::new(first),
                    second: Box::new(second),
                }
            }
            SplitNode::Split {
                direction: d,
                ratio,
                first,
                second,
            } => SplitNode::Split {
                direction: d,
                ratio,
                first: Box::new(Self::replace_leaf(
                    *first,
                    target_id,
                    direction,
                    new_id,
                    new_first,
                    first_ratio,
                )),
                second: Box::new(Self::replace_leaf(
                    *second,
                    target_id,
                    direction,
                    new_id,
                    new_first,
                    first_ratio,
                )),
            },
            other @ SplitNode::Leaf(_) => other,
        }
    }

    /// Closes window `id`; returns `false` when it is the last window.
    ///
    /// # Panics
    /// Panics only if no window remains to take focus, which the early return rules out.
    pub(super) fn window_after_close(&self, id: WindowId) -> Option<WindowId> {
        Self::sibling_first_leaf(&self.root, id)
    }

    pub(super) fn close_window(&mut self, id: WindowId) -> bool {
        if self.windows.len() <= 1 || !self.windows.contains_key(&id) {
            return false;
        }

        let promoted_focus = self.window_after_close(id);

        if let Some(window) = self.windows.remove(&id) {
            self.closing.insert(id, window);
        }
        self.root = Self::remove_leaf(
            std::mem::replace(&mut self.root, SplitNode::Leaf(WindowId::new(0))),
            id,
        );

        if self.focused_window == id {
            self.focused_window =
                promoted_focus.unwrap_or_else(|| *self.windows.keys().next().unwrap());
        }

        true
    }

    // First leaf id of the sibling subtree that takes over target_id's space, if any.
    fn sibling_first_leaf(node: &SplitNode, target_id: WindowId) -> Option<WindowId> {
        match node {
            SplitNode::Split { first, second, .. } => {
                if matches!(&**first, SplitNode::Leaf(id) if *id == target_id) {
                    return Some(Self::first_leaf(second));
                }
                if matches!(&**second, SplitNode::Leaf(id) if *id == target_id) {
                    return Some(Self::first_leaf(first));
                }
                Self::sibling_first_leaf(first, target_id)
                    .or_else(|| Self::sibling_first_leaf(second, target_id))
            }
            SplitNode::Leaf(_) => None,
        }
    }

    fn first_leaf(node: &SplitNode) -> WindowId {
        match node {
            SplitNode::Leaf(id) => *id,
            SplitNode::Split { first, .. } => Self::first_leaf(first),
        }
    }

    fn remove_leaf(node: SplitNode, target_id: WindowId) -> SplitNode {
        match node {
            SplitNode::Split {
                direction,
                ratio,
                first,
                second,
            } => {
                if matches!(&*first, SplitNode::Leaf(id) if *id == target_id) {
                    return *second;
                }
                if matches!(&*second, SplitNode::Leaf(id) if *id == target_id) {
                    return *first;
                }
                SplitNode::Split {
                    direction,
                    ratio,
                    first: Box::new(Self::remove_leaf(*first, target_id)),
                    second: Box::new(Self::remove_leaf(*second, target_id)),
                }
            }
            other @ SplitNode::Leaf(_) => other,
        }
    }

    /// Returns the focused window.
    ///
    /// # Panics
    /// Panics if the focused window id is missing from the window map.
    #[must_use]
    pub(crate) fn focused_window(&self) -> &Window {
        self.windows.get(&self.focused_window).unwrap()
    }

    /// Returns the focused window mutably.
    ///
    /// # Panics
    /// Panics if the focused window id is missing from the window map.
    #[must_use]
    pub(crate) const fn focused_window_id(&self) -> WindowId {
        self.focused_window
    }

    pub(super) fn set_focus(&mut self, id: WindowId) -> bool {
        if self.windows.contains_key(&id) {
            self.previous_window = Some(self.focused_window);
            self.focused_window = id;
            true
        } else {
            false
        }
    }

    pub(super) fn move_window(
        &mut self,
        id: WindowId,
        direction: Direction,
        layouts: &[crate::split::layout::WindowLayout],
    ) -> bool {
        if self.windows.len() <= 1 || !self.windows.contains_key(&id) {
            return false;
        }

        let neighbor_id = crate::split::navigation::navigate_window(id, direction, layouts);

        let desired_cols: std::collections::HashMap<WindowId, usize> =
            layouts.iter().map(|l| (l.window_id, l.cols)).collect();

        let (split_dir, focused_is_first) = match direction {
            Direction::Left => (SplitDirection::Vertical, true),
            Direction::Right => (SplitDirection::Vertical, false),
            Direction::Up => (SplitDirection::Horizontal, true),
            Direction::Down => (SplitDirection::Horizontal, false),
        };

        if let Some(nid) = neighbor_id {
            let insert_is_first = matches!(direction, Direction::Left);
            self.root = Self::remove_leaf(
                std::mem::replace(&mut self.root, SplitNode::Leaf(WindowId::new(0))),
                id,
            );
            self.root = Self::insert_adjacent(
                std::mem::replace(&mut self.root, SplitNode::Leaf(WindowId::new(0))),
                nid,
                SplitDirection::Vertical,
                id,
                insert_is_first,
                0.5,
            );
            Self::rebalance_cols(&mut self.root, &desired_cols);
        } else if Self::is_correctly_positioned(&self.root, id, split_dir, focused_is_first) {
            let w_size =
                layouts
                    .iter()
                    .find(|l| l.window_id == id)
                    .map_or(1, |l| match split_dir {
                        SplitDirection::Vertical => l.cols,
                        SplitDirection::Horizontal => l.rows,
                    });
            let total = match split_dir {
                SplitDirection::Vertical => layouts.iter().map(|l| l.cols).max().unwrap_or(1),
                SplitDirection::Horizontal => layouts.iter().map(|l| l.rows).max().unwrap_or(1),
            };
            let ratio = if focused_is_first {
                (cells_to_f64(w_size) / cells_to_f64(total)).clamp(0.1, 0.9)
            } else {
                (cells_to_f64(total - w_size) / cells_to_f64(total)).clamp(0.1, 0.9)
            };

            self.root = Self::remove_leaf(
                std::mem::replace(&mut self.root, SplitNode::Leaf(WindowId::new(0))),
                id,
            );
            let old_root = std::mem::replace(&mut self.root, SplitNode::Leaf(WindowId::new(0)));
            self.root = if focused_is_first {
                SplitNode::Split {
                    direction: split_dir,
                    ratio,
                    first: Box::new(SplitNode::Leaf(id)),
                    second: Box::new(old_root),
                }
            } else {
                SplitNode::Split {
                    direction: split_dir,
                    ratio,
                    first: Box::new(old_root),
                    second: Box::new(SplitNode::Leaf(id)),
                }
            };
            Self::rebalance_cols(&mut self.root, &desired_cols);
        } else {
            Self::flip_parent_direction(&mut self.root, id, direction);
        }
        true
    }

    fn flip_parent_direction(
        node: &mut SplitNode,
        target_id: WindowId,
        direction: Direction,
    ) -> bool {
        match node {
            SplitNode::Leaf(_) => false,
            SplitNode::Split {
                direction: d,
                first,
                second,
                ..
            } => {
                let in_first = Self::contains_window(first, target_id);
                let in_second = Self::contains_window(second, target_id);

                if !in_first && !in_second {
                    return false;
                }

                let is_first_leaf = matches!(&**first,  SplitNode::Leaf(id) if *id == target_id);
                let is_second_leaf = matches!(&**second, SplitNode::Leaf(id) if *id == target_id);

                if is_first_leaf || is_second_leaf {
                    let (new_dir, should_be_first) = match direction {
                        Direction::Left => (SplitDirection::Vertical, true),
                        Direction::Right => (SplitDirection::Vertical, false),
                        Direction::Up => (SplitDirection::Horizontal, true),
                        Direction::Down => (SplitDirection::Horizontal, false),
                    };
                    *d = new_dir;
                    if should_be_first != is_first_leaf {
                        std::mem::swap(first, second);
                    }
                    return true;
                }

                if in_first {
                    Self::flip_parent_direction(first, target_id, direction)
                } else {
                    Self::flip_parent_direction(second, target_id, direction)
                }
            }
        }
    }

    fn insert_adjacent(
        node: SplitNode,
        target_id: WindowId,
        direction: SplitDirection,
        new_id: WindowId,
        new_is_first: bool,
        ratio: f64,
    ) -> SplitNode {
        match node {
            SplitNode::Leaf(id) if id == target_id => {
                if new_is_first {
                    SplitNode::Split {
                        direction,
                        ratio,
                        first: Box::new(SplitNode::Leaf(new_id)),
                        second: Box::new(SplitNode::Leaf(id)),
                    }
                } else {
                    SplitNode::Split {
                        direction,
                        ratio,
                        first: Box::new(SplitNode::Leaf(id)),
                        second: Box::new(SplitNode::Leaf(new_id)),
                    }
                }
            }
            SplitNode::Split {
                direction: d,
                ratio: r,
                first,
                second,
            } => SplitNode::Split {
                direction: d,
                ratio: r,
                first: Box::new(Self::insert_adjacent(
                    *first,
                    target_id,
                    direction,
                    new_id,
                    new_is_first,
                    ratio,
                )),
                second: Box::new(Self::insert_adjacent(
                    *second,
                    target_id,
                    direction,
                    new_id,
                    new_is_first,
                    ratio,
                )),
            },
            other @ SplitNode::Leaf(_) => other,
        }
    }

    pub(super) fn exchange_windows(&mut self, id1: WindowId, id2: WindowId) -> bool {
        if id1 == id2 || !self.windows.contains_key(&id1) || !self.windows.contains_key(&id2) {
            return false;
        }
        let exchange = |id| {
            if id == id1 {
                id2
            } else if id == id2 {
                id1
            } else {
                id
            }
        };
        Self::map_leaf_ids(&mut self.root, exchange);
        self.focused_window = exchange(self.focused_window);
        self.previous_window = self.previous_window.map(exchange);
        true
    }

    fn map_leaf_ids(node: &mut SplitNode, map: impl Fn(WindowId) -> WindowId + Copy) {
        match node {
            SplitNode::Leaf(id) => *id = map(*id),
            SplitNode::Split { first, second, .. } => {
                Self::map_leaf_ids(first, map);
                Self::map_leaf_ids(second, map);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn focus_previous(&mut self) -> Option<WindowId> {
        let prev = self.previous_window?;
        if self.windows.contains_key(&prev) {
            self.set_focus(prev);
            Some(prev)
        } else {
            self.previous_window = None;
            None
        }
    }

    #[must_use]
    pub(crate) fn windows_for_document(&self, doc_id: DocumentId) -> Vec<WindowId> {
        self.windows
            .iter()
            .filter(|(_, w)| w.document_id == doc_id)
            .map(|(id, _)| *id)
            .collect()
    }

    pub(crate) const fn root(&self) -> &SplitNode {
        &self.root
    }

    pub(crate) fn windows(&self) -> impl Iterator<Item = (&WindowId, &Window)> {
        self.windows.iter()
    }

    pub(crate) const fn previous_window(&self) -> Option<WindowId> {
        self.previous_window
    }

    #[cfg(test)]
    pub(crate) fn set_test_root(&mut self, root: SplitNode) {
        self.root = root;
    }

    #[must_use]
    pub(crate) fn window_count(&self) -> usize {
        self.windows.len()
    }

    #[cfg(any(debug_assertions, test))]
    pub(crate) fn check_invariants(
        &self,
        document_manager: &crate::document::manager::DocumentManager,
        tier: crate::invariants::InvariantTier,
    ) -> Vec<String> {
        use crate::invariants::InvariantTier;

        let mut out = Vec::new();

        let mut leaves = Vec::new();
        Self::collect_leaves(&self.root, &mut leaves);

        for id in &leaves {
            if !self.windows.contains_key(id) {
                out.push(format!("split tree leaf {id} has no matching Window"));
            }
        }
        for id in self.windows.keys() {
            if !leaves.contains(id) {
                out.push(format!(
                    "window {id} exists but is not a leaf in the split tree"
                ));
            }
        }
        if !leaves.contains(&self.focused_window) {
            out.push(format!(
                "focused_window {} is not a live leaf",
                self.focused_window
            ));
        }

        Self::check_ratios(&self.root, &mut out);

        if tier >= InvariantTier::Standard {
            for (id, window) in &self.windows {
                if document_manager.get_document(window.document_id).is_none() {
                    out.push(format!(
                        "window {id} points at document {} which no longer exists",
                        window.document_id
                    ));
                }
            }
        }

        out
    }

    #[cfg(any(debug_assertions, test))]
    fn collect_leaves(node: &SplitNode, out: &mut Vec<WindowId>) {
        match node {
            SplitNode::Leaf(id) => out.push(*id),
            SplitNode::Split { first, second, .. } => {
                Self::collect_leaves(first, out);
                Self::collect_leaves(second, out);
            }
        }
    }

    #[cfg(any(debug_assertions, test))]
    fn check_ratios(node: &SplitNode, out: &mut Vec<String>) {
        if let SplitNode::Split {
            ratio,
            first,
            second,
            ..
        } = node
        {
            if !(*ratio > 0.0 && *ratio < 1.0) {
                out.push(format!("split ratio {ratio} outside (0.0, 1.0)"));
            }
            Self::check_ratios(first, out);
            Self::check_ratios(second, out);
        }
    }

    #[cfg(test)]
    #[must_use]
    pub(super) fn all_window_ids(&self) -> Vec<WindowId> {
        self.windows.keys().copied().collect()
    }

    #[must_use]
    pub(crate) fn get_window(&self, id: WindowId) -> Option<&Window> {
        self.windows.get(&id)
    }

    pub(crate) fn get_window_mut(&mut self, id: WindowId) -> Option<&mut Window> {
        self.windows.get_mut(&id)
    }

    pub(crate) fn drawable_window(&self, id: WindowId) -> Option<&Window> {
        self.windows.get(&id).or_else(|| self.closing.get(&id))
    }

    pub(crate) fn drawable_window_mut(&mut self, id: WindowId) -> Option<&mut Window> {
        match self.windows.get_mut(&id) {
            Some(window) => Some(window),
            None => self.closing.get_mut(&id),
        }
    }

    pub(crate) fn forget_closed_windows(&mut self) {
        self.closing.clear();
    }

    pub(super) fn set_window_document(
        &mut self,
        id: WindowId,
        doc_id: DocumentId,
        scroll: crate::viewport::ScrollPosition,
    ) -> bool {
        if let Some(w) = self
            .windows
            .get_mut(&id)
            .filter(|w| w.document_id != doc_id)
        {
            w.previous_document_id = Some(w.document_id);
            w.document_id = doc_id;
            w.saved_cursor = None;
            w.viewport.set_scroll_position(scroll);
            true
        } else {
            false
        }
    }

    pub(super) fn resize(
        &mut self,
        id: WindowId,
        direction: SplitDirection,
        delta_cells: f64,
        layouts: &[crate::split::layout::WindowLayout],
    ) -> bool {
        Self::resize_node(&mut self.root, id, direction, delta_cells, layouts)
    }

    fn resize_node(
        node: &mut SplitNode,
        target_id: WindowId,
        direction: SplitDirection,
        delta_cells: f64,
        layouts: &[crate::split::layout::WindowLayout],
    ) -> bool {
        match node {
            SplitNode::Leaf(_) => false,
            SplitNode::Split {
                direction: d,
                ratio,
                first,
                second,
            } => {
                let in_first = Self::contains_window(first, target_id);
                let in_second = Self::contains_window(second, target_id);

                if !in_first && !in_second {
                    return false;
                }

                // Try deeper first so the innermost matching split is adjusted,
                // not the outermost ancestor (which would shift all sibling panes).
                let child_adjusted = if in_first {
                    Self::resize_node(first, target_id, direction, delta_cells, layouts)
                } else {
                    Self::resize_node(second, target_id, direction, delta_cells, layouts)
                };

                if child_adjusted {
                    return true;
                }

                // No deeper match in this direction, so adjust at this level.
                if *d == direction {
                    // Translate the cell delta into a ratio delta via this split's
                    // on-screen span, so a keystroke resizes the same amount at any depth.
                    let mut lo = usize::MAX;
                    let mut hi = 0usize;
                    Self::accumulate_span(first, direction, layouts, &mut lo, &mut hi);
                    Self::accumulate_span(second, direction, layouts, &mut lo, &mut hi);
                    let available = hi.saturating_sub(lo).saturating_sub(1);
                    let delta_ratio = if available > 0 {
                        delta_cells / cells_to_f64(available)
                    } else {
                        0.0
                    };
                    let new_ratio = if in_first {
                        *ratio + delta_ratio
                    } else {
                        *ratio - delta_ratio
                    };
                    *ratio = new_ratio.clamp(0.1, 0.9);
                    true
                } else {
                    false
                }
            }
        }
    }

    // On-screen extent of a subtree along `direction`, accumulated as a bounding
    // box over its leaves' layouts (min start / max end).
    fn accumulate_span(
        node: &SplitNode,
        direction: SplitDirection,
        layouts: &[crate::split::layout::WindowLayout],
        lo: &mut usize,
        hi: &mut usize,
    ) {
        match node {
            SplitNode::Leaf(id) => {
                if let Some(l) = layouts.iter().find(|l| l.window_id == *id) {
                    let (start, end) = match direction {
                        SplitDirection::Horizontal => (l.row, l.row + l.rows),
                        SplitDirection::Vertical => (l.col, l.col + l.cols),
                    };
                    *lo = (*lo).min(start);
                    *hi = (*hi).max(end);
                }
            }
            SplitNode::Split { first, second, .. } => {
                Self::accumulate_span(first, direction, layouts, lo, hi);
                Self::accumulate_span(second, direction, layouts, lo, hi);
            }
        }
    }

    fn is_correctly_positioned(
        node: &SplitNode,
        target_id: WindowId,
        expected_dir: SplitDirection,
        should_be_first: bool,
    ) -> bool {
        match node {
            SplitNode::Leaf(_) => false,
            SplitNode::Split {
                direction,
                first,
                second,
                ..
            } => {
                let is_first_leaf = matches!(&**first,  SplitNode::Leaf(id) if *id == target_id);
                let is_second_leaf = matches!(&**second, SplitNode::Leaf(id) if *id == target_id);
                if is_first_leaf && *direction == expected_dir && should_be_first {
                    return true;
                }
                if is_second_leaf && *direction == expected_dir && !should_be_first {
                    return true;
                }
                Self::is_correctly_positioned(first, target_id, expected_dir, should_be_first)
                    || Self::is_correctly_positioned(
                        second,
                        target_id,
                        expected_dir,
                        should_be_first,
                    )
            }
        }
    }

    fn contains_window(node: &SplitNode, target_id: WindowId) -> bool {
        match node {
            SplitNode::Leaf(id) => *id == target_id,
            SplitNode::Split { first, second, .. } => {
                Self::contains_window(first, target_id) || Self::contains_window(second, target_id)
            }
        }
    }

    fn rebalance_cols(node: &mut SplitNode, desired: &std::collections::HashMap<WindowId, usize>) {
        match node {
            SplitNode::Leaf(_) => {}
            SplitNode::Split {
                direction,
                ratio,
                first,
                second,
                ..
            } => {
                if *direction == SplitDirection::Vertical {
                    let fs = Self::sum_leaf_cols(first, desired);
                    let ss = Self::sum_leaf_cols(second, desired);
                    let total = fs + ss;
                    if total > 0 {
                        *ratio = (cells_to_f64(fs) / cells_to_f64(total)).clamp(0.1, 0.9);
                    }
                }
                Self::rebalance_cols(first, desired);
                Self::rebalance_cols(second, desired);
            }
        }
    }

    fn sum_leaf_cols(
        node: &SplitNode,
        desired: &std::collections::HashMap<WindowId, usize>,
    ) -> usize {
        match node {
            SplitNode::Leaf(id) => *desired.get(id).unwrap_or(&1),
            SplitNode::Split {
                direction,
                first,
                second,
                ..
            } => {
                if *direction == SplitDirection::Vertical {
                    Self::sum_leaf_cols(first, desired) + Self::sum_leaf_cols(second, desired)
                } else {
                    Self::sum_leaf_cols(first, desired)
                }
            }
        }
    }

    pub(super) fn equalize(&mut self, proportional: bool) {
        Self::equalize_node(&mut self.root, proportional);
    }

    fn equalize_node(node: &mut SplitNode, proportional: bool) {
        match node {
            SplitNode::Leaf(_) => {}
            SplitNode::Split {
                ratio,
                first,
                second,
                ..
            } => {
                *ratio = if proportional {
                    let fc = cells_to_f64(Self::count_leaves(first));
                    let sc = cells_to_f64(Self::count_leaves(second));
                    (fc / (fc + sc)).clamp(0.1, 0.9)
                } else {
                    0.5
                };
                Self::equalize_node(first, proportional);
                Self::equalize_node(second, proportional);
            }
        }
    }

    fn count_leaves(node: &SplitNode) -> usize {
        match node {
            SplitNode::Leaf(_) => 1,
            SplitNode::Split { first, second, .. } => {
                Self::count_leaves(first) + Self::count_leaves(second)
            }
        }
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
