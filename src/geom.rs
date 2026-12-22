//! View and crop geometry. No Windows types, so all of it is unit tested.

use crate::pixels::CropRect;

pub type Size = (u32, u32);
pub type Point = (f32, f32);

const MAX_ZOOM: f32 = 32.0;
/// Smallest crop side, in image pixels.
const MIN_CROP: f32 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub fn contains(&self, (x, y): Point) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Scale that fits `image` into `area`; never above 1, so small pictures stay sharp.
pub fn fit_scale(image: Size, area: Point) -> f32 {
    let sx = area.0 / image.0.max(1) as f32;
    let sy = area.1 / image.1.max(1) as f32;
    sx.min(sy).clamp(f32::MIN_POSITIVE, 1.0)
}

/// Whole-pixel size of `image` fitted into `bound`, at least 1x1.
pub fn fit_size(image: Size, bound: Size) -> Size {
    let (w, h) = (f64::from(image.0.max(1)), f64::from(image.1.max(1)));
    let scale = (f64::from(bound.0) / w).min(f64::from(bound.1) / h);
    if scale >= 1.0 {
        return image;
    }
    let side = |v: f64, max: u32| ((v * scale).round() as u32).clamp(1, max.max(1));
    (side(w, bound.0), side(h, bound.1))
}

/// Zoom and pan. `scale: None` follows the window size.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct View {
    scale: Option<f32>,
    pan: Point,
}

impl View {
    pub fn is_fit(&self) -> bool {
        self.scale.is_none()
    }

    pub fn scale(&self, image: Size, area: Point) -> f32 {
        self.scale.unwrap_or_else(|| fit_scale(image, area))
    }

    /// Where the picture is drawn inside `area`.
    pub fn image_rect(&self, image: Size, area: Point) -> RectF {
        let scale = self.scale(image, area);
        let (w, h) = (image.0 as f32 * scale, image.1 as f32 * scale);
        RectF {
            x: (area.0 - w) / 2.0 + self.pan.0,
            y: (area.1 - h) / 2.0 + self.pan.1,
            w,
            h,
        }
    }

    /// Multiplies the zoom while keeping the picture point under `cursor` in place.
    pub fn zoom_at(&mut self, factor: f32, cursor: Point, image: Size, area: Point) {
        let target = self.scale(image, area) * factor;
        self.zoom_to(target, cursor, image, area);
    }

    pub fn zoom_to(&mut self, target: f32, cursor: Point, image: Size, area: Point) {
        let old = self.scale(image, area);
        if target <= fit_scale(image, area) {
            *self = Self::default();
            return;
        }
        let new = target.min(MAX_ZOOM);
        let ratio = new / old;
        let centre = (area.0 / 2.0 + self.pan.0, area.1 / 2.0 + self.pan.1);
        self.pan.0 += (cursor.0 - centre.0) * (1.0 - ratio);
        self.pan.1 += (cursor.1 - centre.1) * (1.0 - ratio);
        self.scale = Some(new);
        self.clamp(image, area);
    }

    pub fn pan_by(&mut self, dx: f32, dy: f32, image: Size, area: Point) {
        self.pan.0 += dx;
        self.pan.1 += dy;
        self.clamp(image, area);
    }

    /// Re-limits panning, for example after the window was resized.
    pub fn clamp(&mut self, image: Size, area: Point) {
        let r = self.image_rect(image, area);
        let limit = |size: f32, area: f32| ((size - area) / 2.0).max(0.0);
        let (lx, ly) = (limit(r.w, area.0), limit(r.h, area.1));
        self.pan = (self.pan.0.clamp(-lx, lx), self.pan.1.clamp(-ly, ly));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handle {
    Move,
    N,
    S,
    E,
    W,
    NE,
    NW,
    SE,
    SW,
}

impl Handle {
    /// Horizontal and vertical direction this handle moves: -1, 0 or 1.
    fn dir(self) -> (i8, i8) {
        match self {
            Handle::Move => (0, 0),
            Handle::N => (0, -1),
            Handle::S => (0, 1),
            Handle::E => (1, 0),
            Handle::W => (-1, 0),
            Handle::NE => (1, -1),
            Handle::NW => (-1, -1),
            Handle::SE => (1, 1),
            Handle::SW => (-1, 1),
        }
    }
}

/// Crop selection in image pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CropBox {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl CropBox {
    pub fn full((w, h): Size) -> Self {
        Self {
            x0: 0.0,
            y0: 0.0,
            x1: w as f32,
            y1: h as f32,
        }
    }

    /// Largest centred box with the given width/height ratio.
    pub fn with_aspect(aspect: f32, (w, h): Size) -> Self {
        let (iw, ih) = (w as f32, h as f32);
        let bw = iw.min(ih * aspect);
        let bh = bw / aspect;
        let (x0, y0) = ((iw - bw) / 2.0, (ih - bh) / 2.0);
        Self {
            x0,
            y0,
            x1: x0 + bw,
            y1: y0 + bh,
        }
    }

    /// Finds the handle at `p`, treating `tol` image pixels around the border as grabbable.
    pub fn hit(&self, p: Point, tol: f32) -> Option<Handle> {
        let (x, y) = p;
        if x < self.x0 - tol || x > self.x1 + tol || y < self.y0 - tol || y > self.y1 + tol {
            return None;
        }
        // The nearer border wins, so a tiny selection can still be enlarged.
        let side = |v: f32, lo: f32, hi: f32| {
            let (a, b) = ((v - lo).abs(), (v - hi).abs());
            if a.min(b) > tol {
                0
            } else if a < b {
                -1
            } else {
                1
            }
        };
        Some(
            match (side(x, self.x0, self.x1), side(y, self.y0, self.y1)) {
                (0, 0) => Handle::Move,
                (0, -1) => Handle::N,
                (0, _) => Handle::S,
                (-1, 0) => Handle::W,
                (_, 0) => Handle::E,
                (-1, -1) => Handle::NW,
                (-1, _) => Handle::SW,
                (_, -1) => Handle::NE,
                _ => Handle::SE,
            },
        )
    }

    /// The box after dragging `handle` by (dx, dy) image pixels from this starting box.
    pub fn drag(self, handle: Handle, dx: f32, dy: f32, aspect: Option<f32>, image: Size) -> Self {
        let (iw, ih) = (image.0 as f32, image.1 as f32);
        let (w, h) = (self.x1 - self.x0, self.y1 - self.y0);
        if handle == Handle::Move {
            let x0 = (self.x0 + dx).clamp(0.0, (iw - w).max(0.0));
            let y0 = (self.y0 + dy).clamp(0.0, (ih - h).max(0.0));
            return Self {
                x0,
                y0,
                x1: x0 + w,
                y1: y0 + h,
            };
        }
        let (sx, sy) = handle.dir();
        // Room available on each axis when growing away from the fixed side.
        let room = |dir: i8, lo: f32, hi: f32, max: f32| match dir {
            1 => max - lo,
            -1 => hi,
            _ => {
                let mid = (lo + hi) / 2.0;
                2.0 * mid.min(max - mid)
            }
        };
        let (room_w, room_h) = (
            room(sx, self.x0, self.x1, iw),
            room(sy, self.y0, self.y1, ih),
        );
        let (want_w, want_h) = (w + dx * f32::from(sx), h + dy * f32::from(sy));
        let limit = |v: f32, max: f32| v.max(MIN_CROP).min(max);
        let (new_w, new_h) = match aspect {
            None => (
                if sx == 0 { w } else { limit(want_w, room_w) },
                if sy == 0 { h } else { limit(want_h, room_h) },
            ),
            Some(ratio) => {
                let wanted = match (sx, sy) {
                    (0, _) => want_h * ratio,
                    (_, 0) => want_w,
                    _ => want_w.max(want_h * ratio),
                };
                let min = MIN_CROP.max(MIN_CROP * ratio);
                let bw = wanted.max(min).min(room_w.min(room_h * ratio));
                (bw, bw / ratio)
            }
        };
        let place = |dir: i8, lo: f32, hi: f32, size: f32| match dir {
            1 => (lo, lo + size),
            -1 => (hi - size, hi),
            _ => ((lo + hi - size) / 2.0, (lo + hi + size) / 2.0),
        };
        let (x0, x1) = place(sx, self.x0, self.x1, new_w);
        let (y0, y1) = place(sy, self.y0, self.y1, new_h);
        Self { x0, y0, x1, y1 }
    }

    /// Whole-pixel crop, always at least 1x1 and inside the image.
    pub fn to_rect(self, (w, h): Size) -> CropRect {
        let axis = |lo: f32, hi: f32, max: u32| {
            let start = (lo.round().max(0.0) as u32).min(max.saturating_sub(1));
            let end = (hi.round().max(0.0) as u32).clamp(start + 1, max.max(start + 1));
            (start, end - start)
        };
        let (x, width) = axis(self.x0, self.x1, w);
        let (y, height) = axis(self.y0, self.y1, h);
        CropRect {
            x,
            y,
            width,
            height,
        }
    }
}
