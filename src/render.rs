//! Direct2D drawing. All coordinates are physical pixels.

use std::rc::Rc;

use windows::Win32::Foundation::{COLORREF, D2DERR_RECREATE_TARGET, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::core::{HSTRING, Interface, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::codec::Loaded;
use crate::geom::{Point, RectF};
use crate::pixels::Pixels;
use crate::ui::{Button, Command, Face};

/// Largest picture side sent to the graphics card.
pub const MAX_TEXTURE: u32 = 8192;

const BACKGROUND: D2D1_COLOR_F = rgba(0x16, 0x17, 0x1A, 1.0);
/// The same colour in GDI's BGR order.
pub const BACKGROUND_GDI: COLORREF = COLORREF(0x001A_1716);
const PANEL: D2D1_COLOR_F = rgba(0x25, 0x27, 0x2C, 0.94);
const HOVER: D2D1_COLOR_F = rgba(0xFF, 0xFF, 0xFF, 0.14);
const ACTIVE: D2D1_COLOR_F = rgba(0x3B, 0x9D, 0xF2, 1.0);
const TEXT: D2D1_COLOR_F = rgba(0xF2, 0xF3, 0xF5, 1.0);
const SHADE: D2D1_COLOR_F = rgba(0, 0, 0, 0.6);

const fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

/// Everything visible in one frame.
pub struct Scene<'a> {
    pub picture: Option<(&'a Rc<Loaded>, RectF)>,
    /// Crop selection in window pixels and its size label.
    pub crop: Option<(RectF, String)>,
    pub buttons: &'a [Button],
    /// Whether `buttons` ends with the two edge arrows.
    pub arrows: bool,
    pub hover: Option<Command>,
    pub active: Option<Command>,
    pub message: Option<&'a str>,
    pub status: Option<&'a str>,
}

struct Fonts {
    scale: f32,
    factory: IDWriteFactory,
    icon: IDWriteTextFormat,
    text: IDWriteTextFormat,
    message: IDWriteTextFormat,
}

struct Device {
    target: ID2D1HwndRenderTarget,
    context: Option<ID2D1DeviceContext>,
    brush: ID2D1SolidColorBrush,
    checker: Option<ID2D1BitmapBrush>,
    bitmap: Option<(Rc<Loaded>, ID2D1Bitmap)>,
}

pub struct Renderer {
    window: HWND,
    factory: ID2D1Factory,
    device: Option<Device>,
    fonts: Option<Fonts>,
}

/// Draws an opaque picture without Direct2D. Transparent ones wait for the full renderer.
pub fn first_frame(window: HWND, (width, height): (u32, u32), pixels: &Pixels, rect: RectF) {
    if pixels.has_alpha {
        return;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: pixels.width as i32,
            // Negative: rows run from top to bottom.
            biHeight: -(pixels.height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: `Pixels` guarantees `height` rows of `width * 4` bytes, which is what `info`
    // describes. The device context and brush are released on the same thread.
    unsafe {
        let dc = GetDC(Some(window));
        if dc.is_invalid() {
            return;
        }
        let area = RECT {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };
        let (x, y) = (rect.x.round() as i32, rect.y.round() as i32);
        let (w, h) = (rect.w.round() as i32, rect.h.round() as i32);
        SetStretchBltMode(dc, HALFTONE);
        let _ = SetBrushOrgEx(dc, 0, 0, None);
        StretchDIBits(
            dc,
            x,
            y,
            w,
            h,
            0,
            0,
            pixels.width as i32,
            pixels.height as i32,
            Some(pixels.data.as_ptr().cast()),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
        ExcludeClipRect(dc, x, y, x + w, y + h);
        let brush = CreateSolidBrush(BACKGROUND_GDI);
        FillRect(dc, &area, brush);
        let _ = DeleteObject(brush.into());
        ReleaseDC(Some(window), dc);
        let _ = GdiFlush();
    }
}

impl Renderer {
    /// Cheap: the graphics driver is only loaded by the first `draw`.
    pub fn new(window: HWND) -> Result<Self> {
        // SAFETY: the factory is used on this thread only, as the single-threaded type requires.
        let factory = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        Ok(Self {
            window,
            factory,
            device: None,
            fonts: None,
        })
    }

    fn create_device(&self, (width, height): (u32, u32)) -> Result<Device> {
        let properties = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let window = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: self.window,
            pixelSize: D2D_SIZE_U {
                width: width.max(1),
                height: height.max(1),
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        // SAFETY: both property structs outlive the calls.
        unsafe {
            let target = self.factory.CreateHwndRenderTarget(&properties, &window)?;
            let brush = target.CreateSolidColorBrush(&TEXT, None)?;
            // Available since Windows 8; adds high-quality scaling.
            let context = target.cast().ok();
            Ok(Device {
                target,
                context,
                brush,
                checker: None,
                bitmap: None,
            })
        }
    }

    /// Draws one frame. On a lost graphics device it recovers by drawing again.
    pub fn draw(&mut self, scene: &Scene, size: (u32, u32), scale: f32) -> Result<()> {
        for attempt in 0..2 {
            match self.try_draw(scene, size, scale) {
                Err(e) if attempt == 0 && e.code() == D2DERR_RECREATE_TARGET => self.device = None,
                other => return other,
            }
        }
        Ok(())
    }

    fn try_draw(&mut self, scene: &Scene, size: (u32, u32), scale: f32) -> Result<()> {
        if self.device.is_none() {
            self.device = Some(self.create_device(size)?);
        }
        let needs_text = !scene.buttons.is_empty()
            || scene.message.is_some()
            || scene.status.is_some()
            || scene.crop.is_some();
        // DirectWrite is only loaded once there is text to show, which keeps opening fast.
        if needs_text && self.fonts.as_ref().is_none_or(|f| f.scale != scale) {
            self.fonts = Some(Fonts::new(scale)?);
        }
        let Some(device) = &mut self.device else {
            return Ok(());
        };
        let area = (size.0 as f32, size.1 as f32);
        // SAFETY: drawing calls sit between BeginDraw and EndDraw, on the owning thread.
        unsafe {
            let current = device.target.GetPixelSize();
            if (current.width, current.height) != size {
                device.target.Resize(&D2D_SIZE_U {
                    width: size.0.max(1),
                    height: size.1.max(1),
                })?;
            }
            if let Some((loaded, _)) = scene.picture {
                device.upload(loaded)?;
            } else {
                device.bitmap = None;
            }
            device.target.BeginDraw();
            device.target.Clear(Some(&BACKGROUND));
            if let Some((loaded, rect)) = scene.picture {
                device.picture(loaded, rect);
            }
            if let Some(fonts) = &self.fonts {
                let paint = Paint {
                    device,
                    fonts,
                    area,
                    scale,
                };
                if let Some((rect, label)) = &scene.crop {
                    paint.crop(*rect, label);
                }
                paint.buttons(scene);
                if let Some(message) = scene.message {
                    paint.label(
                        message,
                        &fonts.message,
                        RectF {
                            x: 0.0,
                            y: 0.0,
                            w: area.0,
                            h: area.1,
                        },
                    );
                }
                if let Some(status) = scene.status {
                    paint.pill(status, (area.0 / 2.0, 40.0 * scale));
                }
            }
            device.target.EndDraw(None, None)
        }
    }
}

impl Device {
    /// Sends the picture to the graphics card unless it is already there.
    fn upload(&mut self, loaded: &Rc<Loaded>) -> Result<()> {
        if self
            .bitmap
            .as_ref()
            .is_some_and(|(have, _)| Rc::ptr_eq(have, loaded))
        {
            return Ok(());
        }
        self.bitmap = None;
        let p = &loaded.pixels;
        let bitmap = self.create_bitmap((p.width, p.height), &p.data)?;
        self.bitmap = Some((Rc::clone(loaded), bitmap));
        if p.has_alpha && self.checker.is_none() {
            self.checker = Some(self.create_checker()?);
        }
        Ok(())
    }

    fn create_bitmap(&self, (width, height): (u32, u32), data: &[u8]) -> Result<ID2D1Bitmap> {
        debug_assert_eq!(data.len(), width as usize * height as usize * 4);
        let properties = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let size = D2D_SIZE_U { width, height };
        // SAFETY: `data` holds `height` rows of `width * 4` bytes, checked by `Pixels::new`.
        unsafe {
            self.target
                .CreateBitmap(size, Some(data.as_ptr().cast()), width * 4, &properties)
        }
    }

    /// Checkerboard shown behind transparent pictures.
    fn create_checker(&self) -> Result<ID2D1BitmapBrush> {
        const CELL: u32 = 10;
        let mut data = Vec::with_capacity((CELL * CELL * 16) as usize);
        for y in 0..CELL * 2 {
            for x in 0..CELL * 2 {
                let c = if (x / CELL + y / CELL).is_multiple_of(2) {
                    0x8C
                } else {
                    0x70
                };
                data.extend([c, c, c, 255]);
            }
        }
        let tile = self.create_bitmap((CELL * 2, CELL * 2), &data)?;
        let wrap = D2D1_BITMAP_BRUSH_PROPERTIES {
            extendModeX: D2D1_EXTEND_MODE_WRAP,
            extendModeY: D2D1_EXTEND_MODE_WRAP,
            interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
        };
        // SAFETY: the bitmap was created by the same render target.
        unsafe { self.target.CreateBitmapBrush(&tile, Some(&wrap), None) }
    }

    /// # Safety
    /// Must be called between BeginDraw and EndDraw.
    unsafe fn picture(&self, loaded: &Loaded, rect: RectF) {
        let Some((_, bitmap)) = &self.bitmap else {
            return;
        };
        let zoom = rect.w / loaded.pixels.width as f32;
        // Whole pixels keep an unscaled picture perfectly sharp.
        let (x, y) = (rect.x.round(), rect.y.round());
        let (w, h) = if (zoom - 1.0).abs() < 0.002 {
            (loaded.pixels.width as f32, loaded.pixels.height as f32)
        } else {
            (rect.w, rect.h)
        };
        let dest = D2D_RECT_F {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        };
        // SAFETY: guaranteed by the caller; all resources belong to this target.
        unsafe {
            if let (true, Some(checker)) = (loaded.pixels.has_alpha, &self.checker) {
                self.target.FillRectangle(&dest, checker);
            }
            match &self.context {
                Some(context) => {
                    let mode = if zoom >= 4.0 {
                        D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR
                    } else if zoom < 0.998 {
                        D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC
                    } else {
                        D2D1_INTERPOLATION_MODE_LINEAR
                    };
                    context.DrawBitmap(bitmap, Some(&dest), 1.0, mode, None, None);
                }
                None => {
                    let mode = D2D1_BITMAP_INTERPOLATION_MODE_LINEAR;
                    self.target.DrawBitmap(bitmap, Some(&dest), 1.0, mode, None);
                }
            }
        }
    }
}

impl Fonts {
    fn new(scale: f32) -> Result<Self> {
        // SAFETY: all strings are static or outlive the calls.
        unsafe {
            let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let make = |family: &HSTRING, size: f32| -> Result<IDWriteTextFormat> {
                let format = factory.CreateTextFormat(
                    family,
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size * scale,
                    w!(""),
                )?;
                format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                Ok(format)
            };
            let ui = HSTRING::from("Segoe UI");
            let icon = make(&HSTRING::from("Segoe MDL2 Assets"), 16.0)?;
            let text = make(&ui, 13.0)?;
            text.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let message = make(&ui, 16.0)?;
            Ok(Self {
                scale,
                factory,
                icon,
                text,
                message,
            })
        }
    }
}

struct Paint<'a> {
    device: &'a Device,
    fonts: &'a Fonts,
    area: Point,
    scale: f32,
}

/// Every method must run between BeginDraw and EndDraw; `try_draw` is the only caller.
impl Paint<'_> {
    fn fill(&self, r: RectF, color: &D2D1_COLOR_F, radius: f32) {
        let shape = D2D1_ROUNDED_RECT {
            rect: edges(r),
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: see the impl comment.
        unsafe {
            self.device.brush.SetColor(color);
            self.device
                .target
                .FillRoundedRectangle(&shape, &self.device.brush);
        }
    }

    fn label(&self, text: &str, format: &IDWriteTextFormat, r: RectF) {
        let text: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: see the impl comment; `text` outlives the call.
        unsafe {
            self.device.brush.SetColor(&TEXT);
            self.device.target.DrawText(
                &text,
                format,
                &edges(r),
                &self.device.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    fn text_width(&self, text: &str) -> f32 {
        let text: Vec<u16> = text.encode_utf16().collect();
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: `text` and `metrics` outlive the calls.
        unsafe {
            if let Ok(layout) =
                self.fonts
                    .factory
                    .CreateTextLayout(&text, &self.fonts.text, 4096.0, 64.0)
            {
                let _ = layout.GetMetrics(&mut metrics);
            }
        }
        metrics.width
    }

    /// Small rounded label centred on `at`, kept inside the window.
    fn pill(&self, text: &str, at: Point) {
        let s = self.scale;
        let (w, h) = (self.text_width(text) + 24.0 * s, 28.0 * s);
        let x = (at.0 - w / 2.0).min(self.area.0 - w - 4.0 * s).max(4.0 * s);
        let rect = RectF {
            x,
            y: at.1 - h / 2.0,
            w,
            h,
        };
        self.fill(rect, &PANEL, 6.0 * s);
        self.label(text, &self.fonts.text, rect);
    }

    fn buttons(&self, scene: &Scene) {
        let s = self.scale;
        let bar_len = scene.buttons.len() - if scene.arrows { 2 } else { 0 };
        let (bar, arrows) = scene.buttons.split_at(bar_len);
        if let (Some(first), Some(last)) = (bar.first(), bar.last()) {
            let pad = 4.0 * s;
            let rect = RectF {
                x: first.rect.x - pad,
                y: first.rect.y - pad,
                w: last.rect.x + last.rect.w - first.rect.x + 2.0 * pad,
                h: first.rect.h + 2.0 * pad,
            };
            self.fill(rect, &PANEL, 10.0 * s);
        }
        for arrow in arrows {
            self.fill(arrow.rect, &PANEL, 8.0 * s);
        }
        for button in scene.buttons {
            if scene.active == Some(button.command) {
                self.fill(button.rect, &ACTIVE, 6.0 * s);
            } else if scene.hover == Some(button.command) {
                self.fill(button.rect, &HOVER, 6.0 * s);
            }
            match button.command.face() {
                Face::Text(text) => self.label(text, &self.fonts.text, button.rect),
                Face::Icon(icon) => self.icon(icon, button.rect, false),
                Face::MirroredIcon(icon) => self.icon(icon, button.rect, true),
            }
        }
        let hovered = scene
            .buttons
            .iter()
            .find(|b| Some(b.command) == scene.hover);
        if let Some(button) = hovered.filter(|b| !matches!(b.command, Command::Ratio(_))) {
            let (name, key) = button.command.label();
            let text = if key.is_empty() {
                name.to_owned()
            } else {
                format!("{name}  ({key})")
            };
            let x = button.rect.x + button.rect.w / 2.0;
            self.pill(&text, (x, button.rect.y - 26.0 * s));
        }
    }

    fn icon(&self, icon: char, r: RectF, mirrored: bool) {
        let target = &self.device.target;
        let text = icon.to_string();
        if !mirrored {
            return self.label(&text, &self.fonts.icon, r);
        }
        let flip = Matrix3x2 {
            m11: -1.0,
            m12: 0.0,
            m21: 0.0,
            m22: 1.0,
            m31: 2.0 * r.x + r.w,
            m32: 0.0,
        };
        // SAFETY: see the impl comment; the transform is restored right after.
        unsafe { target.SetTransform(&flip) };
        self.label(&text, &self.fonts.icon, r);
        unsafe { target.SetTransform(&Matrix3x2::identity()) };
    }

    fn crop(&self, r: RectF, label: &str) {
        let (w, h) = self.area;
        let (right, bottom) = (r.x + r.w, r.y + r.h);
        for shade in [
            RectF {
                x: 0.0,
                y: 0.0,
                w,
                h: r.y,
            },
            RectF {
                x: 0.0,
                y: bottom,
                w,
                h: h - bottom,
            },
            RectF {
                x: 0.0,
                y: r.y,
                w: r.x,
                h: r.h,
            },
            RectF {
                x: right,
                y: r.y,
                w: w - right,
                h: r.h,
            },
        ] {
            if shade.w > 0.0 && shade.h > 0.0 {
                self.fill(shade, &SHADE, 0.0);
            }
        }
        let line = |a: Point, b: Point, width: f32| {
            let (a, b) = (Vector2 { x: a.0, y: a.1 }, Vector2 { x: b.0, y: b.1 });
            // SAFETY: see the impl comment.
            unsafe {
                self.device
                    .target
                    .DrawLine(a, b, &self.device.brush, width, None)
            };
        };
        let s = self.scale;
        // SAFETY: see the impl comment.
        unsafe {
            self.device
                .brush
                .SetColor(&D2D1_COLOR_F { a: 0.35, ..TEXT })
        };
        for third in [1.0 / 3.0, 2.0 / 3.0] {
            line((r.x + r.w * third, r.y), (r.x + r.w * third, bottom), s);
            line((r.x, r.y + r.h * third), (right, r.y + r.h * third), s);
        }
        // SAFETY: see the impl comment.
        unsafe {
            self.device.brush.SetColor(&TEXT);
            self.device
                .target
                .DrawRectangle(&edges(r), &self.device.brush, 1.5 * s, None);
        }
        let grip = 10.0 * s;
        let (mid_x, mid_y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        for (x, y) in [
            (r.x, r.y),
            (mid_x, r.y),
            (right, r.y),
            (r.x, mid_y),
            (right, mid_y),
            (r.x, bottom),
            (mid_x, bottom),
            (right, bottom),
        ] {
            self.fill(
                RectF {
                    x: x - grip / 2.0,
                    y: y - grip / 2.0,
                    w: grip,
                    h: grip,
                },
                &TEXT,
                2.0 * s,
            );
        }
        self.pill(label, (mid_x, (r.y - 22.0 * s).max(20.0 * s)));
    }
}

fn edges(r: RectF) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.x,
        top: r.y,
        right: r.x + r.w,
        bottom: r.y + r.h,
    }
}
