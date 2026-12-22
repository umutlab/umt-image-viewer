//! The window: input, state and what is shown.
//!
//! Rule: dialogs, menus and window changes send messages back into `window_proc`. They run as
//! an [`Effect`] after the state borrow has ended, never inside an `App` method.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{
    DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};
use windows::Win32::System::Power::{
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use crate::codec::Loaded;
use crate::error::{Result, ViewerError};
use crate::folder::Folder;
use crate::geom::{CropBox, Handle, Point, RectF, Size, View, fit_size};
use crate::i18n::{describe, t};
use crate::loader::{Event, Loader, Request, WM_EVENT};
use crate::pixels::{Op, Turn};
use crate::render::{BACKGROUND_GDI, MAX_TEXTURE, Renderer, Scene, first_frame};
use crate::save::{Format, Output};
use crate::ui::{Button, CROP_BAR, Command, EMPTY_BAR, INTERVALS, RATIOS, VIEW_BAR, arrows, bar};
use crate::{dialogs, shell};

/// How long opening waits for the picture before showing the window with a loading note.
const FIRST_PICTURE_WAIT: Duration = Duration::from_millis(400);
const TIMER_BAR: usize = 1;
const TIMER_STATUS: usize = 2;
const TIMER_SLIDE: usize = 3;
const BAR_VISIBLE_MS: u32 = 2200;
const STATUS_VISIBLE_MS: u32 = 2500;

/// What to do once the user has decided about unsaved edits.
#[derive(Debug, Clone, PartialEq)]
enum Next {
    Step(isize),
    Jump(bool),
    Open(PathBuf),
    Slideshow,
    Close,
}

/// A picture and its edits at the moment a dialog opened.
struct Edited {
    path: PathBuf,
    ops: Vec<Op>,
}

enum Effect {
    Command(Command),
    AskUnsaved(Next),
    Save(Option<Next>),
    Menu(POINT),
    Fullscreen(bool),
    Error(String),
    Close,
}

struct Shown {
    request: Request,
    loaded: Rc<Loaded>,
}

struct CropMode {
    area: CropBox,
    ratio: u8,
    /// Handle, mouse position and box at the start of the drag.
    drag: Option<(Handle, Point, CropBox)>,
}

struct Slideshow {
    paused: bool,
    /// The timer fired while the next picture was still loading.
    due: bool,
    was_fullscreen: bool,
}

struct App {
    window: HWND,
    renderer: Renderer,
    loader: Loader,
    path: Option<PathBuf>,
    folder: Folder,
    ops: Vec<Op>,
    shown: Option<Shown>,
    error: Option<String>,
    cache: VecDeque<(Request, Rc<Loaded>)>,
    view: View,
    crop: Option<CropMode>,
    pan_from: Option<Point>,
    bar_visible: bool,
    hover: Option<Command>,
    pressed: Option<Command>,
    mouse: Point,
    status: Option<String>,
    saving: bool,
    after_save: Option<Next>,
    slideshow: Option<Slideshow>,
    interval: u8,
    /// Placement to restore; present while in full screen.
    windowed: Option<WINDOWPLACEMENT>,
    /// How many dialogs, menus or window changes are in progress. Their message loops keep
    /// delivering messages, which must not switch pictures behind the user's back.
    busy: u32,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `action` on the state. `None` when there is no state or it is already in use.
fn with_app<R>(action: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|app| app.try_borrow_mut().ok()?.as_mut().map(action))
}

/// Limits DLLs loaded later on to System32, matching the linker flag set in `build.rs`.
pub fn harden() {
    // SAFETY: no pointers involved. Failure keeps the Windows default.
    let _ = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

pub fn run(argument: Option<PathBuf>) {
    // Decoding starts first and continues while the window is being created.
    let loader = Loader::new();
    let path = argument
        .map(|p| std::path::absolute(&p).unwrap_or(p))
        .and_then(resolve);
    // SAFETY: no pointers involved.
    let screen = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    let bound = (screen.0.max(1) as u32, screen.1.max(1) as u32);
    let first = path.clone().map(|path| Request {
        path,
        ops: Vec::new(),
        bound,
    });
    loader.request(first, Vec::new());

    if let Err(error) = start(loader, path) {
        dialogs::message(HWND::default(), &describe(&error), MB_OK | MB_ICONERROR);
    }
}

/// A folder argument opens its first picture.
fn resolve(path: PathBuf) -> Option<PathBuf> {
    if path.is_dir() {
        Folder::first_in(&path)
    } else {
        Some(path)
    }
}

fn start(loader: Loader, path: Option<PathBuf>) -> Result<()> {
    let window = create_window()?;
    let renderer = Renderer::new(window)?;
    loader.attach(window);
    let folder = path.as_ref().map(|p| Folder::single(p)).unwrap_or_default();
    let mut app = App {
        window,
        renderer,
        loader,
        bar_visible: path.is_none(),
        path,
        folder,
        ops: Vec::new(),
        shown: None,
        error: None,
        cache: VecDeque::new(),
        view: View::default(),
        crop: None,
        pan_from: None,
        hover: None,
        pressed: None,
        mouse: (-1.0, -1.0),
        status: None,
        saving: false,
        after_save: None,
        slideshow: None,
        interval: 4,
        windowed: None,
        busy: 0,
    };
    if app.path.is_some()
        && let Some(event) = app.loader.wait(FIRST_PICTURE_WAIT)
    {
        app.on_event(event);
    }
    app.update_title();
    // Fading the window in would only delay the picture.
    set_window_attribute(window, DWMWA_TRANSITIONS_FORCEDISABLED, true);
    // SAFETY: `window` was created above on this thread.
    unsafe {
        let _ = ShowWindow(window, SW_SHOWDEFAULT);
    }
    // Starting Direct2D takes several times longer than decoding a photo, because it loads the
    // graphics driver. Plain GDI shows the first frame; the full renderer then takes over.
    if let (Some(shown), Some(rect)) = (&app.shown, app.picture_rect()) {
        first_frame(window, client_size(window), &shown.loaded.pixels, rect);
    }
    set_window_attribute(window, DWMWA_TRANSITIONS_FORCEDISABLED, false);
    let scan = app.path.clone();
    app.paint();
    APP.with(|slot| *slot.borrow_mut() = Some(app));
    // SAFETY: `window` was created above on this thread.
    unsafe {
        DragAcceptFiles(window, true);
    }
    // The picture is on screen; everything else can happen now.
    if let Some(path) = scan {
        with_app(|app| app.loader.scan_folder(path));
    }
    message_loop();
    APP.with(|slot| slot.borrow_mut().take());
    Ok(())
}

fn message_loop() {
    let mut message = MSG::default();
    // SAFETY: standard message loop over a valid MSG.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

fn create_window() -> Result<HWND> {
    // SAFETY: the class name is static, the procedure matches the required signature, and the
    // work area pointer refers to a live RECT.
    unsafe {
        // Dialogs and the Recycle Bin need a single-threaded apartment on this thread.
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let module: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module,
            hIcon: LoadIconW(Some(module), PCWSTR(std::ptr::without_provenance(1)))
                .unwrap_or_default(),
            hbrBackground: CreateSolidBrush(BACKGROUND_GDI),
            lpszClassName: w!("UMTImageViewer"),
            style: CS_DBLCLKS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(windows::core::Error::from_thread().into());
        }
        let mut work = RECT::default();
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&raw mut work).cast()),
            Default::default(),
        )?;
        let (w, h) = (work.right - work.left, work.bottom - work.top);
        let (width, height) = (w * 4 / 5, h * 17 / 20);
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("UMTImageViewer"),
            &HSTRING::from(shell::APP_NAME),
            WS_OVERLAPPEDWINDOW,
            work.left + (w - width) / 2,
            work.top + (h - height) / 2,
            width,
            height,
            None,
            None,
            Some(module),
            None,
        )?;
        set_window_attribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, true);
        Ok(window)
    }
}

/// These settings are cosmetic, so failure is ignored.
fn set_window_attribute(window: HWND, attribute: DWMWINDOWATTRIBUTE, on: bool) {
    let value = windows::core::BOOL::from(on);
    // SAFETY: both attributes used here take a BOOL, which is 4 bytes.
    let _ = unsafe { DwmSetWindowAttribute(window, attribute, (&raw const value).cast(), 4) };
}

fn client_size(window: HWND) -> Size {
    let mut r = RECT::default();
    // SAFETY: `r` is a valid out-pointer; on failure it stays zero.
    let _ = unsafe { GetClientRect(window, &mut r) };
    (r.right.max(0) as u32, r.bottom.max(0) as u32)
}

fn cursor_in(window: HWND) -> POINT {
    let mut p = POINT::default();
    // SAFETY: `p` is a valid out-pointer.
    unsafe {
        let _ = GetCursorPos(&mut p);
        let _ = ScreenToClient(window, &mut p);
    }
    p
}

fn key_down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: no pointers involved.
    unsafe { GetKeyState(i32::from(key.0)) < 0 }
}

/// Whether the edits change anything; four quarter turns do not.
fn is_dirty(ops: &[Op]) -> bool {
    let mut turns = 0;
    for op in ops {
        match op {
            Op::Rotate(Turn::Right) => turns += 1,
            Op::Rotate(Turn::Left) => turns += 3,
            _ => return true,
        }
    }
    turns % 4 != 0
}

impl App {
    fn invalidate(&self) {
        // SAFETY: the window belongs to this thread.
        let _ = unsafe { InvalidateRect(Some(self.window), None, false) };
    }

    fn area(&self) -> Point {
        let (w, h) = client_size(self.window);
        (w as f32, h as f32)
    }

    fn scale(&self) -> f32 {
        // SAFETY: the window belongs to this thread.
        unsafe { GetDpiForWindow(self.window) }.max(96) as f32 / 96.0
    }

    fn natural(&self) -> Option<Size> {
        self.shown.as_ref().map(|s| s.loaded.natural)
    }

    /// Size of the monitor the window is on; pictures are decoded to fit it.
    fn bound(&self) -> Size {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` is valid and its size field is set.
        unsafe {
            let monitor = MonitorFromWindow(self.window, MONITOR_DEFAULTTONEAREST);
            let _ = GetMonitorInfoW(monitor, &mut info);
        }
        let r = info.rcMonitor;
        (
            (r.right - r.left).max(1) as u32,
            (r.bottom - r.top).max(1) as u32,
        )
    }

    // ---------------------------------------------------------------- loading

    fn show_path(&mut self, path: PathBuf) {
        self.path = Some(path);
        self.ops.clear();
        self.crop = None;
        self.view = View::default();
        self.refresh();
        self.update_title();
        // A cached picture arrives without an event to restart the clock.
        if self.shown.is_some() && self.take_slide_due() {
            self.start_slide_timer();
        }
    }

    /// Whether the picture on screen already contains every edit.
    fn is_up_to_date(&self) -> bool {
        self.shown
            .as_ref()
            .is_some_and(|s| s.request.ops == self.ops)
    }

    /// Requests whatever the current state needs and is not on screen yet.
    fn refresh(&mut self) {
        self.error = None;
        let Some(path) = self.path.clone() else {
            return;
        };
        let bound = self.bound();
        let wanted = Request {
            path,
            ops: self.ops.clone(),
            bound,
        };
        if self.shown.as_ref().is_none_or(|s| s.request != wanted) {
            let cached = self
                .cache
                .iter()
                .find(|(r, _)| *r == wanted)
                .map(|(_, l)| Rc::clone(l));
            if let Some(loaded) = cached {
                self.shown = Some(Shown {
                    request: wanted.clone(),
                    loaded,
                });
            } else if self
                .shown
                .as_ref()
                .is_some_and(|s| s.request.path != wanted.path)
            {
                // Never show the previous photo under the new name.
                self.shown = None;
            }
        }
        let current = self
            .shown
            .as_ref()
            .is_none_or(|s| s.request != wanted)
            .then_some(wanted);
        self.request(current);
        self.invalidate();
    }

    fn request(&mut self, current: Option<Request>) {
        let bound = self.bound();
        let mut keep: Vec<Request> = Vec::new();
        for delta in [1, -1] {
            if let Some(path) = self.folder.peek(delta)
                && Some(path) != self.path.as_deref()
                && keep.iter().all(|r| r.path != path)
            {
                keep.push(Request {
                    path: path.to_path_buf(),
                    ops: Vec::new(),
                    bound,
                });
            }
        }
        self.cache.retain(|(r, _)| keep.contains(r));
        let missing = keep
            .into_iter()
            .filter(|r| self.cache.iter().all(|(c, _)| c != r))
            .collect();
        self.loader.request(current, missing);
    }

    /// After zooming in, fetches more detail than the screen-sized version has.
    fn refine(&mut self) {
        let Some(shown) = &self.shown else { return };
        let natural = shown.loaded.natural;
        let best = fit_size(natural, (MAX_TEXTURE, MAX_TEXTURE));
        let have = shown.loaded.pixels.width;
        let need = self.view.scale(natural, self.area()) * natural.0 as f32;
        if have < best.0 && need > have as f32 * 1.02 {
            let request = Request {
                bound: (MAX_TEXTURE, MAX_TEXTURE),
                ..shown.request.clone()
            };
            self.request(Some(request));
        }
    }

    fn on_event(&mut self, event: Event) -> Option<Effect> {
        match event {
            Event::Loaded(request, result) => self.on_loaded(request, result),
            Event::Folder(folder) => {
                // Ignore a listing that arrives after the user already moved elsewhere.
                if self.is_listing_of_current(&folder) {
                    self.folder = folder;
                    self.update_title();
                    self.request_pending();
                    self.invalidate();
                }
            }
            Event::Saved(path, result) => return self.on_saved(path, result),
        }
        None
    }

    fn is_listing_of_current(&self, folder: &Folder) -> bool {
        let lower = |p: &Path| p.to_string_lossy().to_lowercase();
        matches!((folder.current(), &self.path), (Some(a), Some(b)) if lower(a) == lower(b))
    }

    /// Re-queues the current picture if it is still missing, plus the neighbours.
    fn request_pending(&mut self) {
        let missing = match &self.shown {
            None => self.error.is_none(),
            Some(shown) => shown.request.ops != self.ops,
        };
        let current = self.path.clone().filter(|_| missing).map(|path| Request {
            path,
            ops: self.ops.clone(),
            bound: self.bound(),
        });
        self.request(current);
    }

    fn on_loaded(&mut self, request: Request, result: Result<Loaded>) {
        let is_current = Some(&request.path) == self.path.as_ref() && request.ops == self.ops;
        if !is_current {
            let neighbour = [1, -1]
                .iter()
                .any(|d| self.folder.peek(*d) == Some(request.path.as_path()));
            if let Ok(loaded) = result
                && neighbour
                && request.ops.is_empty()
                && self.cache.iter().all(|(r, _)| *r != request)
            {
                self.cache.push_back((request, Rc::new(loaded)));
            }
            return;
        }
        match result {
            Ok(loaded) => {
                let better = self.shown.as_ref().is_none_or(|s| {
                    s.request.ops != request.ops
                        || s.request.path != request.path
                        || loaded.pixels.width >= s.loaded.pixels.width
                });
                if better {
                    self.shown = Some(Shown {
                        request,
                        loaded: Rc::new(loaded),
                    });
                }
                self.error = None;
            }
            // Without the detailed version the screen-sized one simply stays.
            Err(_) if self.is_up_to_date() => {}
            // A failed edit is taken back, so the picture on screen stays true.
            Err(error) if !self.ops.is_empty() => {
                self.ops.pop();
                self.set_status(describe(&error));
                self.refresh();
            }
            Err(error) => self.error = Some(describe(&error)),
        }
        self.update_title();
        self.invalidate();
        if self.take_slide_due() {
            self.start_slide_timer();
        }
    }

    // ---------------------------------------------------------------- saving

    /// `edited` is what the user saw when they chose to save, not what is current by now.
    fn begin_save(&mut self, edited: Edited, choice: dialogs::SaveChoice, next: Option<Next>) {
        if self.saving {
            return;
        }
        self.saving = true;
        self.after_save = next;
        self.status = Some(t().saving.to_owned());
        self.invalidate();
        self.loader
            .save(edited.path, edited.ops, choice.path, choice.output);
    }

    fn on_saved(&mut self, path: PathBuf, result: Result<()>) -> Option<Effect> {
        self.saving = false;
        let next = self.after_save.take();
        if let Err(error) = result {
            self.status = None;
            self.invalidate();
            return Some(Effect::Error(describe(&error)));
        }
        self.set_status(t().saved.to_owned());
        self.ops.clear();
        // The file on disk changed, so nothing cached for it is valid any more.
        self.cache.clear();
        self.shown = None;
        match next {
            Some(next) => {
                let effect = self.proceed(next);
                // The new file may belong in the list.
                if let Some(path) = self.path.clone() {
                    self.loader.scan_folder(path);
                }
                effect
            }
            None => {
                self.show_path(path.clone());
                self.loader.scan_folder(path);
                None
            }
        }
    }

    // ---------------------------------------------------------------- navigation

    /// For requests from outside, which can arrive while a dialog is open.
    fn leave_unless_busy(&mut self, next: Next) -> Option<Effect> {
        if self.busy > 0 {
            return None;
        }
        self.leave(next)
    }

    /// Starts `next`, asking first when there are unsaved edits.
    fn leave(&mut self, next: Next) -> Option<Effect> {
        if self.saving {
            // Closing or moving on waits until the file is safely written.
            if self.after_save != Some(Next::Close) {
                self.after_save = Some(next);
            }
            return None;
        }
        if is_dirty(&self.ops) {
            return Some(Effect::AskUnsaved(next));
        }
        self.proceed(next)
    }

    fn proceed(&mut self, next: Next) -> Option<Effect> {
        let target = match next {
            Next::Step(delta) => self.folder.step(delta).map(Path::to_path_buf),
            Next::Jump(last) => self.folder.jump(last).map(Path::to_path_buf),
            Next::Open(path) => {
                self.folder = Folder::single(&path);
                self.loader.scan_folder(path.clone());
                Some(path)
            }
            Next::Slideshow => {
                self.ops.clear();
                self.refresh();
                return self.start_slideshow();
            }
            Next::Close => return Some(Effect::Close),
        };
        if let Some(path) = target {
            self.show_path(path);
        }
        None
    }

    fn update_title(&self) {
        let title = match &self.path {
            None => shell::APP_NAME.to_owned(),
            Some(path) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let mark = if is_dirty(&self.ops) { "*" } else { "" };
                let (at, total) = self.folder.position();
                let size = self
                    .natural()
                    .map_or(String::new(), |(w, h)| format!(" · {w}×{h}"));
                format!("{mark}{name} ({at}/{total}){size}")
            }
        };
        // SAFETY: the string outlives the call; WM_SETTEXT goes straight to DefWindowProc.
        let _ = unsafe { SetWindowTextW(self.window, &HSTRING::from(title)) };
    }

    fn set_status(&mut self, text: String) {
        self.status = Some(text);
        self.timer(TIMER_STATUS, STATUS_VISIBLE_MS);
        self.invalidate();
    }

    fn timer(&self, id: usize, ms: u32) {
        // SAFETY: the window belongs to this thread; no callback is used.
        unsafe { SetTimer(Some(self.window), id, ms, None) };
    }

    fn stop_timer(&self, id: usize) {
        // SAFETY: as above; stopping a timer that is not running only returns an error.
        let _ = unsafe { KillTimer(Some(self.window), id) };
    }

    // ---------------------------------------------------------------- slideshow

    fn take_slide_due(&mut self) -> bool {
        self.slideshow
            .as_mut()
            .is_some_and(|s| std::mem::take(&mut s.due))
    }

    fn start_slide_timer(&self) {
        self.timer(TIMER_SLIDE, u32::from(self.interval) * 1000);
    }

    fn start_slideshow(&mut self) -> Option<Effect> {
        self.path.as_ref()?;
        self.crop = None;
        self.view = View::default();
        self.bar_visible = false;
        self.hover = None;
        self.slideshow = Some(Slideshow {
            paused: false,
            due: false,
            was_fullscreen: self.windowed.is_some(),
        });
        self.start_slide_timer();
        // SAFETY: no pointers involved. Keeps the display on until the slideshow ends.
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED)
        };
        Some(Effect::Fullscreen(true))
    }

    fn stop_slideshow(&mut self) -> Option<Effect> {
        let slideshow = self.slideshow.take()?;
        self.stop_timer(TIMER_SLIDE);
        // SAFETY: no pointers involved.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
        (!slideshow.was_fullscreen).then_some(Effect::Fullscreen(false))
    }

    fn on_slide(&mut self) {
        // Unsaved edits, a running save and open dialogs all belong to the current picture.
        if self.busy > 0 || self.saving || is_dirty(&self.ops) {
            return;
        }
        let loading = self.shown.is_none() && self.error.is_none();
        let Some(slideshow) = &mut self.slideshow else {
            return;
        };
        if slideshow.paused {
            return;
        }
        if loading {
            // Give a slow picture its full time once it appears.
            slideshow.due = true;
            self.stop_timer(TIMER_SLIDE);
            return;
        }
        if let Some(path) = self.folder.step(1).map(Path::to_path_buf) {
            self.show_path(path);
        }
    }

    // ---------------------------------------------------------------- editing

    fn push(&mut self, op: Op) {
        let Some(size) = self.natural() else { return };
        // Edits are validated against the picture they apply to, so wait for a pending one.
        if self.saving || !self.is_up_to_date() {
            return;
        }
        if op.output_size(size).is_err() {
            return self.set_status(t().invalid_edit.to_owned());
        }
        self.ops.push(op);
        self.view = View::default();
        self.refresh();
        self.update_title();
    }

    fn undo(&mut self) {
        if !self.saving && self.ops.pop().is_some() {
            self.view = View::default();
            self.refresh();
            self.update_title();
        }
    }

    fn set_ratio(&mut self, index: u8) {
        let Some(size) = self.natural() else { return };
        let Some(crop) = &mut self.crop else { return };
        crop.ratio = index;
        if let Some((_, Some(aspect))) = RATIOS.get(usize::from(index)) {
            crop.area = CropBox::with_aspect(*aspect, size);
        }
        self.invalidate();
    }

    fn apply_crop(&mut self) {
        let (Some(crop), Some(size)) = (self.crop.take(), self.natural()) else {
            return;
        };
        let rect = crop.area.to_rect(size);
        if (rect.width, rect.height) != size {
            self.push(Op::Crop(rect));
        }
        self.invalidate();
    }

    /// Commands that only touch the state. Those needing a dialog come back as an effect.
    fn command(&mut self, command: Command) -> Option<Effect> {
        let has_picture = self.shown.is_some();
        let up_to_date = self.is_up_to_date();
        match command {
            Command::Previous => return self.leave(Next::Step(-1)),
            Command::Next => return self.leave(Next::Step(1)),
            Command::First => return self.leave(Next::Jump(false)),
            Command::Last => return self.leave(Next::Jump(true)),
            Command::RotateLeft => self.push(Op::Rotate(Turn::Left)),
            Command::RotateRight => self.push(Op::Rotate(Turn::Right)),
            Command::Undo => self.undo(),
            Command::Crop if up_to_date && !self.saving && self.slideshow.is_none() => {
                let size = self.natural()?;
                self.view = View::default();
                self.crop = Some(CropMode {
                    area: CropBox::full(size),
                    ratio: 0,
                    drag: None,
                });
                self.hover = None;
                self.invalidate();
            }
            Command::Ratio(index) => self.set_ratio(index),
            Command::Apply => self.apply_crop(),
            Command::Cancel => {
                self.crop = None;
                self.invalidate();
            }
            Command::Slideshow if self.slideshow.is_some() => return self.stop_slideshow(),
            Command::Slideshow if self.path.is_some() => return self.leave(Next::Slideshow),
            Command::Interval(seconds) => {
                self.interval = seconds;
                if self.slideshow.is_some() {
                    self.start_slide_timer();
                }
            }
            Command::Fullscreen => {
                if self.slideshow.is_some() {
                    return self.stop_slideshow();
                }
                return Some(Effect::Fullscreen(self.windowed.is_none()));
            }
            Command::Fit => {
                self.view = View::default();
                self.invalidate();
            }
            Command::ActualSize => {
                let (size, area) = (self.natural()?, self.area());
                self.view
                    .zoom_to(1.0, (area.0 / 2.0, area.1 / 2.0), size, area);
                self.refine();
                self.invalidate();
            }
            Command::ZoomIn | Command::ZoomOut => {
                let area = self.area();
                let factor = if command == Command::ZoomIn {
                    1.25
                } else {
                    0.8
                };
                self.zoom(factor, (area.0 / 2.0, area.1 / 2.0));
            }
            Command::Resize | Command::Convert | Command::SaveCopy | Command::Overwrite
                if !has_picture || self.saving => {}
            Command::Delete if self.path.is_none() || self.saving => {}
            Command::Crop | Command::Slideshow => {}
            Command::SaveCopy => return Some(Effect::Save(None)),
            Command::Menu => return Some(Effect::Menu(cursor_in(self.window))),
            Command::Open
            | Command::Resize
            | Command::Convert
            | Command::Overwrite
            | Command::Delete
            | Command::MakeDefault
            | Command::RemoveDefault => return Some(Effect::Command(command)),
        }
        None
    }

    fn zoom(&mut self, factor: f32, at: Point) {
        let Some(size) = self.natural() else { return };
        if self.crop.is_some() {
            return;
        }
        let area = self.area();
        self.view.zoom_at(factor, at, size, area);
        self.refine();
        self.invalidate();
    }

    // ---------------------------------------------------------------- input

    fn on_key(&mut self, key: VIRTUAL_KEY) -> Option<Effect> {
        let (ctrl, shift) = (key_down(VK_CONTROL), key_down(VK_SHIFT));
        if self.crop.is_some() {
            return self.on_crop_key(key, shift);
        }
        let command = match (key, ctrl, shift) {
            (VK_ESCAPE, ..) => {
                if self.slideshow.is_some() {
                    return self.stop_slideshow();
                }
                return self.windowed.is_some().then_some(Effect::Fullscreen(false));
            }
            (VK_SPACE, ..) => {
                if let Some(slideshow) = &mut self.slideshow {
                    slideshow.paused = !slideshow.paused;
                    if !slideshow.paused {
                        self.start_slide_timer();
                    }
                    return None;
                }
                Command::Next
            }
            (VK_LEFT | VK_PRIOR, ..) => Command::Previous,
            (VK_RIGHT | VK_NEXT, ..) => Command::Next,
            (VK_HOME, ..) => Command::First,
            (VK_END, ..) => Command::Last,
            (VK_F5, ..) => Command::Slideshow,
            (VK_F11, ..) => Command::Fullscreen,
            (VK_DELETE, ..) => Command::Delete,
            (VK_OEM_PLUS | VK_ADD, ..) => Command::ZoomIn,
            (VK_OEM_MINUS | VK_SUBTRACT, ..) => Command::ZoomOut,
            (VK_0 | VK_NUMPAD0, ..) => Command::Fit,
            (VK_1 | VK_NUMPAD1, ..) => Command::ActualSize,
            (VK_O, true, _) => Command::Open,
            (VK_S, true, false) => Command::SaveCopy,
            (VK_S, true, true) => Command::Overwrite,
            (VK_Z, true, _) => Command::Undo,
            (VK_R, false, false) => Command::RotateRight,
            (VK_R, false, true) => Command::RotateLeft,
            (VK_C, false, _) => Command::Crop,
            (VK_E, false, _) => Command::Resize,
            (VK_T, false, _) => Command::Convert,
            _ => return None,
        };
        // Moving on by hand restarts the current slide's time.
        if self.slideshow.is_some() && matches!(command, Command::Previous | Command::Next) {
            self.start_slide_timer();
        }
        self.command(command)
    }

    fn on_crop_key(&mut self, key: VIRTUAL_KEY, shift: bool) -> Option<Effect> {
        let step = if shift { 10.0 } else { 1.0 };
        let (dx, dy) = match key {
            VK_RETURN => return self.command(Command::Apply),
            VK_ESCAPE => return self.command(Command::Cancel),
            VK_LEFT => (-step, 0.0),
            VK_RIGHT => (step, 0.0),
            VK_UP => (0.0, -step),
            VK_DOWN => (0.0, step),
            _ => return None,
        };
        let size = self.natural()?;
        let crop = self.crop.as_mut()?;
        crop.area = crop.area.drag(Handle::Move, dx, dy, None, size);
        self.invalidate();
        None
    }

    fn buttons(&self) -> (Vec<Button>, bool) {
        let (area, scale) = (self.area(), self.scale());
        if self.crop.is_some() {
            return (bar(CROP_BAR, area, scale), false);
        }
        if !self.bar_visible || self.slideshow.is_some() {
            return (Vec::new(), false);
        }
        if self.path.is_none() {
            return (bar(EMPTY_BAR, area, scale), false);
        }
        let mut buttons = bar(VIEW_BAR, area, scale);
        let several = self.folder.files().len() > 1;
        if several {
            buttons.extend(arrows(area, scale));
        }
        (buttons, several)
    }

    fn button_at(&self, p: Point) -> Option<Command> {
        self.buttons()
            .0
            .iter()
            .find(|b| b.rect.contains(p))
            .map(|b| b.command)
    }

    fn picture_rect(&self) -> Option<RectF> {
        let (size, area) = (self.natural()?, self.area());
        if self.crop.is_none() {
            return Some(self.view.image_rect(size, area));
        }
        // Leave room around the picture so the handles and toolbar stay reachable.
        let s = self.scale();
        let (side, bottom) = (28.0 * s, 84.0 * s);
        let inner = (
            (area.0 - 2.0 * side).max(1.0),
            (area.1 - side - bottom).max(1.0),
        );
        let r = View::default().image_rect(size, inner);
        Some(RectF {
            x: r.x + side,
            y: r.y + side,
            ..r
        })
    }

    fn on_mouse_move(&mut self, p: Point) {
        // Windows repeats this message without movement, e.g. when the window changes.
        if p == self.mouse {
            return;
        }
        self.mouse = p;
        if let Some(from) = self.pan_from {
            if let Some(size) = self.natural() {
                let area = self.area();
                self.view.pan_by(p.0 - from.0, p.1 - from.1, size, area);
            }
            self.pan_from = Some(p);
            return self.invalidate();
        }
        if self.crop.as_ref().is_some_and(|c| c.drag.is_some()) {
            return self.drag_crop(p);
        }
        let was_visible = self.bar_visible;
        if self.slideshow.is_none() {
            self.bar_visible = true;
            self.timer(TIMER_BAR, BAR_VISIBLE_MS);
        }
        let hover = self.button_at(p);
        if hover != self.hover || was_visible != self.bar_visible {
            self.hover = hover;
            self.invalidate();
        }
    }

    fn drag_crop(&mut self, p: Point) {
        let (Some(size), Some(rect)) = (self.natural(), self.picture_rect()) else {
            return;
        };
        let zoom = rect.w / size.0 as f32;
        let Some(crop) = &mut self.crop else { return };
        let Some((handle, from, start)) = crop.drag else {
            return;
        };
        let aspect = RATIOS.get(usize::from(crop.ratio)).and_then(|r| r.1);
        crop.area = start.drag(
            handle,
            (p.0 - from.0) / zoom,
            (p.1 - from.1) / zoom,
            aspect,
            size,
        );
        self.invalidate();
    }

    fn crop_handle(&self, p: Point) -> Option<Handle> {
        let (crop, rect, size) = (self.crop.as_ref()?, self.picture_rect()?, self.natural()?);
        let zoom = rect.w / size.0 as f32;
        crop.area.hit(
            ((p.0 - rect.x) / zoom, (p.1 - rect.y) / zoom),
            12.0 * self.scale() / zoom,
        )
    }

    fn on_mouse_down(&mut self, p: Point) {
        self.pressed = self.button_at(p);
        if self.pressed.is_none() {
            if self.crop.is_some() {
                let handle = self.crop_handle(p);
                if let (Some(crop), Some(handle)) = (&mut self.crop, handle) {
                    crop.drag = Some((handle, p, crop.area));
                }
            } else if !self.view.is_fit() {
                self.pan_from = Some(p);
            }
        }
        // SAFETY: the window belongs to this thread.
        unsafe { SetCapture(self.window) };
    }

    fn on_mouse_up(&mut self, p: Point) -> Option<Effect> {
        self.end_drag();
        let pressed = self.pressed.take()?;
        (self.button_at(p) == Some(pressed))
            .then(|| self.command(pressed))
            .flatten()
    }

    fn end_drag(&mut self) {
        self.pan_from = None;
        if let Some(crop) = &mut self.crop {
            crop.drag = None;
        }
    }

    fn on_double_click(&mut self, p: Point) {
        if self.button_at(p).is_some() || self.crop.is_some() {
            // The second press of a quick double click on a button is a normal press.
            return self.on_mouse_down(p);
        }
        let (Some(size), area) = (self.natural(), self.area()) else {
            return;
        };
        if self.view.is_fit() {
            self.view.zoom_to(1.0, p, size, area);
            self.refine();
        } else {
            self.view = View::default();
        }
        self.invalidate();
    }

    /// Cursor shape for `p`; none during a slideshow.
    fn cursor(&self, p: Point) -> Option<PCWSTR> {
        if self.slideshow.is_some() {
            return None;
        }
        if self.button_at(p).is_some() {
            return Some(IDC_HAND);
        }
        if let Some(crop) = &self.crop {
            return Some(
                match crop.drag.map(|d| d.0).or_else(|| self.crop_handle(p)) {
                    Some(Handle::N | Handle::S) => IDC_SIZENS,
                    Some(Handle::E | Handle::W) => IDC_SIZEWE,
                    Some(Handle::NE | Handle::SW) => IDC_SIZENESW,
                    Some(Handle::NW | Handle::SE) => IDC_SIZENWSE,
                    Some(Handle::Move) => IDC_SIZEALL,
                    None => IDC_ARROW,
                },
            );
        }
        Some(if self.view.is_fit() {
            IDC_ARROW
        } else {
            IDC_SIZEALL
        })
    }

    fn on_timer(&mut self, id: usize) {
        match id {
            TIMER_BAR => {
                self.stop_timer(TIMER_BAR);
                // Stays while the mouse rests on a button and while there is nothing to look at.
                if self.hover.is_none() && self.path.is_some() {
                    self.bar_visible = false;
                    self.invalidate();
                }
            }
            TIMER_STATUS => {
                self.stop_timer(TIMER_STATUS);
                if !self.saving {
                    self.status = None;
                    self.invalidate();
                }
            }
            TIMER_SLIDE => self.on_slide(),
            _ => {}
        }
    }

    fn on_resize(&mut self) {
        if let Some(size) = self.natural() {
            let area = self.area();
            self.view.clamp(size, area);
        }
        self.invalidate();
    }

    // ---------------------------------------------------------------- drawing

    fn paint(&mut self) {
        let size = client_size(self.window);
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        let (buttons, arrows) = self.buttons();
        let rect = self.picture_rect();
        let message = match (&self.path, &self.error, &self.shown) {
            (None, ..) => Some(t().empty),
            (_, Some(error), None) => Some(error.as_str()),
            (_, None, None) => Some(t().loading),
            _ => None,
        };
        let crop = match (&self.crop, rect, self.natural()) {
            (Some(crop), Some(rect), Some(natural)) => {
                let zoom = rect.w / natural.0 as f32;
                let (a, r) = (crop.area, crop.area.to_rect(natural));
                let area = RectF {
                    x: rect.x + a.x0 * zoom,
                    y: rect.y + a.y0 * zoom,
                    w: (a.x1 - a.x0) * zoom,
                    h: (a.y1 - a.y0) * zoom,
                };
                Some((area, format!("{} × {}", r.width, r.height)))
            }
            _ => None,
        };
        let scale = self.scale();
        let scene = Scene {
            picture: self.shown.as_ref().zip(rect).map(|(s, r)| (&s.loaded, r)),
            crop,
            buttons: &buttons,
            arrows,
            hover: self.hover,
            active: self.crop.as_ref().map(|c| Command::Ratio(c.ratio)),
            message,
            status: self.status.as_deref(),
        };
        // A failed frame leaves the previous one visible; the next message draws again.
        let _ = self.renderer.draw(&scene, size, scale);
    }
}

// -------------------------------------------------------------------- effects

/// Runs work that opens windows or changes this one. The state must not be borrowed here.
fn perform(window: HWND, effect: Effect) {
    with_app(|app| app.busy += 1);
    perform_all(window, effect);
    with_app(|app| app.busy = app.busy.saturating_sub(1));
}

fn perform_all(window: HWND, effect: Effect) {
    let mut effect = Some(effect);
    while let Some(current) = effect.take() {
        effect = match current {
            Effect::Command(command) => perform_command(window, command),
            Effect::AskUnsaved(next) => {
                match dialogs::message(window, t().ask_save, MB_YESNOCANCEL | MB_ICONQUESTION) {
                    IDYES => Some(Effect::Save(Some(next))),
                    IDNO => with_app(|app| {
                        app.ops.clear();
                        app.proceed(next)
                    })
                    .flatten(),
                    _ => None,
                }
            }
            Effect::Save(next) => {
                let suffix = format!(" ({})", t().edited_suffix);
                save_as(window, None, &suffix, next);
                None
            }
            Effect::Menu(at) => {
                show_menu(window, at).and_then(|c| with_app(|app| app.command(c)).flatten())
            }
            Effect::Fullscreen(on) => {
                set_fullscreen(window, on);
                None
            }
            Effect::Error(text) => {
                dialogs::message(window, &text, MB_OK | MB_ICONERROR);
                None
            }
            Effect::Close => {
                // SAFETY: the window belongs to this thread.
                let _ = unsafe { DestroyWindow(window) };
                None
            }
        };
    }
}

fn show_error(window: HWND, error: &ViewerError) {
    dialogs::message(window, &describe(error), MB_OK | MB_ICONERROR);
}

fn save_as(window: HWND, format: Option<Format>, suffix: &str, next: Option<Next>) {
    let Some(Some(edited)) = with_app(|app| app.edited()) else {
        return;
    };
    let path = &edited.path;
    let format = format
        .or_else(|| Format::from_path(path))
        .unwrap_or(Format::Jpeg);
    match dialogs::save(window, path, format, suffix) {
        Ok(Some(choice)) => {
            with_app(|app| app.begin_save(edited, choice, next));
        }
        Ok(None) => {}
        Err(error) => show_error(window, &error),
    }
}

fn perform_command(window: HWND, command: Command) -> Option<Effect> {
    match command {
        Command::Open => match dialogs::open(window) {
            Ok(Some(path)) => return with_app(|app| app.leave(Next::Open(path))).flatten(),
            Ok(None) => {}
            Err(error) => show_error(window, &error),
        },
        Command::Resize => {
            let size = with_app(|app| app.natural()).flatten()?;
            if let Some((width, height)) = dialogs::resize(window, size)
                && (width, height) != size
            {
                with_app(|app| app.push(Op::Resize { width, height }));
            }
        }
        Command::Convert => {
            let path = with_app(|app| app.path.clone()).flatten()?;
            // Offer a format different from the current one.
            let other = if Format::from_path(&path) == Some(Format::Jpeg) {
                Format::Png
            } else {
                Format::Jpeg
            };
            save_as(window, Some(other), "", None);
        }
        Command::Overwrite => {
            let edited = with_app(|app| app.edited()).flatten()?;
            let Some(format) = Format::from_path(&edited.path) else {
                dialogs::message(window, t().cannot_overwrite, MB_OK | MB_ICONINFORMATION);
                return None;
            };
            if is_dirty(&edited.ops) && dialogs::confirm(window, t().ask_overwrite) {
                let choice = dialogs::SaveChoice {
                    path: edited.path.clone(),
                    output: Output {
                        format,
                        quality: 0.95,
                        keep_details: true,
                    },
                };
                with_app(|app| app.begin_save(edited, choice, None));
            }
        }
        Command::Delete => return recycle_current(window),
        Command::MakeDefault => {
            let result = std::env::current_exe()
                .map_err(ViewerError::from)
                .and_then(|exe| shell::register("Software", &exe));
            if result.is_ok() {
                dialogs::message(window, t().registered, MB_OK | MB_ICONINFORMATION);
                shell::open_default_apps_settings();
            } else {
                dialogs::message(window, t().register_failed, MB_OK | MB_ICONERROR);
            }
        }
        Command::RemoveDefault => {
            let text = if shell::unregister("Software").is_ok() {
                t().unregistered
            } else {
                t().register_failed
            };
            with_app(|app| app.set_status(text.to_owned()));
        }
        _ => {}
    }
    None
}

fn recycle_current(window: HWND) -> Option<Effect> {
    let path = with_app(|app| app.path.clone()).flatten()?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if !dialogs::confirm(window, &format!("{}\n\n{name}", t().ask_delete)) {
        return None;
    }
    match shell::recycle(window, &path) {
        Ok(true) => return with_app(|app| app.on_recycled(&path)).flatten(),
        Ok(false) => {}
        Err(error) => show_error(window, &error),
    }
    None
}

impl App {
    fn edited(&self) -> Option<Edited> {
        Some(Edited {
            path: self.path.clone()?,
            ops: self.ops.clone(),
        })
    }

    fn on_recycled(&mut self, gone: &Path) -> Option<Effect> {
        let next = self.folder.remove(gone).map(Path::to_path_buf);
        if self.path.as_deref() != Some(gone) {
            self.update_title();
            return None;
        }
        self.ops.clear();
        self.shown = None;
        if let Some(next) = next {
            self.show_path(next);
            return None;
        }
        self.path = None;
        self.error = None;
        self.crop = None;
        self.bar_visible = true;
        self.loader.request(None, Vec::new());
        self.update_title();
        self.invalidate();
        self.stop_slideshow()
    }
}

fn set_fullscreen(window: HWND, on: bool) {
    let Some(windowed) = with_app(|app| app.windowed) else {
        return;
    };
    if on == windowed.is_some() {
        return;
    }
    // SAFETY: the window belongs to this thread and every pointer refers to a live local.
    unsafe {
        let style = GetWindowLongPtrW(window, GWL_STYLE);
        let frame = WS_OVERLAPPEDWINDOW.0 as isize;
        if let Some(placement) = windowed {
            with_app(|app| app.windowed = None);
            SetWindowLongPtrW(window, GWL_STYLE, style | frame);
            let _ = SetWindowPlacement(window, &placement);
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED;
            let _ = SetWindowPos(window, None, 0, 0, 0, 0, flags);
        } else {
            let mut placement = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
            if GetWindowPlacement(window, &mut placement).is_err()
                || !GetMonitorInfoW(monitor, &mut info).as_bool()
            {
                return;
            }
            with_app(|app| app.windowed = Some(placement));
            SetWindowLongPtrW(window, GWL_STYLE, style & !frame);
            let r = info.rcMonitor;
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let _ = SetWindowPos(
                window,
                Some(HWND_TOP),
                r.left,
                r.top,
                w,
                h,
                SWP_FRAMECHANGED,
            );
        }
    }
    with_app(App::on_resize);
}

/// Keeps a full-screen window covering its monitor after the monitor or its size changed.
fn cover_monitor(window: HWND) {
    if with_app(|app| app.windowed.is_some()) != Some(true) {
        return;
    }
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut now = RECT::default();
    // SAFETY: both structs are live locals; the window belongs to this thread.
    unsafe {
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        let known = GetMonitorInfoW(monitor, &mut info).as_bool()
            && GetWindowRect(window, &mut now).is_ok();
        let r = info.rcMonitor;
        if known && now != r {
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let flags = SWP_NOZORDER | SWP_NOACTIVATE;
            let _ = SetWindowPos(window, None, r.left, r.top, w, h, flags);
        }
    }
}

/// Shows the menu at `at` (window coordinates) and returns the chosen command.
fn show_menu(window: HWND, at: POINT) -> Option<Command> {
    let (picture, file, dirty, interval, crop) = with_app(|app| {
        (
            app.shown.is_some(),
            app.path.is_some(),
            !app.ops.is_empty(),
            app.interval,
            app.crop.is_some(),
        )
    })?;
    if crop {
        return None;
    }
    let groups: [&[(Command, bool)]; 6] = [
        &[(Command::Open, true)],
        &[
            (Command::SaveCopy, picture),
            (Command::Overwrite, picture && dirty),
            (Command::Convert, picture),
        ],
        &[
            (Command::Undo, dirty),
            (Command::RotateLeft, picture),
            (Command::RotateRight, picture),
            (Command::Crop, picture),
            (Command::Resize, picture),
        ],
        &[
            (Command::Fit, picture),
            (Command::ActualSize, picture),
            (Command::Fullscreen, true),
            (Command::Slideshow, file),
        ],
        &[(Command::Delete, file)],
        &[(Command::MakeDefault, true), (Command::RemoveDefault, true)],
    ];
    let mut commands = Vec::new();
    // SAFETY: menu handles are created and destroyed here; strings outlive the calls.
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (index, group) in groups.iter().enumerate() {
            if index > 0 {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            }
            for (command, enabled) in *group {
                commands.push(*command);
                let (name, key) = command.label();
                let text = if key.is_empty() {
                    name.to_owned()
                } else {
                    format!("{name}\t{key}")
                };
                let state = if *enabled { MF_ENABLED } else { MF_GRAYED };
                let _ = AppendMenuW(
                    menu,
                    MF_STRING | state,
                    commands.len(),
                    &HSTRING::from(text),
                );
            }
            if index == 3
                && let Ok(times) = CreatePopupMenu()
            {
                for seconds in INTERVALS {
                    commands.push(Command::Interval(seconds));
                    let state = if seconds == interval {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    };
                    let text = HSTRING::from(format!("{seconds} {}", t().seconds));
                    let _ = AppendMenuW(times, MF_STRING | state, commands.len(), &text);
                }
                // The submenu is destroyed together with `menu`.
                let _ = AppendMenuW(
                    menu,
                    MF_POPUP,
                    times.0 as usize,
                    &HSTRING::from(t().interval),
                );
            }
        }
        let mut p = at;
        let _ = ClientToScreen(window, &mut p);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            p.x,
            p.y,
            None,
            window,
            None,
        );
        let _ = DestroyMenu(menu);
        commands
            .get(usize::try_from(chosen.0).ok()?.checked_sub(1)?)
            .copied()
    }
}

fn dropped_file(drop: HDROP) -> Option<PathBuf> {
    // SAFETY: `drop` comes from WM_DROPFILES and is released exactly once.
    unsafe {
        let len = DragQueryFileW(drop, 0, None) as usize;
        let mut name = vec![0u16; len + 1];
        let copied = DragQueryFileW(drop, 0, Some(&mut name)) as usize;
        DragFinish(drop);
        name.truncate(copied);
        let name: std::ffi::OsString = std::os::windows::ffi::OsStringExt::from_wide(&name);
        (copied > 0).then(|| PathBuf::from(name))
    }
}

fn point_of(lparam: LPARAM) -> POINT {
    // Coordinates are signed: they can be negative while dragging outside the window.
    POINT {
        x: i32::from(lparam.0 as i16),
        y: i32::from((lparam.0 >> 16) as i16),
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let at = point_of(lparam);
    let mouse = (at.x as f32, at.y as f32);
    let effect = match message {
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            // SAFETY: BeginPaint and EndPaint are paired around drawing in this window.
            unsafe {
                BeginPaint(window, &mut paint);
                with_app(App::paint);
                let _ = EndPaint(window, &paint);
            }
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_SIZE => {
            with_app(App::on_resize);
            return LRESULT(0);
        }
        WM_DPICHANGED => {
            // SAFETY: for this message `lparam` points to the suggested window rectangle.
            unsafe {
                let r = *(lparam.0 as *const RECT);
                let (w, h) = (r.right - r.left, r.bottom - r.top);
                let _ = SetWindowPos(
                    window,
                    None,
                    r.left,
                    r.top,
                    w,
                    h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            cover_monitor(window);
            return LRESULT(0);
        }
        // Win+Shift+Arrow moves even a full-screen window to another monitor.
        WM_MOVE => {
            cover_monitor(window);
            return LRESULT(0);
        }
        // Moving to a larger monitor may need a more detailed picture.
        WM_EXITSIZEMOVE | WM_DISPLAYCHANGE => {
            cover_monitor(window);
            with_app(App::refresh);
            None
        }
        WM_EVENT => {
            while let Some(event) = with_app(|app| app.loader.poll()).flatten() {
                if let Some(effect) = with_app(|app| app.on_event(event)).flatten() {
                    perform(window, effect);
                }
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => with_app(|app| app.on_key(VIRTUAL_KEY(wparam.0 as u16))),
        WM_MOUSEMOVE => {
            with_app(|app| app.on_mouse_move(mouse));
            None
        }
        WM_LBUTTONDOWN => {
            with_app(|app| app.on_mouse_down(mouse));
            None
        }
        WM_LBUTTONDBLCLK => {
            with_app(|app| app.on_double_click(mouse));
            None
        }
        WM_LBUTTONUP => {
            let effect = with_app(|app| app.on_mouse_up(mouse));
            // SAFETY: no pointers involved. Runs unborrowed: it sends WM_CAPTURECHANGED back here.
            let _ = unsafe { ReleaseCapture() };
            effect
        }
        WM_CAPTURECHANGED => {
            with_app(App::end_drag);
            None
        }
        WM_MOUSEWHEEL => {
            let notches = f32::from((wparam.0 >> 16) as i16) / 120.0;
            let p = cursor_in(window);
            with_app(|app| app.zoom(1.2f32.powf(notches), (p.x as f32, p.y as f32)));
            None
        }
        WM_XBUTTONUP => {
            let command = if (wparam.0 >> 16) & 1 == 1 {
                Command::Previous
            } else {
                Command::Next
            };
            with_app(|app| {
                if app.crop.is_none() {
                    app.command(command)
                } else {
                    None
                }
            })
        }
        WM_CONTEXTMENU => {
            // The keyboard menu key sends -1, -1; use the window's corner then.
            let p = if lparam.0 == -1 {
                POINT { x: 16, y: 16 }
            } else {
                cursor_in(window)
            };
            Some(Some(Effect::Menu(p)))
        }
        WM_SETCURSOR if lparam.0 & 0xFFFF == HTCLIENT as isize => {
            let p = cursor_in(window);
            let Some(cursor) = with_app(|app| app.cursor((p.x as f32, p.y as f32))) else {
                // SAFETY: forwards the original message unchanged.
                return unsafe { DefWindowProcW(window, message, wparam, lparam) };
            };
            // SAFETY: loads a shared system cursor.
            unsafe { SetCursor(cursor.and_then(|name| LoadCursorW(None, name).ok())) };
            return LRESULT(1);
        }
        WM_TIMER => {
            with_app(|app| app.on_timer(wparam.0));
            None
        }
        WM_DROPFILES => dropped_file(HDROP(wparam.0 as _))
            .and_then(resolve)
            .and_then(|path| with_app(|app| app.leave_unless_busy(Next::Open(path)))),
        WM_CLOSE => with_app(|app| app.leave_unless_busy(Next::Close)),
        WM_DESTROY => {
            // SAFETY: ends the message loop of this thread.
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        // SAFETY: forwards the original message unchanged.
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    };
    if let Some(effect) = effect.flatten() {
        perform(window, effect);
    }
    LRESULT(0)
}
