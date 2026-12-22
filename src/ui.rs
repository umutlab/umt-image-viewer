//! Commands and the toolbar layout.

use crate::geom::{Point, RectF};
use crate::i18n::t;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Open,
    Previous,
    Next,
    First,
    Last,
    RotateLeft,
    RotateRight,
    Crop,
    Resize,
    Convert,
    Slideshow,
    Fullscreen,
    SaveCopy,
    Overwrite,
    Undo,
    Delete,
    ActualSize,
    Fit,
    ZoomIn,
    ZoomOut,
    Apply,
    Cancel,
    /// Index into `RATIOS`.
    Ratio(u8),
    /// Seconds per slide.
    Interval(u8),
    MakeDefault,
    RemoveDefault,
    Menu,
}

pub const RATIOS: [(&str, Option<f32>); 4] = [
    ("", None),
    ("1:1", Some(1.0)),
    ("4:3", Some(4.0 / 3.0)),
    ("16:9", Some(16.0 / 9.0)),
];
pub const INTERVALS: [u8; 5] = [2, 4, 8, 15, 30];

pub enum Face {
    /// Glyph in the "Segoe MDL2 Assets" font shipped with Windows 10 and 11.
    Icon(char),
    MirroredIcon(char),
    Text(&'static str),
}

pub struct Button {
    pub command: Command,
    pub rect: RectF,
}

impl Command {
    pub fn face(self) -> Face {
        match self {
            Command::Open => Face::Icon('\u{E8E5}'),
            Command::Previous => Face::Icon('\u{E76B}'),
            Command::Next => Face::Icon('\u{E76C}'),
            Command::RotateLeft => Face::MirroredIcon('\u{E7AD}'),
            Command::RotateRight => Face::Icon('\u{E7AD}'),
            Command::Crop => Face::Icon('\u{E7A8}'),
            Command::Resize => Face::Icon('\u{E799}'),
            Command::Convert => Face::Icon('\u{E8AB}'),
            Command::Slideshow => Face::Icon('\u{E768}'),
            Command::Fullscreen => Face::Icon('\u{E740}'),
            Command::SaveCopy => Face::Icon('\u{E74E}'),
            Command::Undo => Face::Icon('\u{E7A7}'),
            Command::Delete => Face::Icon('\u{E74D}'),
            Command::Apply => Face::Icon('\u{E8FB}'),
            Command::Cancel => Face::Icon('\u{E711}'),
            Command::Ratio(0) => Face::Text(t().ratio_free),
            Command::Ratio(n) => Face::Text(RATIOS.get(usize::from(n)).map_or("", |r| r.0)),
            _ => Face::Icon('\u{E712}'),
        }
    }

    /// Name and keyboard shortcut, used by tooltips and the menu.
    pub fn label(self) -> (&'static str, &'static str) {
        let t = t();
        match self {
            Command::Open => (t.open, "Ctrl+O"),
            Command::Previous => (t.previous, "←"),
            Command::Next => (t.next, "→"),
            Command::RotateLeft => (t.rotate_left, "Shift+R"),
            Command::RotateRight => (t.rotate_right, "R"),
            Command::Crop => (t.crop, "C"),
            Command::Resize => (t.resize, "E"),
            Command::Convert => (t.convert, "T"),
            Command::Slideshow => (t.slideshow, "F5"),
            Command::Fullscreen => (t.fullscreen, "F11"),
            Command::SaveCopy => (t.save_copy, "Ctrl+S"),
            Command::Overwrite => (t.overwrite, "Ctrl+Shift+S"),
            Command::Undo => (t.undo, "Ctrl+Z"),
            Command::Delete => (t.delete, "Del"),
            Command::ActualSize => (t.actual_size, "1"),
            Command::Fit => (t.fit, "0"),
            Command::Apply => (t.apply, "Enter"),
            Command::Cancel => (t.cancel, "Esc"),
            Command::Ratio(_) => (t.ratio, ""),
            Command::MakeDefault => (t.make_default, ""),
            Command::RemoveDefault => (t.remove_default, ""),
            _ => (t.more, ""),
        }
    }
}

pub const EMPTY_BAR: &[Command] = &[Command::Open, Command::Menu];
pub const VIEW_BAR: &[Command] = &[
    Command::RotateLeft,
    Command::RotateRight,
    Command::Crop,
    Command::Resize,
    Command::Convert,
    Command::Slideshow,
    Command::Fullscreen,
    Command::Delete,
    Command::SaveCopy,
    Command::Menu,
];
pub const CROP_BAR: &[Command] = &[
    Command::Ratio(0),
    Command::Ratio(1),
    Command::Ratio(2),
    Command::Ratio(3),
    Command::Cancel,
    Command::Apply,
];

const BUTTON: f32 = 40.0;
const GAP: f32 = 4.0;
const MARGIN: f32 = 16.0;

/// Places a row of buttons at the bottom centre, shrinking them in narrow windows.
pub fn bar(commands: &[Command], area: Point, scale: f32) -> Vec<Button> {
    let wide = |c: &Command| {
        if matches!(c.face(), Face::Text(_)) {
            64.0
        } else {
            BUTTON
        }
    };
    let total: f32 = commands.iter().map(|c| wide(c) + GAP).sum::<f32>() - GAP;
    let scale = scale.min((area.0 - 8.0).max(1.0) / (total + 2.0 * GAP));
    let mut x = (area.0 - total * scale) / 2.0;
    let y = area.1 - (BUTTON + MARGIN) * scale;
    commands
        .iter()
        .map(|command| {
            let w = wide(command) * scale;
            let rect = RectF {
                x,
                y,
                w,
                h: BUTTON * scale,
            };
            x += w + GAP * scale;
            Button {
                command: *command,
                rect,
            }
        })
        .collect()
}

/// Previous and next arrows at the window edges.
pub fn arrows(area: Point, scale: f32) -> [Button; 2] {
    let (w, h) = (BUTTON * scale, 64.0 * scale);
    let y = (area.1 - h) / 2.0;
    let x = area.0 - w - 8.0 * scale;
    [
        Button {
            command: Command::Previous,
            rect: RectF {
                x: 8.0 * scale,
                y,
                w,
                h,
            },
        },
        Button {
            command: Command::Next,
            rect: RectF { x, y, w, h },
        },
    ]
}
