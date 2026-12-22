//! Decoding and scaling through Windows Imaging Component (WIC).
//!
//! Picture files are untrusted input: sizes are checked before anything is allocated.

use std::cell::Cell;
use std::path::Path;

use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::{GUID, HSTRING, Interface};

use crate::error::{Result, ViewerError};
use crate::folder::is_picture;
use crate::geom::{Size, fit_size};
use crate::pixels::{MAX_PIXELS, Op, Pixels, checked_len, zeroed};

/// Largest source accepted for a scaled-down view (streamed, never held in full).
const MAX_SOURCE_PIXELS: u64 = MAX_PIXELS * 4;
/// Largest neighbour loaded in advance.
const MAX_PRELOAD_PIXELS: u64 = 1 << 27;
const EXIF_SRGB: u32 = 1;

/// A picture ready to draw: premultiplied pixels plus the full size they represent.
pub struct Loaded {
    pub pixels: Pixels,
    pub natural: Size,
}

/// Creates the WIC factory, setting up COM once for the calling thread.
pub(crate) fn factory() -> Result<IWICImagingFactory> {
    thread_local!(static READY: Cell<bool> = const { Cell::new(false) });
    if !READY.replace(true) {
        // SAFETY: no pointers involved. An apartment chosen earlier (the window thread) also works,
        // so the result can be ignored; a real failure shows up in CoCreateInstance.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    }
    // SAFETY: plain COM activation with a class id from the Windows metadata.
    Ok(unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)? })
}

/// An opened picture file. Holds the file open until dropped.
pub(crate) struct Source {
    factory: IWICImagingFactory,
    pub(crate) frame: IWICBitmapFrameDecode,
    pub(crate) container: GUID,
    raw_size: Size,
    orientation: u16,
    pub(crate) pages: u32,
}

impl Source {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let factory = factory()?;
        let name = HSTRING::from(path.as_os_str());
        // SAFETY: `name` outlives the call; every interface is owned by a smart pointer.
        unsafe {
            let decoder = factory
                .CreateDecoderFromFilename(
                    &name,
                    None,
                    GENERIC_READ,
                    WICDecodeMetadataCacheOnDemand,
                )
                .map_err(|e| explain(path, e.into()))?;
            let container = decoder.GetContainerFormat()?;
            let pages = decoder.GetFrameCount()?;
            let mut frame = decoder.GetFrame(0)?;
            let mut raw_size = size_of(&frame)?;
            if container == GUID_ContainerFormatIco {
                // Icons hold several sizes; show the largest.
                for index in 1..pages.min(64) {
                    let other = decoder.GetFrame(index)?;
                    let size = size_of(&other)?;
                    if size.0 > raw_size.0 {
                        (frame, raw_size) = (other, size);
                    }
                }
            }
            match u64::from(raw_size.0) * u64::from(raw_size.1) {
                0 => return Err(ViewerError::Corrupt),
                n if n > MAX_SOURCE_PIXELS => return Err(ViewerError::TooLarge),
                _ => {}
            }
            let orientation = orientation_of(&frame, &container);
            Ok(Self {
                factory,
                frame,
                container,
                raw_size,
                orientation,
                pages,
            })
        }
    }

    /// Size after the EXIF orientation is applied.
    pub(crate) fn size(&self) -> Size {
        let (w, h) = self.raw_size;
        if (5..=8).contains(&self.orientation) {
            (h, w)
        } else {
            (w, h)
        }
    }

    /// Decodes to straight sRGB BGRA, optionally scaled down to `target` (oriented size).
    pub(crate) fn decode(&self, target: Option<Size>) -> Result<Pixels> {
        let target = target.map(|(w, h)| {
            if (5..=8).contains(&self.orientation) {
                (h, w)
            } else {
                (w, h)
            }
        });
        let profile = self.foreign_profile();
        let pixels = match self.read(target, profile.as_ref()) {
            // Some embedded profiles are damaged; the picture is still worth showing.
            Err(_) if profile.is_some() => self.read(target, None)?,
            other => other?,
        };
        pixels.orient(self.orientation)
    }

    fn read(&self, target: Option<Size>, profile: Option<&IWICColorContext>) -> Result<Pixels> {
        let scaled = target.filter(|t| *t != self.raw_size);
        let (w, h) = scaled.unwrap_or(self.raw_size);
        checked_len(w, h)?;
        let source: IWICBitmapSource = self.frame.cast()?;
        if self.container == GUID_ContainerFormatJpeg {
            // Scaling first lets the JPEG decoder skip most of the work.
            let source = match scaled {
                Some(size) => scaler(&self.factory, &source, size)?,
                None => source,
            };
            let source = self.to_bgra(&source, profile)?;
            return copy(&source, (w, h), false);
        }
        let source = self.to_bgra(&source, profile)?;
        let Some(size) = scaled else {
            return copy(&source, (w, h), true);
        };
        // Scale premultiplied, otherwise hidden colours bleed into transparent edges.
        let source = convert(&self.factory, &source, &GUID_WICPixelFormat32bppPBGRA)?;
        let mut pixels = copy(&scaler(&self.factory, &source, size)?, size, true)?;
        pixels.unpremultiply();
        Ok(pixels)
    }

    fn to_bgra(
        &self,
        source: &IWICBitmapSource,
        profile: Option<&IWICColorContext>,
    ) -> Result<IWICBitmapSource> {
        let Some(profile) = profile else {
            return convert(&self.factory, source, &GUID_WICPixelFormat32bppBGRA);
        };
        // SAFETY: all interfaces are alive for the duration of the calls.
        unsafe {
            let srgb = self.factory.CreateColorContext()?;
            srgb.InitializeFromExifColorSpace(EXIF_SRGB)?;
            let transform = self.factory.CreateColorTransformer()?;
            transform.Initialize(source, profile, &srgb, &GUID_WICPixelFormat32bppBGRA)?;
            Ok(transform.cast()?)
        }
    }

    /// The embedded colour profile, unless it is missing or already sRGB.
    fn foreign_profile(&self) -> Option<IWICColorContext> {
        // SAFETY: buffers and counts passed below describe live, correctly sized memory.
        unsafe {
            let mut count = 0;
            self.frame.GetColorContexts(&mut [], &mut count).ok()?;
            let count = count.min(8) as usize;
            let mut contexts = Vec::with_capacity(count);
            for _ in 0..count {
                contexts.push(Some(self.factory.CreateColorContext().ok()?));
            }
            if contexts.is_empty() {
                return None;
            }
            let mut actual = 0;
            self.frame
                .GetColorContexts(&mut contexts, &mut actual)
                .ok()?;
            contexts
                .into_iter()
                .flatten()
                .find(|context| match context.GetType() {
                    Ok(kind) if kind == WICColorContextProfile => !is_srgb(context),
                    // 2 is Adobe RGB; every other value means sRGB or "not calibrated".
                    Ok(kind) if kind == WICColorContextExifColorSpace => {
                        context.GetExifColorSpace() == Ok(2)
                    }
                    _ => false,
                })
        }
    }
}

/// Recognises the common sRGB profiles by name, to skip a needless conversion.
fn is_srgb(context: &IWICColorContext) -> bool {
    let mut len = 0;
    // SAFETY: first call only asks for the length; the second gets a buffer of that length.
    let profile = unsafe {
        if context.GetProfileBytes(&mut [], &mut len).is_err() || len > 4 << 20 {
            return false;
        }
        let mut profile = vec![0u8; len as usize];
        if context.GetProfileBytes(&mut profile, &mut len).is_err() {
            return false;
        }
        profile
    };
    let wide: Vec<u8> = "sRGB".encode_utf16().flat_map(u16::to_be_bytes).collect();
    named_srgb(&profile, &wide)
}

/// Looks for the name inside the description only; the header's creator field may say sRGB too.
fn named_srgb(profile: &[u8], wide: &[u8]) -> bool {
    let word = |at: usize| {
        let bytes = profile.get(at..at.checked_add(4)?)?;
        Some(u32::from_be_bytes(bytes.try_into().ok()?) as usize)
    };
    let count = word(128).unwrap_or(0).min(100);
    (0..count).any(|i| {
        let at = 132 + i * 12;
        if profile.get(at..at + 4) != Some(b"desc") {
            return false;
        }
        let (Some(start), Some(len)) = (word(at + 4), word(at + 8)) else {
            return false;
        };
        let Some(text) = start
            .checked_add(len)
            .and_then(|end| profile.get(start..end))
        else {
            return false;
        };
        text.windows(4).any(|w| w == b"sRGB") || text.windows(wide.len()).any(|w| w == wide)
    })
}

/// Says what is really wrong when no decoder accepts a file.
fn explain(path: &Path, error: ViewerError) -> ViewerError {
    if error != ViewerError::Unsupported {
        return error;
    }
    let extension = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    match extension.as_str() {
        "webp" | "heic" | "heif" | "avif" => ViewerError::MissingCodec,
        // Windows always has decoders for the other listed formats.
        _ if is_picture(path) => ViewerError::Corrupt,
        _ => ViewerError::Unsupported,
    }
}

fn size_of(source: &IWICBitmapFrameDecode) -> Result<Size> {
    let (mut w, mut h) = (0, 0);
    // SAFETY: both out-pointers are valid for the call.
    unsafe { source.GetSize(&mut w, &mut h)? };
    Ok((w, h))
}

fn scaler(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    (w, h): Size,
) -> Result<IWICBitmapSource> {
    // SAFETY: interfaces are alive for the duration of the calls.
    unsafe {
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(source, w, h, WICBitmapInterpolationModeFant)?;
        Ok(scaler.cast()?)
    }
}

fn convert(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    format: &GUID,
) -> Result<IWICBitmapSource> {
    // SAFETY: interfaces are alive for the duration of the calls; no palette is needed.
    unsafe {
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            source,
            format,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        Ok(converter.cast()?)
    }
}

fn copy(source: &IWICBitmapSource, (w, h): Size, may_have_alpha: bool) -> Result<Pixels> {
    let mut data = zeroed(checked_len(w, h)?)?;
    // SAFETY: the buffer holds exactly `h` rows of `w * 4` bytes; a null rect means "everything".
    unsafe { source.CopyPixels(std::ptr::null(), w * 4, &mut data)? };
    let has_alpha = may_have_alpha && data.as_chunks::<4>().0.iter().any(|p| p[3] != 255);
    Pixels::new(w, h, data, has_alpha)
}

/// Resizes in-memory straight BGRA pixels with high quality.
pub fn scale(mut pixels: Pixels, (w, h): Size) -> Result<Pixels> {
    if (w, h) == (pixels.width, pixels.height) {
        return Ok(pixels);
    }
    checked_len(w, h)?;
    let factory = factory()?;
    pixels.premultiply();
    let enlarging = w > pixels.width || h > pixels.height;
    let mode = if enlarging {
        WICBitmapInterpolationModeHighQualityCubic
    } else {
        WICBitmapInterpolationModeFant
    };
    let has_alpha = pixels.has_alpha;
    // SAFETY: the bitmap copies the buffer, whose size `Pixels` guarantees.
    let source: IWICBitmapSource = unsafe {
        let bitmap = factory.CreateBitmapFromMemory(
            pixels.width,
            pixels.height,
            &GUID_WICPixelFormat32bppPBGRA,
            pixels.width * 4,
            &pixels.data,
        )?;
        drop(pixels);
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(&bitmap, w, h, mode)?;
        scaler.cast()?
    };
    let mut out = copy(&source, (w, h), has_alpha)?;
    out.unpremultiply();
    Ok(out)
}

fn apply(mut pixels: Pixels, ops: &[Op]) -> Result<Pixels> {
    for op in ops {
        pixels = match *op {
            Op::Rotate(turn) => pixels.rotate(turn)?,
            Op::Crop(rect) => pixels.crop(rect)?,
            Op::Resize { width, height } => scale(pixels, (width, height))?,
        };
    }
    Ok(pixels)
}

/// Full-resolution edited picture, straight alpha.
pub fn load_full(path: &Path, ops: &[Op]) -> Result<Pixels> {
    render_full(&Source::open(path)?, ops)
}

pub(crate) fn render_full(source: &Source, ops: &[Op]) -> Result<Pixels> {
    // Reject bad edits before spending time on decoding.
    ops.iter()
        .try_fold(source.size(), |size, op| op.output_size(size))?;
    apply(source.decode(None)?, ops)
}

/// Whether a picture is small enough to load before anyone asked for it. Reads the header only.
pub fn is_light(path: &Path) -> bool {
    Source::open(path)
        .is_ok_and(|s| u64::from(s.raw_size.0) * u64::from(s.raw_size.1) <= MAX_PRELOAD_PIXELS)
}

/// Edited picture scaled to fit `bound`, premultiplied and ready to draw.
pub fn load_view(path: &Path, ops: &[Op], bound: Size) -> Result<Loaded> {
    let source = Source::open(path)?;
    let natural = ops
        .iter()
        .try_fold(source.size(), |size, op| op.output_size(size))?;
    let target = fit_size(natural, bound);
    let mut pixels = if ops.iter().all(|op| matches!(op, Op::Rotate(_))) {
        let before = if ops.len() % 2 == 1 {
            (target.1, target.0)
        } else {
            target
        };
        apply(source.decode(Some(before))?, ops)?
    } else {
        scale(render_full(&source, ops)?, target)?
    };
    pixels.premultiply();
    Ok(Loaded { pixels, natural })
}

fn orientation_of(frame: &IWICBitmapFrameDecode, container: &GUID) -> u16 {
    // HEIF is deliberately absent: its decoder already returns the picture upright.
    let query = if *container == GUID_ContainerFormatJpeg {
        "/app1/ifd/{ushort=274}"
    } else if *container == GUID_ContainerFormatTiff {
        "/ifd/{ushort=274}"
    } else if *container == GUID_ContainerFormatPng || *container == GUID_ContainerFormatWebp {
        "System.Photo.Orientation"
    } else {
        return 1;
    };
    metadata(frame, query)
        .and_then(|v| u16::try_from(&v).ok())
        .unwrap_or(1)
}

pub(crate) fn metadata(frame: &IWICBitmapFrameDecode, query: &str) -> Option<PROPVARIANT> {
    let mut value = PROPVARIANT::default();
    // SAFETY: `value` is an initialised PROPVARIANT that frees itself on drop.
    unsafe {
        let reader = frame.GetMetadataQueryReader().ok()?;
        reader
            .GetMetadataByName(&HSTRING::from(query), &mut value)
            .ok()?;
    }
    Some(value)
}

/// EXIF orientation of a file, 1 when absent.
pub fn read_orientation(path: &Path) -> u16 {
    Source::open(path).map_or(1, |s| s.orientation)
}

/// Text metadata such as the capture date.
pub fn read_text_tag(path: &Path, query: &str) -> Option<String> {
    let source = Source::open(path).ok()?;
    let value = metadata(&source.frame, query)?;
    let text = value.to_string();
    (!text.is_empty()).then_some(text)
}
