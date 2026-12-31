use std::sync::mpsc::{channel, Receiver};
use std::thread;

use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDOK, IDYES, MB_OK, MB_OKCANCEL, MB_YESNO, MESSAGEBOX_RESULT, MESSAGEBOX_STYLE,
};

use crate::dialog;

/// Sends whether the user confirmed quitting.
pub fn ask_quit() -> Receiver<bool> {
    ask(
        "Quit ViaDNS?\n\nApps opened while ViaDNS was on may need to be reopened to get back online."
            .to_string(),
        MB_OKCANCEL,
        IDOK,
    )
}

/// Sends whether the user wants to install the update now.
pub fn ask_update(version: &str) -> Receiver<bool> {
    ask(
        format!(
            "Update available: v{version}\n\nYou have v{}. Do you want to update now? \
             ViaDNS will restart.\n\nIf you choose No, you can update later from the tray menu.",
            env!("CARGO_PKG_VERSION")
        ),
        MB_YESNO,
        IDYES,
    )
}

/// Shows a message without waiting for it to be closed.
pub fn notify(text: impl Into<String>) {
    let text = text.into();
    thread::spawn(move || dialog::show(&text, MB_OK));
}

fn ask(text: String, buttons: MESSAGEBOX_STYLE, accept: MESSAGEBOX_RESULT) -> Receiver<bool> {
    let (answer, receiver) = channel();
    thread::spawn(move || {
        let _ = answer.send(dialog::show(&text, buttons) == accept);
    });
    receiver
}
