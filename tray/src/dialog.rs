use std::ptr;

use windows_sys::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, MB_ICONINFORMATION, MB_SETFOREGROUND, MB_TOPMOST, MESSAGEBOX_RESULT,
    MESSAGEBOX_STYLE,
};

/// Blocks until dismissed, so it must not run on the tray's event loop thread.
pub fn show(text: &str, buttons: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let title = wide("ViaDNS");
    let text = wide(text);
    // SAFETY: both strings are NUL-terminated and outlive the call; a null owner is allowed.
    unsafe {
        MessageBoxW(
            ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            buttons | MB_ICONINFORMATION | MB_SETFOREGROUND | MB_TOPMOST,
        )
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}
