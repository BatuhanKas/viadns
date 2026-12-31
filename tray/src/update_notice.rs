use std::env;
use std::fs;
use std::path::PathBuf;
use std::thread;

use windows_sys::Win32::UI::WindowsAndMessaging::MB_OK;

use crate::dialog;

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

    thread::spawn(|| {
        dialog::show(
            concat!(
                "ViaDNS updated successfully (v",
                env!("CARGO_PKG_VERSION"),
                ").\n\nIt has restarted and is running in the system tray."
            ),
            MB_OK,
        )
    });
}

pub fn show_failed(err: String) {
    thread::spawn(move || {
        dialog::show(
            &format!("ViaDNS could not be updated. You can try again from the tray menu.\n\n{err}"),
            MB_OK,
        )
    });
}
