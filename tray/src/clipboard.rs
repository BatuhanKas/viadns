use std::env;
use std::io::{self, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::ptr;
use std::slice;

use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;

pub fn read_text() -> Option<String> {
    // SAFETY: the clipboard is closed again whenever opening it succeeded.
    unsafe {
        if OpenClipboard(ptr::null_mut()) == 0 {
            return None;
        }
        let text = read_open_clipboard();
        CloseClipboard();
        text
    }
}

/// # Safety
/// The calling thread must have the clipboard open.
unsafe fn read_open_clipboard() -> Option<String> {
    let handle = GetClipboardData(u32::from(CF_UNICODETEXT));
    if handle.is_null() {
        return None;
    }
    let data = GlobalLock(handle).cast::<u16>();
    if data.is_null() {
        return None;
    }
    // The size bounds the read in case another app left out the terminating NUL.
    let units = slice::from_raw_parts(data, GlobalSize(handle) / size_of::<u16>());
    let text = units.split(|&unit| unit == 0).next().unwrap_or_default();
    let text = String::from_utf16_lossy(text);
    GlobalUnlock(handle);
    Some(text)
}

/// Uses the `clip` program of Windows, because writing directly needs a window as the owner.
pub fn write_text(text: &str) -> io::Result<()> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const BYTE_ORDER_MARK: u16 = 0xFEFF;

    let root = env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let mut child = Command::new(PathBuf::from(root).join(r"System32\clip.exe"))
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .spawn()?;
    let bytes: Vec<u8> = std::iter::once(BYTE_ORDER_MARK)
        .chain(text.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(&bytes)?;
    }
    child.wait()?;
    Ok(())
}
