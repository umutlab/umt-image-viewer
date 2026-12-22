//! Registration, exercised under a private test key instead of the real one.
use std::path::Path;
use umt_image_viewer::shell::{register, unregister};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::*;
use windows::core::HSTRING;

fn read(key: &str, name: &str) -> Option<String> {
    let mut buffer = [0u16; 512];
    let mut len = size_of_val(&buffer) as u32;
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            &HSTRING::from(name),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    (code == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&buffer[..len as usize / 2 - 1]))
}

#[test]
fn registration_quotes_the_path_and_is_fully_removed() {
    let root = r"Software\UMTImageViewerSelfTest";
    register(root, Path::new(r"C:\Çok Özel\umt.exe")).unwrap();
    let command = format!(r"{root}\Classes\UMTImageViewer.Image\shell\open\command");
    assert_eq!(
        read(&command, "").as_deref(),
        Some(r#""C:\Çok Özel\umt.exe" "%1""#)
    );
    let types = format!(r"{root}\UMTImageViewer\Capabilities\FileAssociations");
    assert_eq!(
        read(&types, ".heic").as_deref(),
        Some("UMTImageViewer.Image")
    );
    unregister(root).unwrap();
    assert_eq!(read(&command, ""), None);
    assert_eq!(read(&types, ".heic"), None);
    assert_eq!(
        read(
            &format!(r"{root}\RegisteredApplications"),
            "UMT Image Viewer"
        ),
        None
    );
    unregister(root).unwrap();
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(root));
    }
}
