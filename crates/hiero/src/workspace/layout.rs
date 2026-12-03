//! Layout tree manipulation and cell geometry.

use super::{Dir, Layout, Pane};
use ratatui::layout::Rect;

/// Put `new` next to the pane `id`. In a split of the same direction it
/// becomes a sibling (taking half of the pane's weight); otherwise the pane
/// is replaced by a two-way split.
pub(super) fn split(l: &mut Layout, id: &str, dir: Dir, new: Pane) -> Option<Pane> {
    match l {
        Layout::Pane(p) if p.id == id => {
            let old = Layout::Pane(p.clone());
            *l = Layout::Split { dir, children: vec![old, Layout::Pane(new)], sizes: vec![1, 1] };
            None
        }
        Layout::Pane(_) => Some(new),
        Layout::Split { dir: d, children, sizes } => {
            if *d == dir && let Some(i) = children.iter().position(|c| matches!(c, Layout::Pane(p) if p.id == id)) {
                sizes.resize(children.len(), 1);
                let w = sizes[i].max(2);
                sizes[i] = w - w / 2;
                sizes.insert(i + 1, w / 2);
                children.insert(i + 1, Layout::Pane(new));
                return None;
            }
            // Hand the pane on until someone takes it (`None` means placed).
            let mut new = new;
            for c in children.iter_mut() {
                new = split(c, id, dir, new)?;
            }
            Some(new)
        }
    }
}

/// No child of a split gets less than this many percent of it.
const MIN_SHARE: u32 = 5;

/// Resize in the deepest split of `dir` above the pane. `None`: the pane is
/// not in `l`; `Some(true)`: a split took care of it (even if it was at its limit).
pub(super) fn resize(l: &mut Layout, id: &str, dir: Dir, delta: i32) -> Option<bool> {
    let Layout::Split { dir: d, children, sizes } = l else {
        return matches!(l, Layout::Pane(p) if p.id == id).then_some(false);
    };
    let i = children.iter().position(|c| c.find(id).is_some())?;
    if resize(&mut children[i], id, dir, delta)? {
        return Some(true);
    }
    if *d != dir {
        return Some(false);
    }
    sizes.resize(children.len(), 1);
    shift_weight(sizes, i, delta);
    Some(true)
}

/// Move `delta` of weight to child `i` from its next sibling (the previous
/// one for the last child); a negative `delta` gives weight back. Weights are
/// first made fine-grained (sum of at least 100) so a step is a few percent.
/// Neither side goes below a small floor (always at least 1).
fn shift_weight(sizes: &mut [u16], i: usize, delta: i32) {
    if sizes.len() < 2 {
        return;
    }
    let donor = if i + 1 < sizes.len() { i + 1 } else { i - 1 };
    let mut w: Vec<i32> = sizes.iter().map(|&s| s.max(1) as i32).collect();
    let mut sum: i32 = w.iter().sum();
    if sum < 100 {
        let k = (100 + sum - 1) / sum;
        w.iter_mut().for_each(|x| *x *= k);
        sum *= k;
    }
    // Stop at MIN_SHARE percent so a pane never shrinks away to no cells.
    let floor = ((sum as u32 * MIN_SHARE).div_ceil(100) as i32).max(1);
    let d = if delta > 0 { delta.min((w[donor] - floor).max(0)) } else { -(-delta).min((w[i] - floor).max(0)) };
    if d == 0 {
        return;
    }
    w[i] += d;
    w[donor] -= d;
    for (s, x) in sizes.iter_mut().zip(w) {
        *s = x.clamp(1, u16::MAX as i32) as u16;
    }
}

pub(super) fn remove_pane(l: &mut Layout, id: &str) -> bool {
    let Layout::Split { children, sizes, .. } = l else { return false };
    sizes.resize(children.len(), 1);
    if let Some(i) = children.iter().position(|c| matches!(c, Layout::Pane(p) if p.id == id)) {
        children.remove(i);
        sizes.remove(i);
        return true;
    }
    children.iter_mut().any(|c| remove_pane(c, id))
}

/// Keep the tree tidy: a split with one child becomes that child, a child
/// split in the parent's own direction is merged into the parent, and
/// `sizes` has one weight per child.
pub(super) fn normalize(l: &mut Layout) {
    let Layout::Split { dir, children, sizes } = l else { return };
    sizes.resize(children.len(), 1);
    for c in children.iter_mut() {
        normalize(c);
    }
    let mut kids = Vec::new();
    let mut weights = Vec::new();
    for (c, w) in std::mem::take(children).into_iter().zip(std::mem::take(sizes)) {
        match c {
            Layout::Split { dir: d, children: cc, sizes: cs } if d == *dir => {
                let total: u32 = cs.iter().map(|&s| s.max(1) as u32).sum();
                for (g, s) in cc.into_iter().zip(cs) {
                    kids.push(g);
                    // The child's weight, shared out by its own proportions.
                    let part = (w.max(1) as u32 * s.max(1) as u32).div_ceil(total);
                    weights.push(part.clamp(1, u16::MAX as u32) as u16);
                }
            }
            c => {
                kids.push(c);
                weights.push(w);
            }
        }
    }
    *children = kids;
    *sizes = weights;
    if children.len() == 1 {
        *l = children.pop().unwrap();
    }
}

/// Cut `total` cells into parts in proportion to `weights`. The parts add
/// up to `total` exactly: part k ends where `total * (weights so far) / sum` says.
fn share(total: u16, weights: &[u16], n: usize) -> Vec<u16> {
    let w: Vec<u64> = (0..n).map(|i| weights.get(i).copied().unwrap_or(1).max(1) as u64).collect();
    let sum: u64 = w.iter().sum();
    let (mut acc, mut prev) = (0u64, 0u64);
    w.iter()
        .map(|x| {
            acc += x;
            let end = total as u64 * acc / sum;
            let len = end - prev;
            prev = end;
            len as u16
        })
        .collect()
}

/// Where each pane goes inside `area`. Every cell is given to exactly one pane.
pub fn rects(layout: &Layout, area: Rect) -> Vec<(String, Rect)> {
    let mut out = Vec::new();
    place(layout, area, &mut out);
    out
}

/// The line between two neighbours of a split, for dragging it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Border {
    /// Child indices from the root to the split.
    pub path: Vec<usize>,
    /// Between child `index` and `index + 1`.
    pub index: usize,
    pub dir: Dir,
    /// Where the split is drawn.
    pub area: Rect,
    /// Where child `index + 1` starts: column (side by side) or row (stacked).
    /// The border is the cell before it and this one.
    pub at: u16,
}

impl Border {
    /// Whether the cell is on the border: the last cell of the first pane or
    /// the first of the next, along the split's whole length.
    pub fn contains(&self, x: u16, y: u16) -> bool {
        let a = self.area;
        if x < a.x || y < a.y || x >= a.x + a.width || y >= a.y + a.height {
            return false;
        }
        let v = if self.dir == Dir::Horizontal { x } else { y };
        v + 1 == self.at || v == self.at
    }
}

/// Every border of the layout inside `area`, outer splits first.
pub fn borders(layout: &Layout, area: Rect) -> Vec<Border> {
    let mut out = Vec::new();
    place_borders(layout, area, &mut Vec::new(), &mut out);
    out
}

fn child_rects(dir: Dir, area: Rect, sizes: &[u16], n: usize) -> Vec<Rect> {
    let horizontal = dir == Dir::Horizontal;
    let total = if horizontal { area.width } else { area.height };
    let mut at = if horizontal { area.x } else { area.y };
    share(total, sizes, n)
        .into_iter()
        .map(|len| {
            let r = if horizontal {
                Rect::new(at, area.y, len, area.height)
            } else {
                Rect::new(area.x, at, area.width, len)
            };
            at += len;
            r
        })
        .collect()
}

fn place_borders(l: &Layout, area: Rect, path: &mut Vec<usize>, out: &mut Vec<Border>) {
    let Layout::Split { dir, children, sizes } = l else { return };
    let rects = child_rects(*dir, area, sizes, children.len());
    for (i, (c, r)) in children.iter().zip(rects).enumerate() {
        if i + 1 < children.len() {
            let at = if *dir == Dir::Horizontal { r.x + r.width } else { r.y + r.height };
            out.push(Border { path: path.clone(), index: i, dir: *dir, area, at });
        }
        path.push(i);
        place_borders(c, r, path, out);
        path.pop();
    }
}

/// The weights of the split at `b` once its border is dragged to `pointer`
/// (a column or row): the two neighbours share their cells anew, the others
/// keep theirs. Each of the two keeps at least 5% of the split. Weights are
/// the cell counts, so what is drawn is what is saved.
pub fn drag_sizes(layout: &Layout, b: &Border, pointer: u16) -> Option<Vec<u16>> {
    let mut l = layout;
    for &i in &b.path {
        let Layout::Split { children, .. } = l else { return None };
        l = children.get(i)?;
    }
    let Layout::Split { children, sizes, .. } = l else { return None };
    let horizontal = b.dir == Dir::Horizontal;
    let (start, total) = if horizontal { (b.area.x, b.area.width) } else { (b.area.y, b.area.height) };
    let mut lens = share(total, sizes, children.len());
    if b.index + 1 >= lens.len() {
        return None;
    }
    let first: u16 = lens[..b.index].iter().sum();
    let pair = lens[b.index] + lens[b.index + 1];
    // The border sits at the start of the next child; at least 5% each side.
    let floor = ((total as u32 * MIN_SHARE).div_ceil(100) as u16).max(1);
    if pair < floor * 2 {
        return None;
    }
    let new = pointer.saturating_sub(start + first).clamp(floor, pair - floor);
    lens[b.index] = new;
    lens[b.index + 1] = pair - new;
    Some(lens)
}

fn place(l: &Layout, area: Rect, out: &mut Vec<(String, Rect)>) {
    match l {
        Layout::Pane(p) => out.push((p.id.clone(), area)),
        Layout::Split { dir, children, sizes } => {
            for (c, r) in children.iter().zip(child_rects(*dir, area, sizes, children.len())) {
                place(c, r, out);
            }
        }
    }
}

/// `l` without pane `id` (a split left with one child gives way to it).
pub fn without_pane(l: &Layout, id: &str) -> Layout {
    let mut l = l.clone();
    if l.panes().len() > 1 {
        remove_pane(&mut l, id);
        normalize(&mut l);
    }
    l
}
