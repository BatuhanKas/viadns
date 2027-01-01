use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, MessageBoxW, SetDlgItemTextW, SetWindowsHookExW, UnhookWindowsHookEx,
    HCBT_ACTIVATE, IDNO, IDYES, MB_ICONINFORMATION, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO,
    MESSAGEBOX_RESULT, MESSAGEBOX_STYLE, WH_CBT,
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

/// Asks with the buttons "Remove" and "Not Now". Returns whether the user chose Remove.
pub fn confirm_removal(text: &str) -> bool {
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
    let choice = show(text, MB_YESNO);
    if !hook.is_null() {
        // SAFETY: the handle comes from the successful call above.
        unsafe { UnhookWindowsHookEx(hook) };
    }
    choice == IDYES
}

unsafe extern "system" fn name_buttons(code: i32, window: WPARAM, details: LPARAM) -> LRESULT {
    if code == HCBT_ACTIVATE as i32 {
        for (button, text) in [(IDYES, "Remove"), (IDNO, "Not Now")] {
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
