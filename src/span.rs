//! Shared source byte-span and document-space geometry primitives for
//! bidirectional mapping between raw Markdown, layout, index, and excerpts.

use std::ops::Range;

/// Half-open UTF-8 byte range `[start, end)` within a source slice or document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    #[inline]
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    #[inline]
    pub const fn empty() -> Self {
        Self { start: 0, end: 0 }
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.start >= self.end
    }

    #[inline]
    pub const fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    /// Shift a chunk-local span by `base` bytes to obtain a document-level span.
    #[inline]
    pub const fn offset(&self, base: usize) -> Self {
        if self.is_empty() {
            Self::empty()
        } else {
            Self {
                start: self.start.saturating_add(base),
                end: self.end.saturating_add(base),
            }
        }
    }

    /// Merge two non-empty spans into their bounding hull.
    #[inline]
    pub const fn union(&self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return *self;
        }
        let start = if self.start < other.start {
            self.start
        } else {
            other.start
        };
        let end = if self.end > other.end {
            self.end
        } else {
            other.end
        };
        Self { start, end }
    }

    #[inline]
    pub const fn intersects(&self, other: Self) -> bool {
        !self.is_empty() && !other.is_empty() && self.start < other.end && other.start < self.end
    }

    #[inline]
    pub const fn contains_byte(&self, byte: usize) -> bool {
        byte >= self.start && byte < self.end
    }

    #[inline]
    pub const fn as_range(&self) -> Range<usize> {
        self.start..self.end
    }
}

impl From<Range<usize>> for Span {
    #[inline]
    fn from(r: Range<usize>) -> Self {
        Self {
            start: r.start,
            end: r.end,
        }
    }
}

impl From<Span> for Range<usize> {
    #[inline]
    fn from(s: Span) -> Self {
        s.start..s.end
    }
}

/// Axis-aligned rectangle in document-space physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DocRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl DocRect {
    #[inline]
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    #[inline]
    pub fn right(&self) -> f32 {
        self.x + self.w.max(0.0)
    }

    #[inline]
    pub fn bottom(&self) -> f32 {
        self.y + self.h.max(0.0)
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }

    #[inline]
    pub fn intersects(&self, other: Self) -> bool {
        !self.is_empty()
            && !other.is_empty()
            && self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }

    #[inline]
    pub fn union(&self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return *self;
        }
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self.right().max(other.right());
        let y1 = self.bottom().max(other.bottom());
        Self {
            x: x0,
            y: y0,
            w: (x1 - x0).max(0.0),
            h: (y1 - y0).max(0.0),
        }
    }

    #[inline]
    pub fn expand(&self, pad: f32) -> Self {
        Self {
            x: (self.x - pad).max(0.0),
            y: (self.y - pad).max(0.0),
            w: (self.w + pad * 2.0).max(0.0),
            h: (self.h + pad * 2.0).max(0.0),
        }
    }

    #[inline]
    pub fn translate_y(&self, dy: f32) -> Self {
        Self {
            x: self.x,
            y: self.y + dy,
            w: self.w,
            h: self.h,
        }
    }
}
