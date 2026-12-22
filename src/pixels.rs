//! Pixel buffers and the edits applied to them.

use crate::error::{Result, ViewerError};

/// 256 megapixels, i.e. 1 GiB of BGRA. Enough for 200 MP phone photos.
pub const MAX_PIXELS: u64 = 1 << 28;

/// 32-bit BGRA pixels, tightly packed, top row first.
#[derive(Clone, PartialEq, Eq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
    pub has_alpha: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CropRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// One user edit. Undo removes the last one and recomputes the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Rotate(Turn),
    Crop(CropRect),
    Resize { width: u32, height: u32 },
}

impl Op {
    /// Size of the picture after this edit, or an error if the edit does not fit it.
    pub fn output_size(self, (w, h): (u32, u32)) -> Result<(u32, u32)> {
        match self {
            Op::Rotate(_) => Ok((h, w)),
            Op::Crop(r) => {
                let fits = |start: u32, len: u32, max: u32| {
                    len > 0 && start.checked_add(len).is_some_and(|end| end <= max)
                };
                if fits(r.x, r.width, w) && fits(r.y, r.height, h) {
                    Ok((r.width, r.height))
                } else {
                    Err(ViewerError::InvalidEdit)
                }
            }
            Op::Resize { width, height } => {
                checked_len(width, height).map_err(|_| ViewerError::InvalidEdit)?;
                Ok((width, height))
            }
        }
    }
}

/// Byte length of a BGRA image, rejecting empty and unreasonably large sizes.
pub fn checked_len(width: u32, height: u32) -> Result<usize> {
    match u64::from(width) * u64::from(height) {
        0 => Err(ViewerError::Corrupt),
        count if count > MAX_PIXELS => Err(ViewerError::TooLarge),
        count => usize::try_from(count * 4).map_err(|_| ViewerError::TooLarge),
    }
}

/// Allocates without aborting the program when memory runs out.
pub fn zeroed(len: usize) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    data.try_reserve_exact(len)
        .map_err(|_| ViewerError::OutOfMemory)?;
    data.resize(len, 0);
    Ok(data)
}

impl Pixels {
    pub fn new(width: u32, height: u32, data: Vec<u8>, has_alpha: bool) -> Result<Self> {
        if data.len() != checked_len(width, height)? {
            return Err(ViewerError::Corrupt);
        }
        Ok(Self {
            width,
            height,
            data,
            has_alpha,
        })
    }

    pub fn rotate(self, turn: Turn) -> Result<Self> {
        self.orient(match turn {
            Turn::Right => 6,
            Turn::Left => 8,
        })
    }

    /// Applies an EXIF orientation tag. Unknown values leave the picture as it is.
    pub fn orient(self, tag: u16) -> Result<Self> {
        let (w, h) = (self.width as usize, self.height as usize);
        let last = w * h - 1;
        // For output pixel (x, y): source = start + x * step_x + y * step_y.
        let (swap, start, step_x, step_y) = match tag {
            2 => (false, w - 1, -1, w as isize),
            3 => (false, last, -1, -(w as isize)),
            4 => (false, last + 1 - w, 1, -(w as isize)),
            5 => (true, 0, w as isize, 1),
            6 => (true, last + 1 - w, -(w as isize), 1),
            7 => (true, last, -(w as isize), -1),
            8 => (true, w - 1, w as isize, -1),
            _ => return Ok(self),
        };
        let (out_w, out_h) = if swap { (h, w) } else { (w, h) };
        let mut data = zeroed(self.data.len())?;
        // Square tiles keep both source and destination rows in the CPU cache.
        const TILE: usize = 32;
        for tile_y in (0..out_h).step_by(TILE) {
            for tile_x in (0..out_w).step_by(TILE) {
                let end_x = (tile_x + TILE).min(out_w);
                for y in tile_y..(tile_y + TILE).min(out_h) {
                    let row = start as isize + y as isize * step_y;
                    let out = &mut data[(y * out_w + tile_x) * 4..(y * out_w + end_x) * 4];
                    for (x, pixel) in (tile_x..end_x).zip(out.as_chunks_mut::<4>().0) {
                        let from = (row + x as isize * step_x) as usize * 4;
                        pixel.copy_from_slice(&self.data[from..from + 4]);
                    }
                }
            }
        }
        Self::new(out_w as u32, out_h as u32, data, self.has_alpha)
    }

    pub fn crop(self, rect: CropRect) -> Result<Self> {
        let (w, h) = Op::Crop(rect).output_size((self.width, self.height))?;
        let mut data = zeroed(checked_len(w, h)?)?;
        let stride = self.width as usize * 4;
        let (left, line) = (rect.x as usize * 4, w as usize * 4);
        let rows = self.data.chunks_exact(stride).skip(rect.y as usize);
        for (out, row) in data.chunks_exact_mut(line).zip(rows) {
            out.copy_from_slice(&row[left..left + line]);
        }
        Self::new(w, h, data, self.has_alpha)
    }

    /// Multiplies colour by alpha, as Direct2D and correct scaling need.
    pub fn premultiply(&mut self) {
        if !self.has_alpha {
            return;
        }
        for p in self.data.as_chunks_mut::<4>().0 {
            let a = u32::from(p[3]);
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * a + 127) / 255) as u8;
            }
        }
    }

    pub fn unpremultiply(&mut self) {
        if !self.has_alpha {
            return;
        }
        for p in self.data.as_chunks_mut::<4>().0 {
            let a = u32::from(p[3]);
            if a != 0 && a != 255 {
                for c in &mut p[..3] {
                    *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
    }
}
