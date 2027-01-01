use std::sync::mpsc::{channel, Receiver};
use std::thread;

use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDNO, IDOK, IDYES, MB_OK, MB_OKCANCEL, MB_YESNO, MB_YESNOCANCEL, MESSAGEBOX_RESULT,
    MESSAGEBOX_STYLE,
};

use crate::conflicts::SPLITWIRE;
use crate::dialog::{self, ButtonName};

/// Sends whether the user confirmed quitting.
pub fn ask_quit() -> Receiver<bool> {
    ask(
        "Quit ViaDNS?\n\nApps opened while ViaDNS was on may need to be reopened to get back online."
            .to_string(),
        MB_OKCANCEL,
        |choice| choice == IDOK,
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
        |choice| choice == IDYES,
    )
}

/// Sends whether the user wants to open the GitHub page.
pub fn ask_star() -> Receiver<bool> {
    ask(
        "Enjoying ViaDNS?\n\nIt is free and open source. A star on GitHub helps other people find \
         it.\n\nDo you want to open the GitHub page? ViaDNS will not ask this again."
            .to_string(),
        MB_YESNO,
        |choice| choice == IDYES,
    )
}

/// Sends whether the user wants ViaDNS to remove the programs.
pub fn ask_remove_conflicts(names: &[&str]) -> Receiver<bool> {
    let mut text = format!(
        "Another bypass program is on this computer:\n\n{}\n\nIt changes the same connections as \
         ViaDNS, so Discord and other sites may not open.\n\nDo you want ViaDNS to remove it? \
         Windows may ask for permission.",
        names.join("\n")
    );
    if names.contains(&SPLITWIRE) {
        text.push_str(
            "\n\nThe SplitWire-Turkey uninstaller also removes WireSock and sets your DNS \
             settings back to automatic.",
        );
    }
    ask_named(
        text,
        MB_YESNO,
        &[(IDYES, "Remove"), (IDNO, "Not Now")],
        |choice| choice == IDYES,
    )
}

pub enum ReportChoice {
    Send,
    Copy,
    Cancel,
}

/// Shows everything the report contains before any of it leaves the computer.
pub fn ask_report(report: &str) -> Receiver<ReportChoice> {
    ask_named(
        format!(
            "Report a problem\n\nThe report contains only this:\n\n{report}\n\n\
             Send: it goes to the developer of ViaDNS, together with the name of your internet \
             provider and your country.\n\
             Copy: you can send it to someone yourself."
        ),
        MB_YESNOCANCEL,
        &[(IDYES, "Send"), (IDNO, "Copy")],
        |choice| match choice {
            IDYES => ReportChoice::Send,
            IDNO => ReportChoice::Copy,
            _ => ReportChoice::Cancel,
        },
    )
}

/// Shows a message without waiting for it to be closed.
pub fn notify(text: impl Into<String>) {
    let text = text.into();
    thread::spawn(move || dialog::show(&text, MB_OK));
}

fn ask<T: Send + 'static>(
    text: String,
    buttons: MESSAGEBOX_STYLE,
    interpret: fn(MESSAGEBOX_RESULT) -> T,
) -> Receiver<T> {
    ask_named(text, buttons, &[], interpret)
}

fn ask_named<T: Send + 'static>(
    text: String,
    buttons: MESSAGEBOX_STYLE,
    names: &'static [ButtonName],
    interpret: fn(MESSAGEBOX_RESULT) -> T,
) -> Receiver<T> {
    let (answer, receiver) = channel();
    thread::spawn(move || {
        let _ = answer.send(interpret(dialog::show_named(&text, buttons, names)));
    });
    receiver
}
