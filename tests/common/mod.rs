//! Builds the image fixtures the tests need, so no binary files are committed.
#![allow(dead_code)]
use std::path::{Path, PathBuf};
use umt_image_viewer::pixels::Pixels;
use umt_image_viewer::save::{Format, encode};

pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("umt test ığüşöç {name} {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    pub fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    pub fn names(&self) -> Vec<String> {
        let mut v: Vec<_> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        v.sort();
        v
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn solid(w: u32, h: u32, bgra: [u8; 4]) -> Pixels {
    let data = bgra.repeat((w * h) as usize);
    Pixels::new(w, h, data, bgra[3] != 255).unwrap()
}

/// Left half red, right half blue.
pub fn halves(w: u32, h: u32) -> Pixels {
    let mut data = Vec::new();
    for _ in 0..h {
        for x in 0..w {
            data.extend(if x < w / 2 {
                [0, 0, 255, 255]
            } else {
                [255, 0, 0, 255]
            });
        }
    }
    Pixels::new(w, h, data, false).unwrap()
}

pub fn write(p: &Pixels, path: &Path) {
    encode(p, path, Format::from_path(path).unwrap(), 0.95).unwrap();
}

pub fn pixel(p: &Pixels, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * p.width + x) * 4) as usize;
    p.data[at..at + 4].try_into().unwrap()
}

/// Inserts an APPn segment right after SOI.
fn splice(path: &Path, marker: u8, payload: &[u8]) {
    let jpeg = std::fs::read(path).unwrap();
    assert_eq!(&jpeg[..2], [0xFF, 0xD8]);
    let mut out = vec![0xFF, 0xD8, 0xFF, marker];
    out.extend(u16::try_from(payload.len() + 2).unwrap().to_be_bytes());
    out.extend(payload);
    out.extend(&jpeg[2..]);
    std::fs::write(path, out).unwrap();
}

pub const DATE: &str = "2021:05:04 03:02:01";

/// Adds EXIF with orientation, camera make, original date and an embedded thumbnail.
pub fn add_exif(path: &Path, orientation: u16, thumbnail: &[u8]) {
    let mut t: Vec<u8> = b"II*\0\x08\0\0\0".to_vec();
    let entry = |t: &mut Vec<u8>, tag: u16, kind: u16, count: u32, value: u32| {
        t.extend(tag.to_le_bytes());
        t.extend(kind.to_le_bytes());
        t.extend(count.to_le_bytes());
        t.extend(value.to_le_bytes());
    };
    // IFD0 at 8: 3 entries, 42 bytes -> 50. Make at 50 (8), Exif IFD at 58 (18), date at 76 (20), IFD1 at 96.
    t.extend(3u16.to_le_bytes());
    entry(&mut t, 0x010F, 2, 8, 50);
    entry(&mut t, 0x0112, 3, 1, orientation.into());
    entry(&mut t, 0x8769, 4, 1, 58);
    t.extend(96u32.to_le_bytes());
    t.extend(b"UMTCAM1\0");
    t.extend(1u16.to_le_bytes());
    entry(&mut t, 0x9003, 2, 20, 76);
    t.extend(0u32.to_le_bytes());
    t.extend(DATE.as_bytes());
    t.push(0);
    // IFD1: 3 entries, 42 bytes -> thumbnail at 138.
    t.extend(3u16.to_le_bytes());
    entry(&mut t, 0x0103, 3, 1, 6);
    entry(&mut t, 0x0201, 4, 1, 138);
    entry(&mut t, 0x0202, 4, 1, thumbnail.len() as u32);
    t.extend(0u32.to_le_bytes());
    assert_eq!(t.len(), 138);
    t.extend(thumbnail);
    let mut payload = b"Exif\0\0".to_vec();
    payload.extend(t);
    splice(path, 0xE1, &payload);
}

/// Adds an ICC profile whose red and green primaries are swapped, so red must decode as green.
pub fn add_swapped_profile(path: &Path) {
    let s15 = |v: f64| ((v * 65536.0).round() as i32).to_be_bytes();
    let xyz = |v: [f64; 3]| {
        let mut b = b"XYZ \0\0\0\0".to_vec();
        v.iter().for_each(|c| b.extend(s15(*c)));
        b
    };
    let mut desc = b"desc\0\0\0\0\0\0\0\x05swap\0".to_vec();
    desc.resize(12 + 5 + 4 + 4 + 2 + 1 + 67 + 1, 0);
    let mut curve = b"curv\0\0\0\0\0\0\0\x01".to_vec();
    curve.extend([2, 51, 0, 0]);
    let tags: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"desc", desc),
        (b"cprt", b"text\0\0\0\0none\0\0\0\0".to_vec()),
        (b"wtpt", xyz([0.9642, 1.0, 0.8249])),
        (b"rXYZ", xyz([0.3851, 0.7169, 0.0971])),
        (b"gXYZ", xyz([0.4361, 0.2225, 0.0139])),
        (b"bXYZ", xyz([0.1431, 0.0606, 0.7141])),
        (b"rTRC", curve.clone()),
        (b"gTRC", curve.clone()),
        (b"bTRC", curve),
    ];
    let mut table = (tags.len() as u32).to_be_bytes().to_vec();
    let mut body = Vec::new();
    let base = 128 + 4 + 12 * tags.len();
    for (sig, data) in &tags {
        table.extend(*sig);
        table.extend(((base + body.len()) as u32).to_be_bytes());
        table.extend((data.len() as u32).to_be_bytes());
        body.extend(data);
        while !body.len().is_multiple_of(4) {
            body.push(0);
        }
    }
    let mut icc = vec![0u8; 128];
    icc[..4].copy_from_slice(&((base + body.len()) as u32).to_be_bytes());
    icc[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    icc[12..24].copy_from_slice(b"mntrRGB XYZ ");
    icc[24..36].copy_from_slice(&[0x07, 0xD0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0]);
    icc[36..40].copy_from_slice(b"acsp");
    icc[68..72].copy_from_slice(&s15(0.9642));
    icc[72..76].copy_from_slice(&s15(1.0));
    icc[76..80].copy_from_slice(&s15(0.8249));
    icc.extend(table);
    icc.extend(body);
    let mut payload = b"ICC_PROFILE\0\x01\x01".to_vec();
    payload.extend(icc);
    splice(path, 0xE2, &payload);
}

/// Appends a second page to a little-endian TIFF by chaining a copy of its first directory.
pub fn add_tiff_page(path: &Path) {
    let mut t = std::fs::read(path).unwrap();
    assert_eq!(&t[..4], b"II*\0");
    let word = |t: &[u8], at: usize| u32::from_le_bytes(t[at..at + 4].try_into().unwrap()) as usize;
    let first = word(&t, 4);
    let entries = usize::from(u16::from_le_bytes([t[first], t[first + 1]]));
    let next = first + 2 + entries * 12;
    assert_eq!(word(&t, next), 0);
    if t.len() % 2 == 1 {
        t.push(0);
    }
    let second = t.len();
    let copy = t[first..next + 4].to_vec();
    t.extend(copy);
    t[next..next + 4].copy_from_slice(&(second as u32).to_le_bytes());
    std::fs::write(path, t).unwrap();
}
