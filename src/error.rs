//! The one error type shown to the user.

use windows::Win32::Foundation::WIN32_ERROR;
use windows::core::HRESULT;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewerError {
    NotFound,
    AccessDenied,
    /// Another program has the file open.
    Locked,
    /// Windows needs an extension from the Microsoft Store for this format.
    MissingCodec,
    Unsupported,
    Corrupt,
    TooLarge,
    OutOfMemory,
    DiskFull,
    InvalidEdit,
    /// Overwriting would lose the other pages of the file.
    MultiPage,
    /// Any other Windows error, with its code.
    System(i32),
}

pub type Result<T> = std::result::Result<T, ViewerError>;

const WIC_UNKNOWN_FORMAT: u32 = 0x8898_2F07;
const WIC_COMPONENT_NOT_FOUND: u32 = 0x8898_2F50;
const WIC_IMAGE_SIZE_OUT_OF_RANGE: u32 = 0x8898_2F51;
const WIC_FACILITY: u32 = 0x8898_2000;

impl From<HRESULT> for ViewerError {
    fn from(code: HRESULT) -> Self {
        let raw = code.0 as u32;
        match raw {
            0x8007_0002 | 0x8007_0003 | 0x8007_0035 | 0x8007_0043 => Self::NotFound,
            0x8007_0005 | 0x8007_0013 => Self::AccessDenied,
            // Sharing violation, lock violation, and the "cannot replace" family.
            0x8007_0020 | 0x8007_0021 | 0x8007_0497 | 0x8007_0498 | 0x8007_0499 => Self::Locked,
            0x8007_0027 | 0x8007_0070 => Self::DiskFull,
            0x8007_000E => Self::OutOfMemory,
            WIC_COMPONENT_NOT_FOUND | WIC_UNKNOWN_FORMAT => Self::Unsupported,
            WIC_IMAGE_SIZE_OUT_OF_RANGE => Self::TooLarge,
            _ if raw & 0xFFFF_F000 == WIC_FACILITY => Self::Corrupt,
            _ => Self::System(code.0),
        }
    }
}

impl From<windows::core::Error> for ViewerError {
    fn from(error: windows::core::Error) -> Self {
        error.code().into()
    }
}

impl From<std::io::Error> for ViewerError {
    fn from(error: std::io::Error) -> Self {
        match error.raw_os_error() {
            Some(code) => WIN32_ERROR(code as u32).to_hresult().into(),
            None if error.kind() == std::io::ErrorKind::NotFound => Self::NotFound,
            None => Self::System(0),
        }
    }
}
