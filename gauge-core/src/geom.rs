//! Integer rectangles (half-open: `x0..x1`, `y0..y1`).

/// An axis-aligned rectangle covering pixels `x0..x1` × `y0..y1`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

/// The whole panel.
pub const SCREEN: Rect = Rect::new(0, 0, crate::WIDTH as i32, crate::HEIGHT as i32);

impl Rect {
    pub const EMPTY: Rect = Rect::new(0, 0, 0, 0);

    pub const fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self { x0, y0, x1, y1 }
    }

    pub const fn from_xywh(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self::new(x, y, x + w, y + h)
    }

    pub const fn is_empty(&self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    pub const fn width(&self) -> i32 {
        self.x1 - self.x0
    }

    pub const fn height(&self) -> i32 {
        self.y1 - self.y0
    }

    pub fn intersect(&self, o: &Rect) -> Rect {
        let r = Rect::new(
            self.x0.max(o.x0),
            self.y0.max(o.y0),
            self.x1.min(o.x1),
            self.y1.min(o.y1),
        );
        if r.is_empty() { Rect::EMPTY } else { r }
    }

    pub fn intersects(&self, o: &Rect) -> bool {
        !self.intersect(o).is_empty()
    }

    /// Smallest rectangle containing both. Empty rectangles are ignored.
    pub fn union(&self, o: &Rect) -> Rect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        Rect::new(
            self.x0.min(o.x0),
            self.y0.min(o.y0),
            self.x1.max(o.x1),
            self.y1.max(o.y1),
        )
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }

    /// Moved `dx` right and `dy` down.
    pub const fn offset(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x0 + dx, self.y0 + dy, self.x1 + dx, self.y1 + dy)
    }

    /// Grows (or shrinks, for negative `d`) every side by `d`.
    pub fn expand(&self, d: i32) -> Rect {
        Rect::new(self.x0 - d, self.y0 - d, self.x1 + d, self.y1 + d)
    }

    /// Bounding box of a float-coordinate box, rounded outward.
    pub fn bounding(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect::new(
            libm::floorf(x0) as i32,
            libm::floorf(y0) as i32,
            libm::ceilf(x1) as i32,
            libm::ceilf(y1) as i32,
        )
    }
}

/// A changed area made of a few rectangles, merged where they overlap except
/// those added with [`Rects::push`]. For changes spread out enough that one
/// bounding rectangle would cover far more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rects {
    rects: [Rect; Rects::CAP],
    len: usize,
}

impl Rects {
    /// More rectangles than this merge into their bounding rectangle. The
    /// gauge's busiest frame takes 18 (`render::ARC`).
    pub const CAP: usize = 24;

    pub const EMPTY: Rects = Rects { rects: [Rect::EMPTY; Rects::CAP], len: 0 };

    /// Adds `r`, merging it with any rectangle it overlaps.
    pub fn add(&mut self, r: Rect) {
        if r.is_empty() {
            return;
        }
        let mut r = r;
        while let Some(i) = self.as_slice().iter().position(|o| o.intersects(&r)) {
            r = r.union(&self.rects[i]);
            self.len -= 1;
            self.rects[i] = self.rects[self.len];
        }
        if self.len == Self::CAP {
            r = r.union(&self.bounds());
            self.len = 0;
        }
        self.rects[self.len] = r;
        self.len += 1;
    }

    /// Adds `r` as a rectangle of its own, even where it overlaps others; past
    /// capacity everything still merges. For neighbors whose union would cover
    /// far more than both, like arcs of the dial's ring: drawing and sending
    /// their overlap twice costs less. Push after any [`Rects::add`]: a later
    /// `add` that overlaps one would merge the whole overlapping chain.
    pub fn push(&mut self, r: Rect) {
        if r.is_empty() {
            return;
        }
        let mut r = r;
        if self.len == Self::CAP {
            r = r.union(&self.bounds());
            self.len = 0;
        }
        self.rects[self.len] = r;
        self.len += 1;
    }

    pub fn as_slice(&self) -> &[Rect] {
        &self.rects[..self.len]
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The smallest rectangle containing them all.
    pub fn bounds(&self) -> Rect {
        self.as_slice().iter().fold(Rect::EMPTY, |a, b| a.union(b))
    }
}

impl From<Rect> for Rects {
    fn from(r: Rect) -> Self {
        let mut rects = Rects::EMPTY;
        rects.add(r);
        rects
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn union_and_intersect() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(5, 5, 20, 20);
        assert_eq!(a.intersect(&b), Rect::new(5, 5, 10, 10));
        assert_eq!(a.union(&b), Rect::new(0, 0, 20, 20));
        assert_eq!(a.union(&Rect::EMPTY), a);
        assert!(Rect::new(0, 0, 5, 5).intersect(&Rect::new(5, 5, 9, 9)).is_empty());
    }

    #[test]
    fn rects_merge_overlaps_and_overflow() {
        let mut r = Rects::EMPTY;
        r.add(Rect::EMPTY);
        assert!(r.is_empty());
        r.add(Rect::new(0, 0, 10, 10));
        r.add(Rect::new(20, 0, 30, 10));
        assert_eq!(r.as_slice().len(), 2);
        // Bridging the two merges all three.
        r.add(Rect::new(5, 2, 25, 4));
        assert_eq!(r.as_slice(), &[Rect::new(0, 0, 30, 10)]);
        // Past capacity, everything becomes one rectangle.
        let mut r = Rects::EMPTY;
        for i in 0..Rects::CAP as i32 + 1 {
            r.add(Rect::new(i * 10, 0, i * 10 + 5, 5));
        }
        assert_eq!(r.as_slice(), &[Rect::new(0, 0, Rects::CAP as i32 * 10 + 5, 5)]);
    }

    #[test]
    fn rects_push_keeps_overlaps_apart_until_full() {
        let mut r = Rects::EMPTY;
        r.push(Rect::EMPTY);
        assert!(r.is_empty());
        r.push(Rect::new(0, 0, 10, 10));
        r.push(Rect::new(5, 5, 15, 15));
        assert_eq!(r.as_slice(), &[Rect::new(0, 0, 10, 10), Rect::new(5, 5, 15, 15)]);
        // Past capacity, everything becomes one rectangle, as with `add`.
        let mut r = Rects::EMPTY;
        for i in 0..Rects::CAP as i32 + 1 {
            r.push(Rect::new(i * 10, 0, i * 10 + 15, 5));
        }
        assert_eq!(r.as_slice(), &[Rect::new(0, 0, Rects::CAP as i32 * 10 + 15, 5)]);
    }
}
