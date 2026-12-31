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

/// `result` is `None` if the clipboard did not contain a site address.
pub fn show_site_result(result: Option<String>) {
    let text = result.unwrap_or_else(|| {
        "Copy the address of the site first, then choose Check Copied Site again.".to_string()
    });
    thread::spawn(move || dialog::show(&text, MB_OK));
}

fn ask(text: String, buttons: MESSAGEBOX_STYLE, accept: MESSAGEBOX_RESULT) -> Receiver<bool> {
    let (answer, receiver) = channel();
    thread::spawn(move || {
        let _ = answer.send(dialog::show(&text, buttons) == accept);
    });
    receiver
}
