use std::cell::Cell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, MessageBoxW, SetDlgItemTextW, SetWindowsHookExW, UnhookWindowsHookEx,
    HCBT_ACTIVATE, MB_ICONINFORMATION, MB_SETFOREGROUND, MB_TOPMOST, MESSAGEBOX_RESULT,
    MESSAGEBOX_STYLE, WH_CBT,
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

/// The id of a button and the text it gets instead of its own.
pub type ButtonName = (MESSAGEBOX_RESULT, &'static str);

thread_local! {
    static BUTTON_NAMES: Cell<&'static [ButtonName]> = const { Cell::new(&[]) };
}

/// Like `show`, with other texts on the buttons.
pub fn show_named(
    text: &str,
    buttons: MESSAGEBOX_STYLE,
    names: &'static [ButtonName],
) -> MESSAGEBOX_RESULT {
    BUTTON_NAMES.set(names);
    // A message box has no option for its button texts, so they are set when it opens.
    // SAFETY: the hook only covers this thread and is removed before it goes on.
    let hook = unsafe {
        SetWindowsHookExW(
            WH_CBT,
            Some(name_buttons),
            ptr::null_mut(),
            GetCurrentThreadId(),
        )
    };
    let choice = show(text, buttons);
    if !hook.is_null() {
        // SAFETY: the handle comes from the successful call above.
        unsafe { UnhookWindowsHookEx(hook) };
    }
    choice
}

unsafe extern "system" fn name_buttons(code: i32, window: WPARAM, details: LPARAM) -> LRESULT {
    if code == HCBT_ACTIVATE as i32 {
        for &(button, text) in BUTTON_NAMES.get() {
            // SAFETY: Windows passes the handle of the window being activated.
            unsafe { SetDlgItemTextW(window as HWND, button, wide(text).as_ptr()) };
        }
    }
    // SAFETY: passes on exactly what Windows passed in.
    unsafe { CallNextHookEx(ptr::null_mut(), code, window, details) }
}

pub fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(Some(0)).collect()
}
