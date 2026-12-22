//! The list of pictures next to the open one, in Explorer's order.

use std::path::{Path, PathBuf};
use windows::Win32::UI::Shell::StrCmpLogicalW;
use windows::core::HSTRING;

/// Extensions the viewer lists and can register for.
pub const EXTENSIONS: [&str; 15] = [
    "jpg", "jpeg", "jpe", "jfif", "png", "bmp", "dib", "gif", "tif", "tiff", "ico", "webp", "heic",
    "heif", "avif",
];

pub fn is_picture(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.iter().any(|known| known.eq_ignore_ascii_case(e)))
}

#[derive(Debug, Clone, Default)]
pub struct Folder {
    files: Vec<PathBuf>,
    index: usize,
}

impl Folder {
    /// Lists the folder of `current`. The current file is always part of the result.
    pub fn scan(current: &Path) -> Self {
        let mut files = current.parent().map(list).unwrap_or_default();
        let same = |p: &PathBuf| match (p.file_name(), current.file_name()) {
            (Some(a), Some(b)) => {
                a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
            }
            _ => false,
        };
        let index = files.iter().position(same).unwrap_or_else(|| {
            files.insert(0, current.to_path_buf());
            0
        });
        Self { files, index }
    }

    /// A list holding only `current`, used until the real listing is ready.
    pub fn single(current: &Path) -> Self {
        Self {
            files: vec![current.to_path_buf()],
            index: 0,
        }
    }

    pub fn first_in(dir: &Path) -> Option<PathBuf> {
        list(dir).into_iter().next()
    }

    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    pub fn current(&self) -> Option<&Path> {
        self.files.get(self.index).map(PathBuf::as_path)
    }

    /// One-based position and total, for the title bar.
    pub fn position(&self) -> (usize, usize) {
        (self.index + 1, self.files.len())
    }

    /// The file `delta` steps away, wrapping at both ends.
    pub fn peek(&self, delta: isize) -> Option<&Path> {
        let len = isize::try_from(self.files.len()).ok().filter(|n| *n > 0)?;
        let at = (self.index as isize + delta).rem_euclid(len);
        self.files.get(at as usize).map(PathBuf::as_path)
    }

    pub fn step(&mut self, delta: isize) -> Option<&Path> {
        let len = isize::try_from(self.files.len()).ok().filter(|n| *n > 0)?;
        self.index = (self.index as isize + delta).rem_euclid(len) as usize;
        self.current()
    }

    pub fn jump(&mut self, last: bool) -> Option<&Path> {
        self.index = if last {
            self.files.len().saturating_sub(1)
        } else {
            0
        };
        self.current()
    }

    /// Drops `path` (it was deleted) and returns the file that is current afterwards.
    pub fn remove(&mut self, path: &Path) -> Option<&Path> {
        let lower = |p: &Path| p.to_string_lossy().to_lowercase();
        let gone = lower(path);
        if let Some(at) = self.files.iter().position(|p| lower(p) == gone) {
            self.files.remove(at);
            if at < self.index {
                self.index -= 1;
            }
        }
        if self.index >= self.files.len() {
            self.index = 0;
        }
        self.current()
    }
}

/// Following such a link would sign in to a server the user never chose.
fn leads_to_network(link: &Path) -> bool {
    std::fs::read_link(link).map_or(true, |target| {
        let target = target.to_string_lossy();
        target.starts_with(r"\\") && !target.starts_with(r"\\?\") || target.starts_with(r"\\?\UNC")
    })
}

fn list(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<(HSTRING, PathBuf)> = entries
        .flatten()
        // `file_type` comes from the listing itself; links are followed only when needed.
        .filter(|e| is_picture(Path::new(&e.file_name())))
        .filter(|e| match e.file_type() {
            Ok(t) if t.is_symlink() => !leads_to_network(&e.path()) && e.path().is_file(),
            Ok(t) => t.is_file(),
            Err(_) => false,
        })
        .map(|e| (HSTRING::from(e.file_name().as_os_str()), e.path()))
        .collect();
    // SAFETY: both arguments are valid, null-terminated strings owned by `files`.
    files.sort_by(|a, b| unsafe { StrCmpLogicalW(&a.0, &b.0) }.cmp(&0));
    files.into_iter().map(|(_, path)| path).collect()
}
