//! Windows integration: default-app registration and the Recycle Bin.
//!
//! Nothing here runs unless the user picks the matching menu item. Registration is limited
//! to the current user (HKEY_CURRENT_USER), so administrator rights are never needed.

use std::path::Path;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HWND, WIN32_ERROR};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

use crate::error::{Result, ViewerError};
use crate::folder::EXTENSIONS;

pub const APP_NAME: &str = "UMT Image Viewer";
const PROG_ID: &str = "UMTImageViewer.Image";
const APP_KEY: &str = "UMTImageViewer";

/// Registers `exe` as a program that can open pictures. `root` is `Software` outside tests.
pub fn register(root: &str, exe: &Path) -> Result<()> {
    let exe = exe.to_str().ok_or(ViewerError::Unsupported)?;
    let class = format!(r"{root}\Classes\{PROG_ID}");
    let capabilities = format!(r"{root}\{APP_KEY}\Capabilities");
    set(&class, "", APP_NAME)?;
    set(
        &format!(r"{class}\DefaultIcon"),
        "",
        &format!("\"{exe}\",0"),
    )?;
    set(
        &format!(r"{class}\shell\open\command"),
        "",
        &format!("\"{exe}\" \"%1\""),
    )?;
    set(&capabilities, "ApplicationName", APP_NAME)?;
    set(&capabilities, "ApplicationDescription", APP_NAME)?;
    for extension in EXTENSIONS {
        set(
            &format!(r"{capabilities}\FileAssociations"),
            &format!(".{extension}"),
            PROG_ID,
        )?;
    }
    set(
        &format!(r"{root}\RegisteredApplications"),
        APP_NAME,
        &capabilities,
    )?;
    notify();
    Ok(())
}

/// Removes exactly what `register` created.
pub fn unregister(root: &str) -> Result<()> {
    let list = HSTRING::from(format!(r"{root}\RegisteredApplications"));
    // SAFETY: all strings outlive the calls; only keys owned by this program are removed.
    unsafe {
        check(RegDeleteKeyValueW(
            HKEY_CURRENT_USER,
            &list,
            &HSTRING::from(APP_NAME),
        ))?;
        for key in [
            format!(r"{root}\{APP_KEY}"),
            format!(r"{root}\Classes\{PROG_ID}"),
        ] {
            check(RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key)))?;
        }
    }
    notify();
    Ok(())
}

fn check(code: WIN32_ERROR) -> Result<()> {
    if code == ERROR_SUCCESS || code == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    Err(code.to_hresult().into())
}

fn set(key: &str, name: &str, value: &str) -> Result<()> {
    let data: Vec<u8> = value
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    // SAFETY: `data` is a null-terminated UTF-16 string and its length is passed in bytes.
    let code = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &key,
            &name,
            REG_SZ.0,
            Some(data.as_ptr().cast()),
            data.len() as u32,
        )
    };
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(code.to_hresult().into())
    }
}

fn notify() {
    // SAFETY: SHCNE_ASSOCCHANGED takes no item pointers.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

/// Opens this program's page in Windows Settings, where the user makes the final choice.
pub fn open_default_apps_settings() {
    let page = w!("ms-settings:defaultapps?registeredAppUser=UMT%20Image%20Viewer");
    // SAFETY: static strings only.
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            page,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
}

/// Moves a file to the Recycle Bin. Windows itself warns if it would be deleted for good.
pub fn recycle(owner: HWND, path: &Path) -> Result<bool> {
    // SAFETY: called on the window thread, where COM is initialised; strings outlive the calls.
    unsafe {
        let operation: IFileOperation =
            CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        operation.SetOwnerWindow(owner)?;
        operation.SetOperationFlags(
            FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOFX_RECYCLEONDELETE,
        )?;
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None)?;
        operation.DeleteItem(&item, None)?;
        operation.PerformOperations()?;
        Ok(!operation.GetAnyOperationsAborted()?.as_bool())
    }
}
