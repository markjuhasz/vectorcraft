//! Gutter snapping for the Artboard tool (fork addition, kept in its own file so upstream rebases
//! stay clean; the tool calls it from `snap_move` and `snap_handle`).
//!
//! With the tool's `gutter` option above 0 and Smart Guides on, a moved artboard's side, or a
//! dragged handle, is pulled to sit exactly `gutter` away from the facing side of a neighbouring
//! artboard: one that overlaps it across the other axis. A Distance guide shows the gap. Smart
//! Guides' own snaps come first; the gutter fills in only on an axis they left alone.

use craft_geom::{Point, Rect, Vec2};

use crate::Overlay;

/// The largest gutter the option takes, in points (as other tool distances are capped).
pub(super) const MAX_GUTTER: f64 = 10_000.0;

/// A gap the snap lined up: the facing sides `a` and `b` and the gutter between them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Gap {
    pub a: Point,
    pub b: Point,
}

impl Gap {
    pub(super) fn overlay(self, text: String, color: [u8; 3]) -> Overlay {
        Overlay::Distance { a: self.a, b: self.b, text, color }
    }
}

/// Do the spans `a0..a1` and `b0..b1` overlap (by more than touching)?
fn overlaps(a0: f64, a1: f64, b0: f64, b1: f64) -> bool {
    a0.min(a1) < b0.max(b1) && b0.min(b1) < a0.max(a1)
}

/// The nearest within `tol` of `candidates` (each a shift and its gap) → that shift and gap.
fn nearest(candidates: impl Iterator<Item = (f64, Gap)>, tol: f64) -> Option<(f64, Gap)> {
    candidates.filter(|(d, _)| d.is_finite() && d.abs() <= tol).min_by(|x, y| x.0.abs().total_cmp(&y.0.abs()))
}

/// The shift along x that leaves `moved` `gutter` beside a neighbour of `others`, if one is within `tol`.
fn snap_x(moved: Rect, others: &[Rect], gutter: f64, tol: f64) -> Option<(f64, Gap)> {
    let mid = |o: &Rect| (moved.y0.max(o.y0) + moved.y1.min(o.y1)) / 2.0;
    nearest(
        others.iter().filter(|o| overlaps(moved.y0, moved.y1, o.y0, o.y1)).flat_map(|o| {
            let y = mid(o);
            [
                // To the right of the neighbour.
                (o.x1 + gutter - moved.x0, Gap { a: Point::new(o.x1, y), b: Point::new(o.x1 + gutter, y) }),
                // To its left.
                (o.x0 - gutter - moved.x1, Gap { a: Point::new(o.x0 - gutter, y), b: Point::new(o.x0, y) }),
            ]
        }),
        tol,
    )
}

/// [`snap_x`] across: the shift along y.
fn snap_y(moved: Rect, others: &[Rect], gutter: f64, tol: f64) -> Option<(f64, Gap)> {
    let mid = |o: &Rect| (moved.x0.max(o.x0) + moved.x1.min(o.x1)) / 2.0;
    nearest(
        others.iter().filter(|o| overlaps(moved.x0, moved.x1, o.x0, o.x1)).flat_map(|o| {
            let x = mid(o);
            [
                (o.y1 + gutter - moved.y0, Gap { a: Point::new(x, o.y1), b: Point::new(x, o.y1 + gutter) }),
                (o.y0 - gutter - moved.y1, Gap { a: Point::new(x, o.y0 - gutter), b: Point::new(x, o.y0) }),
            ]
        }),
        tol,
    )
}

/// The adjustment that puts the moved artboard `moved` a gutter away from its neighbours
/// `others`, on the axes `free` allows (x, y), with the gaps it lined up.
pub(super) fn snap_rect(moved: Rect, others: &[Rect], gutter: f64, tol: f64, free: (bool, bool)) -> (Vec2, Vec<Gap>) {
    if !(gutter > 0.0 && gutter.is_finite()) {
        return (Vec2::ZERO, vec![]);
    }
    let mut adj = Vec2::ZERO;
    let mut gaps = vec![];
    if free.0
        && let Some((dx, gap)) = snap_x(moved, others, gutter, tol)
    {
        adj.x = dx;
        gaps.push(gap);
    }
    if free.1
        && let Some((dy, gap)) = snap_y(moved + Vec2::new(adj.x, 0.0), others, gutter, tol)
    {
        adj.y = dy;
        gaps.push(gap);
    }
    (adj, gaps)
}

/// A dragged handle at `p` (a resize): each coordinate the snap left alone (`free`) is pulled to a
/// gutter beside a neighbour of `others` whose span across holds `p`.
pub(super) fn snap_point(p: Point, others: &[Rect], gutter: f64, tol: f64, free: (bool, bool)) -> (Point, Vec<Gap>) {
    // A handle is a rectangle with no size: the same rules apply to each of its sides.
    let r = Rect::new(p.x, p.y, p.x, p.y);
    // A point overlaps nothing by the strict rule, so widen it across by a hair.
    let across = |r: Rect, dx: f64, dy: f64| Rect::new(r.x0 - dx, r.y0 - dy, r.x1 + dx, r.y1 + dy);
    let eps = 1e-6;
    let mut q = p;
    let mut gaps = vec![];
    if gutter > 0.0 && gutter.is_finite() {
        if free.0
            && let Some((dx, gap)) = snap_x(across(r, 0.0, eps), others, gutter, tol)
        {
            q.x += dx;
            gaps.push(gap);
        }
        if free.1
            && let Some((dy, gap)) = snap_y(across(r, eps, 0.0), others, gutter, tol)
        {
            q.y += dy;
            gaps.push(gap);
        }
    }
    (q, gaps)
}

/// The tool's gutter option and the neighbours gathered when a drag starts.
#[derive(Clone, Debug, Default)]
pub(super) struct GutterSnap {
    /// The gutter in points; 0 turns gutter snapping off.
    pub gutter: f64,
    /// The artboards that stay put during this drag.
    others: Vec<Rect>,
    /// Every artboard, for an Alt-drag copy: the original stays where it was.
    all: Vec<Rect>,
}

impl GutterSnap {
    /// Gather the neighbours for a drag of the artboards `moving` (call when the drag starts,
    /// while the document still shows where everything was).
    pub(super) fn begin(&mut self, artboards: impl Iterator<Item = Rect>, moving: &[usize]) {
        self.all = artboards.collect();
        self.others = self.all.iter().enumerate().filter(|(i, _)| !moving.contains(i)).map(|(_, r)| *r).collect();
    }

    pub(super) fn end(&mut self) {
        self.others.clear();
        self.all.clear();
    }

    fn neighbours(&self, copy: bool) -> &[Rect] {
        if copy { &self.all } else { &self.others }
    }

    /// [`snap_rect`] against this drag's neighbours.
    pub(super) fn rect(&self, moved: Rect, copy: bool, tol: f64, free: (bool, bool)) -> (Vec2, Vec<Gap>) {
        snap_rect(moved, self.neighbours(copy), self.gutter, tol, free)
    }

    /// [`snap_point`] against this drag's neighbours.
    pub(super) fn point(&self, p: Point, tol: f64, free: (bool, bool)) -> (Point, Vec<Gap>) {
        snap_point(p, self.neighbours(false), self.gutter, tol, free)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: Rect = Rect::new(0.0, 0.0, 100.0, 100.0);

    #[test]
    fn a_move_near_the_gutter_lands_on_it() {
        // 23 pt to the right of LEFT with a 20 pt gutter and 5 pt pull: lands 20 pt away.
        let moved = Rect::new(123.0, 10.0, 223.0, 90.0);
        let (adj, gaps) = snap_rect(moved, &[LEFT], 20.0, 5.0, (true, true));
        let landed = moved + adj;
        assert!((landed.x0 - LEFT.x1 - 20.0).abs() < 1e-9, "the gap is the gutter");
        assert_eq!(adj.y, 0.0, "nothing is beside it vertically");
        assert_eq!(gaps.len(), 1);
    }

    #[test]
    fn a_move_beyond_the_pull_stays_put() {
        let moved = Rect::new(140.0, 10.0, 240.0, 90.0);
        assert_eq!(snap_rect(moved, &[LEFT], 20.0, 5.0, (true, true)).0, Vec2::ZERO);
    }

    #[test]
    fn an_artboard_that_is_not_alongside_is_no_neighbour() {
        // Right distance across, but entirely below LEFT: no gap to keep.
        let moved = Rect::new(121.0, 300.0, 221.0, 400.0);
        assert_eq!(snap_rect(moved, &[LEFT], 20.0, 5.0, (true, true)).0, Vec2::ZERO);
    }

    #[test]
    fn it_works_above_and_on_the_left_too() {
        let above = Rect::new(10.0, -125.0, 90.0, -18.0);
        let (adj, _) = snap_rect(above, &[LEFT], 20.0, 5.0, (true, true));
        assert!((LEFT.y0 - (above.y1 + adj.y) - 20.0).abs() < 1e-9);
        let left = Rect::new(-118.0, 0.0, -22.0, 50.0);
        let (adj, _) = snap_rect(left, &[LEFT], 20.0, 5.0, (true, true));
        assert!((LEFT.x0 - (left.x1 + adj.x) - 20.0).abs() < 1e-9);
    }

    #[test]
    fn an_axis_already_snapped_is_left_alone() {
        let moved = Rect::new(123.0, 10.0, 223.0, 90.0);
        assert_eq!(snap_rect(moved, &[LEFT], 20.0, 5.0, (false, true)).0, Vec2::ZERO);
    }

    #[test]
    fn no_gutter_means_no_snap() {
        let moved = Rect::new(120.5, 10.0, 220.0, 90.0);
        for g in [0.0, -5.0, f64::NAN] {
            assert_eq!(snap_rect(moved, &[LEFT], g, 5.0, (true, true)).0, Vec2::ZERO);
        }
    }

    #[test]
    fn a_handle_snaps_to_the_gutter_beside_a_neighbour() {
        let (q, gaps) = snap_point(Point::new(118.0, 50.0), &[LEFT], 20.0, 5.0, (true, true));
        assert!((q.x - 120.0).abs() < 1e-9 && q.y == 50.0);
        assert_eq!(gaps.len(), 1);
        // Level with nothing: no pull.
        assert_eq!(snap_point(Point::new(118.0, 500.0), &[LEFT], 20.0, 5.0, (true, true)).0, Point::new(118.0, 500.0));
    }

    #[test]
    fn the_nearest_of_two_neighbours_wins() {
        let right = Rect::new(250.0, 0.0, 350.0, 100.0);
        // Between LEFT and `right`, 22 pt from LEFT's gutter and 2 pt from right's.
        let moved = Rect::new(142.0, 10.0, 232.0, 90.0);
        let (adj, _) = snap_rect(moved, &[LEFT, right], 20.0, 25.0, (true, true));
        assert!(((moved + adj).x1 - (right.x0 - 20.0)).abs() < 1e-9);
    }
}
