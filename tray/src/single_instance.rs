use std::ptr;

use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};

const HANDOVER_TIMEOUT_MS: u32 = 3000;

pub fn acquire() -> bool {
    let name: Vec<u16> = "Local\\ViaDNS-Tray\0".encode_utf16().collect();
    unsafe {
        let mutex = CreateMutexW(ptr::null(), 0, name.as_ptr());
        mutex.is_null() || WaitForSingleObject(mutex, HANDOVER_TIMEOUT_MS) != WAIT_TIMEOUT
    }
}
