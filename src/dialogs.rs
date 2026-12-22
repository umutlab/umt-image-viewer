//! Modal windows. They run their own message loop, so none may be opened while the
//! application state is borrowed.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_CANCELLED, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{BST_CHECKED, CheckDlgButton, IsDlgButtonChecked};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Interface, PCWSTR};

use crate::error::{Result, ViewerError};
use crate::folder::EXTENSIONS;
use crate::geom::Size;
use crate::i18n::t;
use crate::pixels::checked_len;
use crate::save::{Format, Output};
use crate::shell::APP_NAME;

pub fn message(owner: HWND, text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    // SAFETY: both strings outlive the call.
    unsafe {
        MessageBoxW(
            Some(owner),
            &HSTRING::from(text),
            &HSTRING::from(APP_NAME),
            style,
        )
    }
}

pub fn confirm(owner: HWND, text: &str) -> bool {
    message(owner, text, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES
}

/// Turns "the user pressed Cancel" into `None`.
fn unless_cancelled<T>(result: windows::core::Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// # Safety
/// COM must be initialised on the calling thread.
unsafe fn path_of(item: &IShellItem) -> Result<PathBuf> {
    // SAFETY: the returned string is copied and then freed exactly once.
    unsafe {
        let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = PathBuf::from(OsString::from_wide(name.as_wide()));
        CoTaskMemFree(Some(name.0.cast()));
        Ok(path)
    }
}

pub fn open(owner: HWND) -> Result<Option<PathBuf>> {
    let patterns = HSTRING::from(EXTENSIONS.map(|e| format!("*.{e}")).join(";"));
    let name = HSTRING::from(t().pictures);
    let filter = [COMDLG_FILTERSPEC {
        pszName: PCWSTR(name.as_ptr()),
        pszSpec: PCWSTR(patterns.as_ptr()),
    }];
    // SAFETY: strings referenced by `filter` live until the end of the function.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetFileTypes(&filter)?;
        if unless_cancelled(dialog.Show(Some(owner)))?.is_none() {
            return Ok(None);
        }
        path_of(&dialog.GetResult()?).map(Some)
    }
}

pub struct SaveChoice {
    pub path: PathBuf,
    pub output: Output,
}

const QUALITY_GROUP: u32 = 200;
const QUALITY_BOX: u32 = 201;
const PRIVATE_BOX: u32 = 202;
const QUALITIES: [u32; 5] = [70, 80, 90, 95, 100];

/// Save dialog with a format list and JPEG quality. Windows asks before replacing a file.
pub fn save(
    owner: HWND,
    source: &Path,
    format: Format,
    suffix: &str,
) -> Result<Option<SaveChoice>> {
    let names = Format::ALL.map(|f| HSTRING::from(format!("{f:?}").to_uppercase()));
    let specs = Format::ALL.map(|f| {
        HSTRING::from(match f {
            Format::Jpeg => "*.jpg;*.jpeg",
            Format::Png => "*.png",
            Format::Bmp => "*.bmp",
            Format::Tiff => "*.tiff;*.tif",
        })
    });
    let filters: Vec<_> = names
        .iter()
        .zip(&specs)
        .map(|(n, s)| COMDLG_FILTERSPEC {
            pszName: PCWSTR(n.as_ptr()),
            pszSpec: PCWSTR(s.as_ptr()),
        })
        .collect();
    let index = Format::ALL.iter().position(|f| *f == format).unwrap_or(0);
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    // SAFETY: strings referenced by `filters` live until the end of the function.
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetFileTypes(&filters)?;
        dialog.SetFileTypeIndex(index as u32 + 1)?;
        dialog.SetDefaultExtension(&HSTRING::from(format.extension()))?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM)?;
        dialog.SetFileName(&HSTRING::from(format!(
            "{stem}{suffix}.{}",
            format.extension()
        )))?;
        if let Some(folder) = source.parent()
            && let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(
                &HSTRING::from(folder.as_os_str()),
                None,
            )
        {
            let _ = dialog.SetFolder(&item);
        }
        let custom: IFileDialogCustomize = dialog.cast()?;
        custom.StartVisualGroup(QUALITY_GROUP, &HSTRING::from(t().quality))?;
        custom.AddComboBox(QUALITY_BOX)?;
        for quality in QUALITIES {
            custom.AddControlItem(QUALITY_BOX, quality, &HSTRING::from(quality.to_string()))?;
        }
        custom.SetSelectedControlItem(QUALITY_BOX, 95)?;
        custom.EndVisualGroup()?;
        custom.AddCheckButton(PRIVATE_BOX, &HSTRING::from(t().remove_details), false)?;

        if unless_cancelled(dialog.Show(Some(owner)))?.is_none() {
            return Ok(None);
        }
        let path = path_of(&dialog.GetResult()?)?;
        // The name decides, so "x.png" is never filled with JPEG data. Windows adds the extension
        // of the chosen type when none was typed.
        let format = Format::from_path(&path).ok_or(ViewerError::Unsupported)?;
        let quality = custom.GetSelectedControlItem(QUALITY_BOX).unwrap_or(95) as f32 / 100.0;
        Ok(Some(SaveChoice {
            path,
            output: Output {
                format,
                quality,
                keep_details: !custom
                    .GetCheckButtonState(PRIVATE_BOX)
                    .is_ok_and(|on| on.as_bool()),
            },
        }))
    }
}

const RESIZE_DIALOG: u16 = 101;
const WIDTH: i32 = 1001;
const HEIGHT: i32 = 1002;
const PERCENT: i32 = 1003;
const KEEP_RATIO: i32 = 1004;

struct ResizeState {
    original: Size,
    result: Size,
    /// Set while the dialog itself changes a field, to ignore the resulting notification.
    updating: bool,
}

pub fn resize(owner: HWND, original: Size) -> Option<Size> {
    let mut state = ResizeState {
        original,
        result: original,
        updating: false,
    };
    // SAFETY: `state` outlives the modal dialog, which is the only user of the pointer.
    let answer = unsafe {
        let module = GetModuleHandleW(None).ok()?;
        DialogBoxParamW(
            Some(module.into()),
            PCWSTR(RESIZE_DIALOG as usize as *const u16),
            Some(owner),
            Some(resize_proc),
            LPARAM(&raw mut state as isize),
        )
    };
    (answer == IDOK.0 as isize).then_some(state.result)
}

unsafe extern "system" fn resize_proc(
    dialog: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    // SAFETY: the pointer is stored on WM_INITDIALOG and stays valid until the dialog closes.
    // Only raw field access is used because SetDlgItemInt re-enters this function.
    unsafe {
        if message == WM_INITDIALOG {
            SetWindowLongPtrW(dialog, GWLP_USERDATA, lparam.0);
            let state = lparam.0 as *mut ResizeState;
            let t = t();
            let _ = SetWindowTextW(dialog, &HSTRING::from(t.resize.trim_end_matches('…')));
            for (id, text) in [
                (1101, t.width),
                (1102, t.height),
                (1103, t.percent),
                (KEEP_RATIO, t.keep_ratio),
                (IDOK.0, t.ok),
                (IDCANCEL.0, t.cancel),
            ] {
                let _ = SetDlgItemTextW(dialog, id, &HSTRING::from(text));
            }
            let _ = CheckDlgButton(dialog, KEEP_RATIO, BST_CHECKED);
            show_size(dialog, state, Some((*state).original), Some(100));
            return 1;
        }
        let state = GetWindowLongPtrW(dialog, GWLP_USERDATA) as *mut ResizeState;
        if message != WM_COMMAND || state.is_null() {
            return 0;
        }
        let (id, code) = ((wparam.0 & 0xFFFF) as i32, (wparam.0 >> 16) as u32);
        if id == IDCANCEL.0 {
            let _ = EndDialog(dialog, IDCANCEL.0 as isize);
        } else if id == IDOK.0 {
            let size = (
                GetDlgItemInt(dialog, WIDTH, None, false),
                GetDlgItemInt(dialog, HEIGHT, None, false),
            );
            if checked_len(size.0, size.1).is_ok() {
                (*state).result = size;
                let _ = EndDialog(dialog, IDOK.0 as isize);
            } else {
                self::message(dialog, crate::i18n::t().bad_size, MB_OK | MB_ICONWARNING);
            }
        } else if code == EN_CHANGE && !(*state).updating {
            let original = (*state).original;
            let value = GetDlgItemInt(dialog, id, None, false);
            let locked = IsDlgButtonChecked(dialog, KEEP_RATIO) == BST_CHECKED.0;
            match id {
                PERCENT => {
                    let part = |v: u32| portion(v, value, 100);
                    show_size(
                        dialog,
                        state,
                        Some((part(original.0), part(original.1))),
                        None,
                    );
                }
                WIDTH if locked => {
                    let height = portion(original.1, value, original.0);
                    show(dialog, state, HEIGHT, height);
                    show(dialog, state, PERCENT, portion(100, value, original.0));
                }
                HEIGHT if locked => {
                    let width = portion(original.0, value, original.1);
                    show(dialog, state, WIDTH, width);
                    show(dialog, state, PERCENT, portion(100, value, original.1));
                }
                _ => {}
            }
        }
        0
    }
}

/// `value * part / whole`, rounded, at least 1.
pub fn portion(value: u32, part: u32, whole: u32) -> u32 {
    let whole = u64::from(whole.max(1));
    let scaled = (u64::from(value) * u64::from(part) + whole / 2) / whole;
    scaled.clamp(1, u64::from(u32::MAX)) as u32
}

/// # Safety
/// `state` must point to the live state of `dialog`.
unsafe fn show(dialog: HWND, state: *mut ResizeState, id: i32, value: u32) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        (*state).updating = true;
        let _ = SetDlgItemInt(dialog, id, value, false);
        (*state).updating = false;
    }
}

/// # Safety
/// `state` must point to the live state of `dialog`.
unsafe fn show_size(
    dialog: HWND,
    state: *mut ResizeState,
    size: Option<Size>,
    percent: Option<u32>,
) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        if let Some((w, h)) = size {
            show(dialog, state, WIDTH, w);
            show(dialog, state, HEIGHT, h);
        }
        if let Some(percent) = percent {
            show(dialog, state, PERCENT, percent);
        }
    }
}
