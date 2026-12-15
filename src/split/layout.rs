use super::tree::{SplitDirection, SplitNode, SplitTree};
use super::window::WindowId;
use crate::num::f64_to_usize;
#[cfg(feature = "plugins")]
use std::hash::{Hash, Hasher};

pub(crate) const MIN_WINDOW_ROWS: usize = 3;
pub(crate) const MIN_WINDOW_COLS: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WindowLayout {
    pub(crate) window_id: WindowId,
    pub(crate) row: usize,
    pub(crate) col: usize,
    pub(crate) rows: usize,
    pub(crate) cols: usize,
}

impl SplitTree {
    #[must_use]
    pub(crate) fn compute_layout(&self, total_rows: usize, total_cols: usize) -> Vec<WindowLayout> {
        node_layouts(self.root(), total_rows, total_cols)
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn hash_layout<H: Hasher>(&self, state: &mut H) {
        hash_node(self.root(), state);
        for (id, window) in self.windows() {
            id.hash(state);
            window.document_id.get().hash(state);
        }
    }
}

/// Layouts for any split tree, including one being animated.
#[must_use]
pub(crate) fn node_layouts(
    root: &SplitNode,
    total_rows: usize,
    total_cols: usize,
) -> Vec<WindowLayout> {
    let mut layouts = Vec::new();
    compute_node_layout(root, 0, 0, total_rows, total_cols, &mut layouts);
    layouts
}

fn same_tree(a: &SplitNode, b: &SplitNode) -> bool {
    match (a, b) {
        (SplitNode::Leaf(x), SplitNode::Leaf(y)) => x == y,
        (
            SplitNode::Split {
                direction: da,
                ratio: ra,
                first: fa,
                second: sa,
            },
            SplitNode::Split {
                direction: db,
                ratio: rb,
                first: fb,
                second: sb,
            },
        ) => da == db && ra.to_bits() == rb.to_bits() && same_tree(fa, fb) && same_tree(sa, sb),
        _ => false,
    }
}

/// Same windows in the same arrangement; only ratios differ.
fn same_shape(a: &SplitNode, b: &SplitNode) -> bool {
    match (a, b) {
        (SplitNode::Leaf(x), SplitNode::Leaf(y)) => x == y,
        (
            SplitNode::Split {
                direction: da,
                first: fa,
                second: sa,
                ..
            },
            SplitNode::Split {
                direction: db,
                first: fb,
                second: sb,
                ..
            },
        ) => da == db && same_shape(fa, fb) && same_shape(sa, sb),
        _ => false,
    }
}

fn leaves(node: &SplitNode, out: &mut Vec<WindowId>) {
    match node {
        SplitNode::Leaf(id) => out.push(*id),
        SplitNode::Split { first, second, .. } => {
            leaves(first, out);
            leaves(second, out);
        }
    }
}

fn leaf_set(node: &SplitNode) -> Vec<WindowId> {
    let mut out = Vec::new();
    leaves(node, &mut out);
    out
}

fn disjoint(a: &SplitNode, b: &SplitNode) -> bool {
    let b = leaf_set(b);
    leaf_set(a).iter().all(|id| !b.contains(id))
}

fn split(direction: SplitDirection, ratio: f64, first: SplitNode, second: SplitNode) -> SplitNode {
    SplitNode::Split {
        direction,
        ratio,
        first: Box::new(first),
        second: Box::new(second),
    }
}

/// The tree drawn `t` of the way from `from` to `to`, or `None` when the two
/// are not related by a resize, one window opening, or one window closing.
/// An opening window grows from its edge; a closing one shrinks into it,
/// leaving its former area blank since the window no longer exists.
fn interpolate(from: &SplitNode, to: &SplitNode, t: f64) -> Option<SplitNode> {
    use SplitNode::{Leaf, Split};
    let lerp = |a: f64, b: f64| a + (b - a) * t;
    match (from, to) {
        (Leaf(a), Leaf(b)) if a == b => return Some(to.clone()),
        (
            Split {
                direction: df,
                ratio: rf,
                first: ff,
                second: sf,
            },
            Split {
                direction: dt,
                ratio: rt,
                first: ft,
                second: st,
            },
        ) if df == dt => {
            if let (Some(first), Some(second)) = (interpolate(ff, ft, t), interpolate(sf, st, t)) {
                return Some(split(*dt, lerp(*rf, *rt), first, second));
            }
        }
        _ => {}
    }
    // One window opened next to what `from` showed.
    if let Split {
        direction,
        ratio,
        first,
        second,
    } = to
    {
        if disjoint(from, second) {
            if let Some(kept) = interpolate(from, first, t) {
                return Some(split(
                    *direction,
                    lerp(1.0, *ratio),
                    kept,
                    (**second).clone(),
                ));
            }
        }
        if disjoint(from, first) {
            if let Some(kept) = interpolate(from, second, t) {
                return Some(split(
                    *direction,
                    lerp(0.0, *ratio),
                    (**first).clone(),
                    kept,
                ));
            }
        }
    }
    // One window closed; its area shrinks away.
    if let Split {
        direction,
        ratio,
        first,
        second,
    } = from
    {
        if disjoint(second, to) {
            if let Some(kept) = interpolate(first, to, t) {
                return Some(split(
                    *direction,
                    lerp(*ratio, 1.0),
                    kept,
                    (**second).clone(),
                ));
            }
        }
        if disjoint(first, to) {
            if let Some(kept) = interpolate(second, to, t) {
                return Some(split(
                    *direction,
                    lerp(*ratio, 0.0),
                    (**first).clone(),
                    kept,
                ));
            }
        }
    }
    None
}

struct SplitTween {
    from: SplitNode,
    tween: crate::motion::Tween,
}

/// Animates the drawn split layout toward the logical one. The logical tree
/// changes at once; only painting interpolates.
#[derive(Default)]
pub(crate) struct SplitMotion {
    target: Option<SplitNode>,
    /// The tree drawn last frame while an animation ran.
    shown: Option<SplitNode>,
    active: Option<SplitTween>,
    /// Length of the next animation in ms, replacing the setting once.
    next_duration: Option<u64>,
}

impl SplitMotion {
    /// Animate the next layout change over `ms` instead of the setting.
    #[cfg(feature = "plugins")]
    pub(crate) const fn set_next_duration(&mut self, ms: u64) {
        self.next_duration = Some(ms);
    }

    /// The tree to draw this frame, or `None` to draw `target` itself.
    pub(crate) fn frame_root(
        &mut self,
        target: &SplitNode,
        frame: &crate::motion::Frame,
        settings: &crate::motion::MotionSettings,
    ) -> Option<SplitNode> {
        // An override applies to the change it was set for, never a later one.
        let next_duration = self.next_duration.take();
        let changed = self
            .target
            .as_ref()
            .is_none_or(|old| !same_tree(old, target));
        if changed {
            let previous = self.shown.take().or_else(|| self.target.take());
            self.active = previous.and_then(|from| {
                let resize = same_shape(&from, target);
                let ms = next_duration.unwrap_or(if resize {
                    settings.split_duration
                } else {
                    settings.window_duration
                });
                (frame.enabled && ms > 0 && interpolate(&from, target, 0.0).is_some()).then(|| {
                    SplitTween {
                        from,
                        tween: crate::motion::Tween::new(
                            0.0,
                            1.0,
                            frame.now,
                            std::time::Duration::from_millis(ms),
                        ),
                    }
                })
            });
            self.target = Some(target.clone());
        }
        if !frame.enabled {
            self.active = None;
        }
        let shown = self.active.as_ref().and_then(|active| {
            if active.tween.done(frame.now) {
                return None;
            }
            frame.request_frame();
            interpolate(&active.from, target, active.tween.value(frame.now))
        });
        if shown.is_none() {
            self.active = None;
        }
        self.shown.clone_from(&shown);
        shown
    }
}

fn compute_node_layout(
    node: &SplitNode,
    row: usize,
    col: usize,
    rows: usize,
    cols: usize,
    layouts: &mut Vec<WindowLayout>,
) {
    match node {
        SplitNode::Leaf(window_id) => {
            layouts.push(WindowLayout {
                window_id: *window_id,
                row,
                col,
                rows,
                cols,
            });
        }
        SplitNode::Split {
            direction,
            ratio,
            first,
            second,
        } => {
            use super::tree::cells_to_f64;
            match direction {
                SplitDirection::Horizontal => {
                    let available = rows.saturating_sub(1);
                    let first_rows = f64_to_usize((cells_to_f64(available) * ratio).round());
                    let first_rows = if available < 2 * MIN_WINDOW_ROWS {
                        available / 2
                    } else {
                        let lo = MIN_WINDOW_ROWS.min(available / 2);
                        first_rows.clamp(lo, available - lo)
                    };
                    let second_rows = available.saturating_sub(first_rows);

                    compute_node_layout(first, row, col, first_rows, cols, layouts);
                    compute_node_layout(
                        second,
                        row + first_rows + 1,
                        col,
                        second_rows,
                        cols,
                        layouts,
                    );
                }
                SplitDirection::Vertical => {
                    let available = cols.saturating_sub(1);
                    let first_cols = f64_to_usize((cells_to_f64(available) * ratio).round());
                    let first_cols = if available < 2 * MIN_WINDOW_COLS {
                        available / 2
                    } else {
                        let lo = MIN_WINDOW_COLS.min(available / 2);
                        first_cols.clamp(lo, available - lo)
                    };
                    let second_cols = available.saturating_sub(first_cols);

                    compute_node_layout(first, row, col, rows, first_cols, layouts);
                    compute_node_layout(
                        second,
                        row,
                        col + first_cols + 1,
                        rows,
                        second_cols,
                        layouts,
                    );
                }
            }
        }
    }
}

#[cfg(feature = "plugins")]
fn hash_node<H: Hasher>(node: &SplitNode, state: &mut H) {
    match node {
        SplitNode::Leaf(window_id) => window_id.hash(state),
        SplitNode::Split {
            direction,
            ratio,
            first,
            second,
        } => {
            direction.hash(state);
            ratio.to_bits().hash(state);
            hash_node(first, state);
            hash_node(second, state);
        }
    }
}
