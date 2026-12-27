use std::env;
use std::fs;
use std::path::PathBuf;
use std::ptr;
use std::thread;

use windows_sys::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MB_TOPMOST,
};

// Detected from the updater's leftover binary rather than a launch flag, because the previous
// version performs the relaunch and may not know about the flag.
pub fn show_if_updated() {
    let Ok(exe) = env::current_exe() else {
        return;
    };
    let previous = PathBuf::from(format!("{}.old", exe.display()));
    if !previous.exists() {
        return;
    }
    let _ = fs::remove_file(previous);

    // MessageBoxW blocks until dismissed, so it must not run on the tray's event loop thread.
    thread::spawn(|| {
        let title = wide("ViaDNS");
        let text = wide(concat!(
            "ViaDNS updated successfully (v",
            env!("CARGO_PKG_VERSION"),
            ").\n\nIt has restarted and is running in the system tray."
        ));
        // SAFETY: both strings are NUL-terminated and outlive the call; a null owner is allowed.
        unsafe {
            MessageBoxW(
                ptr::null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND | MB_TOPMOST,
            );
        }
    });
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}
