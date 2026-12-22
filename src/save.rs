//! Encoding and safe saving.
//!
//! A picture is first written to a temporary file in the target folder and only then
//! moved into place, so a failure at any point leaves the existing file untouched.

use std::fs::OpenOptions;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{
    ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED, GENERIC_WRITE,
    WIN32_ERROR,
};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Storage::FileSystem::{REPLACE_FILE_FLAGS, ReplaceFileW};
use windows::Win32::System::Com::StructuredStorage::{PROPBAG2, PROPVARIANT};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR};

use crate::codec::{Source, factory, metadata, render_full};
use crate::error::{Result, ViewerError};
use crate::pixels::{Op, Pixels, zeroed};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Jpeg,
    Png,
    Bmp,
    Tiff,
}

impl Format {
    pub const ALL: [Format; 4] = [Format::Jpeg, Format::Png, Format::Bmp, Format::Tiff];

    pub fn extension(self) -> &'static str {
        match self {
            Format::Jpeg => "jpg",
            Format::Png => "png",
            Format::Bmp => "bmp",
            Format::Tiff => "tiff",
        }
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" | "jpe" | "jfif" => Some(Format::Jpeg),
            "png" => Some(Format::Png),
            "bmp" | "dib" => Some(Format::Bmp),
            "tif" | "tiff" => Some(Format::Tiff),
            _ => None,
        }
    }

    fn container(self) -> GUID {
        match self {
            Format::Jpeg => GUID_ContainerFormatJpeg,
            Format::Png => GUID_ContainerFormatPng,
            Format::Bmp => GUID_ContainerFormatBmp,
            Format::Tiff => GUID_ContainerFormatTiff,
        }
    }

    fn keeps_alpha(self) -> bool {
        matches!(self, Format::Png | Format::Tiff)
    }
}

/// How a picture is written.
#[derive(Debug, Clone, Copy)]
pub struct Output {
    pub format: Format,
    /// JPEG quality from 0 to 1.
    pub quality: f32,
    /// Whether capture details such as date, camera and location are carried over.
    pub keep_details: bool,
}

/// Applies `ops` to the picture at `src` and stores the result at `dst`.
pub fn save(src: &Path, ops: &[Op], dst: &Path, output: Output) -> Result<()> {
    // Writing through a link changes the file it leads to, not the link.
    let target = dst
        .is_symlink()
        .then(|| dst.canonicalize())
        .transpose()?
        .unwrap_or_else(|| dst.to_path_buf());
    let dst = target.as_path();
    let temp = TempFile::create(dst)?;
    {
        let source = Source::open(src)?;
        if source.pages > 1 && same_file(src, dst) {
            return Err(ViewerError::MultiPage);
        }
        let pixels = render_full(&source, ops)?;
        write_file(&pixels, &temp.path, output, Some(&source))?;
        // `source` closes here; the original must not be open while it is replaced.
    }
    temp.commit(dst)
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// Writes pixels without any source file, replacing `dst`.
pub fn encode(pixels: &Pixels, dst: &Path, format: Format, quality: f32) -> Result<()> {
    let temp = TempFile::create(dst)?;
    let output = Output {
        format,
        quality,
        keep_details: false,
    };
    write_file(pixels, &temp.path, output, None)?;
    temp.commit(dst)
}

/// Errors that mean "this file system can not do that", as opposed to "not now".
const REPLACE_UNSUPPORTED: [WIN32_ERROR; 3] = [
    ERROR_INVALID_FUNCTION,
    ERROR_NOT_SUPPORTED,
    ERROR_INVALID_PARAMETER,
];

/// Deletes itself unless committed.
struct TempFile {
    path: PathBuf,
}

impl TempFile {
    fn create(dst: &Path) -> Result<Self> {
        let dir = dst.parent().ok_or(ViewerError::NotFound)?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let path = dir.join(format!(".umt-{}-{stamp:x}.tmp", std::process::id()));
        // `create_new` never follows or reuses something already there.
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok(Self { path })
    }

    fn commit(self, dst: &Path) -> Result<()> {
        OpenOptions::new()
            .write(true)
            .open(&self.path)?
            .sync_all()?;
        if dst.exists() {
            // Keeps the permissions and creation date of the file being replaced.
            let (to, from) = (
                HSTRING::from(dst.as_os_str()),
                HSTRING::from(self.path.as_os_str()),
            );
            // SAFETY: both strings outlive the call.
            let replaced = unsafe {
                ReplaceFileW(
                    &to,
                    &from,
                    PCWSTR::null(),
                    REPLACE_FILE_FLAGS(0),
                    None,
                    None,
                )
            };
            match replaced {
                Ok(()) => return Ok(()),
                // Some network and USB file systems lack ReplaceFile; a rename is atomic too.
                Err(e)
                    if REPLACE_UNSUPPORTED
                        .iter()
                        .any(|c| c.to_hresult() == e.code()) => {}
                // Windows may fail after the old file is already gone; then only the new one is left.
                Err(_) if !dst.exists() => {}
                Err(e) => return Err(e.into()),
            }
        }
        let moved = std::fs::rename(&self.path, dst);
        if moved.is_err() && !dst.exists() {
            // Last copy of the picture: leave it on disk under its temporary name.
            std::mem::forget(self);
        }
        Ok(moved?)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        // After a successful commit the file is already gone.
        let _ = std::fs::remove_file(&self.path);
    }
}

fn write_file(pixels: &Pixels, path: &Path, output: Output, source: Option<&Source>) -> Result<()> {
    let Output {
        format,
        quality,
        keep_details,
    } = output;
    let factory = factory()?;
    let name = HSTRING::from(path.as_os_str());
    // SAFETY: every pointer passed below refers to a live local; interfaces are smart pointers.
    unsafe {
        let stream = factory.CreateStream()?;
        stream.InitializeFromFilename(&name, GENERIC_WRITE.0)?;
        let encoder = factory.CreateEncoder(&format.container(), std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;

        let (mut frame, mut options) = (None, None);
        encoder.CreateNewFrame(&mut frame, &mut options)?;
        let frame = frame.ok_or(ViewerError::System(0))?;
        if let (Format::Jpeg, Some(options)) = (format, &options) {
            let mut key: Vec<u16> = "ImageQuality\0".encode_utf16().collect();
            let property = PROPBAG2 {
                pstrName: PWSTR(key.as_mut_ptr()),
                ..Default::default()
            };
            options.Write(1, &property, &VARIANT::from(quality.clamp(0.01, 1.0)))?;
        }
        frame.Initialize(options.as_ref())?;
        frame.SetSize(pixels.width, pixels.height)?;
        if let Some(source) = source {
            let (mut x, mut y) = (0.0, 0.0);
            if source.frame.GetResolution(&mut x, &mut y).is_ok() && x > 0.0 && y > 0.0 {
                let _ = frame.SetResolution(x, y);
            }
        }

        let alpha = pixels.has_alpha && format.keeps_alpha();
        let wanted = if alpha {
            GUID_WICPixelFormat32bppBGRA
        } else {
            GUID_WICPixelFormat24bppBGR
        };
        let mut actual = wanted;
        frame.SetPixelFormat(&mut actual)?;
        if actual != wanted {
            return Err(ViewerError::Unsupported);
        }
        if let Some(source) = source.filter(|_| keep_details) {
            copy_details(source, &frame, format);
        }
        write_rows(pixels, &frame, alpha)?;
        frame.Commit()?;
        encoder.Commit()?;
    }
    Ok(())
}

fn write_rows(pixels: &Pixels, frame: &IWICBitmapFrameEncode, alpha: bool) -> Result<()> {
    const ROWS: usize = 64;
    let width = pixels.width as usize;
    let bytes = if alpha { 4 } else { 3 };
    // Encoders expect rows padded to four bytes.
    let stride = (width * bytes).next_multiple_of(4);
    let mut buffer = if alpha {
        Vec::new()
    } else {
        zeroed(stride * ROWS)?
    };
    for block in pixels.data.chunks(width * 4 * ROWS) {
        let rows = block.len() / (width * 4);
        let out = if alpha {
            block
        } else {
            for (row, line) in block
                .chunks_exact(width * 4)
                .zip(buffer.chunks_exact_mut(stride))
            {
                for (p, o) in row
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(line.as_chunks_mut::<3>().0)
                {
                    // Transparent areas become white.
                    let a = u32::from(p[3]);
                    for (from, to) in p[..3].iter().zip(o) {
                        *to = ((u32::from(*from) * a + 255 * (255 - a) + 127) / 255) as u8;
                    }
                }
            }
            &buffer[..stride * rows]
        };
        // SAFETY: `out` holds `rows` rows of `stride` bytes.
        unsafe { frame.WritePixels(rows as u32, stride as u32, out)? };
    }
    Ok(())
}

/// Tags worth keeping. A fixed list means the embedded thumbnail, which may still show
/// cropped-out parts, and outdated size fields are never carried over.
const IFD_TAGS: [u16; 7] = [270, 271, 272, 305, 306, 315, 33432];
const EXIF_TAGS: [u16; 41] = [
    33434, 33437, 34850, 34855, 34864, 36864, 36867, 36868, 36880, 36881, 36882, 37377, 37378,
    37379, 37380, 37381, 37382, 37383, 37384, 37385, 37386, 37520, 37521, 37522, 41486, 41487,
    41488, 41495, 41986, 41987, 41988, 41989, 41990, 41991, 41992, 41994, 41996, 42033, 42034,
    42035, 42036,
];

/// Copies capture details. Best effort: a picture without them is still a good picture.
fn copy_details(source: &Source, frame: &IWICBitmapFrameEncode, format: Format) {
    // SAFETY: the writer is only used while `frame` is alive.
    let Ok(writer) = (unsafe { frame.GetMetadataQueryWriter() }) else {
        return;
    };
    let set = |query: &str, value: &PROPVARIANT| {
        // SAFETY: the query string and value outlive the call.
        let _ = unsafe { writer.SetMetadataByName(&HSTRING::from(query), value) };
    };
    let to = match format {
        Format::Jpeg => "/app1/ifd",
        Format::Tiff => "/ifd",
        Format::Png => {
            if let Some(date) = metadata(&source.frame, "System.Photo.DateTaken") {
                set("System.Photo.DateTaken", &date);
            }
            return;
        }
        Format::Bmp => return,
    };
    let from = if source.container == GUID_ContainerFormatJpeg {
        "/app1/ifd"
    } else {
        "/ifd"
    };
    let copy = |group: &str, tag: u16| {
        if let Some(value) = metadata(&source.frame, &format!("{from}{group}/{{ushort={tag}}}")) {
            set(&format!("{to}{group}/{{ushort={tag}}}"), &value);
        }
    };
    IFD_TAGS.iter().for_each(|tag| copy("", *tag));
    EXIF_TAGS.iter().for_each(|tag| copy("/exif", *tag));
    (0..=31).for_each(|tag| copy("/gps", tag));
    // The pixels are already upright and in sRGB.
    set(&format!("{to}/{{ushort=274}}"), &PROPVARIANT::from(1u16));
    set(
        &format!("{to}/exif/{{ushort=40961}}"),
        &PROPVARIANT::from(1u16),
    );
}
