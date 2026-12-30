use std::sync::mpsc::{channel, Receiver};
use std::thread;

use windows_sys::Win32::UI::WindowsAndMessaging::{IDOK, MB_OKCANCEL};

use crate::dialog;

/// Sends whether the user confirmed quitting.
pub fn ask() -> Receiver<bool> {
    let (answer, receiver) = channel();
    thread::spawn(move || {
        let choice = dialog::show(
            "Quit ViaDNS?\n\nApps opened while ViaDNS was on may need to be reopened to get back online.",
            MB_OKCANCEL,
        );
        let _ = answer.send(choice == IDOK);
    });
    receiver
}
