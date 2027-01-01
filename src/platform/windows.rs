use std::ptr;

use anyhow::Result;
use windows_sys::Win32::Networking::WinInet::{
    InternetSetOptionW, INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED,
};
use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

use super::win_proxy::{
    add_store_exceptions, parse_https_proxy, remove_https_entry, remove_store_exceptions,
    upsert_https_entry,
};
use super::ProxyState;

const INTERNET_SETTINGS_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
/// The address of a setup script. Windows and browsers prefer it over the proxy of viadns.
const SCRIPT_VALUE: &str = "AutoConfigURL";
/// Keeps the setup script of the user while viadns is on, also if viadns dies.
const SAVED_KEY: &str = r"Software\ViaDNS";
const VIADNS_HOST: &str = "127.0.0.1";
const PROXY_OVERRIDE_DEFAULT: &str = "localhost;127.*;10.*;172.16.*;192.168.*;<local>";

pub fn resolve_target(explicit: Option<&str>) -> Result<String> {
    Ok(explicit.unwrap_or("wininet").to_string())
}

pub fn get_https_proxy(_target: &str) -> Result<ProxyState> {
    let key = open_settings_key()?;
    let enabled = key.get_value::<u32, _>("ProxyEnable").unwrap_or(0) != 0;
    let raw = key
        .get_value::<String, _>("ProxyServer")
        .unwrap_or_default();
    Ok(parse_https_proxy(enabled, &raw))
}

pub fn set_https_proxy(_target: &str, host: &str, port: u16) -> Result<()> {
    let key = open_settings_key()?;
    // A disabled value is a leftover that must not be merged and switched back on.
    let existing = if key.get_value::<u32, _>("ProxyEnable").unwrap_or(0) != 0 {
        key.get_value::<String, _>("ProxyServer")
            .unwrap_or_default()
    } else {
        String::new()
    };
    let updated = upsert_https_entry(&existing, host, port);
    key.set_value("ProxyServer", &updated)?;
    let exceptions = key
        .get_value::<String, _>("ProxyOverride")
        .unwrap_or_else(|_| PROXY_OVERRIDE_DEFAULT.to_string());
    // Also called to give back the proxy the user had before.
    let exceptions = if host == VIADNS_HOST {
        set_script_aside(&key)?;
        add_store_exceptions(&exceptions)
    } else {
        bring_script_back(&key)?;
        remove_store_exceptions(&exceptions).to_string()
    };
    key.set_value("ProxyOverride", &exceptions)?;
    key.set_value("ProxyEnable", &1u32)?;
    notify_wininet();
    Ok(())
}

pub fn disable_https_proxy(_target: &str) -> Result<()> {
    let key = open_settings_key()?;
    let existing = key
        .get_value::<String, _>("ProxyServer")
        .unwrap_or_default();
    match remove_https_entry(&existing) {
        Some(remaining) => {
            key.set_value("ProxyServer", &remaining)?;
        }
        None => {
            let _ = key.delete_value("ProxyServer");
            key.set_value("ProxyEnable", &0u32)?;
        }
    }
    bring_script_back(&key)?;
    if let Ok(exceptions) = key.get_value::<String, _>("ProxyOverride") {
        let own = remove_store_exceptions(&exceptions).to_string();
        key.set_value("ProxyOverride", &own)?;
    }
    notify_wininet();
    Ok(())
}

fn set_script_aside(settings: &RegKey) -> Result<()> {
    let script: String = settings.get_value(SCRIPT_VALUE).unwrap_or_default();
    if !script.is_empty() {
        let (saved, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(SAVED_KEY)?;
        saved.set_value(SCRIPT_VALUE, &script)?;
        settings.delete_value(SCRIPT_VALUE)?;
    }
    Ok(())
}

fn bring_script_back(settings: &RegKey) -> Result<()> {
    let (saved, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(SAVED_KEY)?;
    let Ok(script) = saved.get_value::<String, _>(SCRIPT_VALUE) else {
        return Ok(());
    };
    // A script that was set while viadns was on is newer.
    if settings.get_value::<String, _>(SCRIPT_VALUE).is_err() {
        settings.set_value(SCRIPT_VALUE, &script)?;
    }
    saved.delete_value(SCRIPT_VALUE)?;
    Ok(())
}

fn open_settings_key() -> Result<RegKey> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    Ok(hkcu.open_subkey_with_flags(
        INTERNET_SETTINGS_KEY,
        winreg::enums::KEY_READ | winreg::enums::KEY_WRITE,
    )?)
}

fn notify_wininet() {
    // SAFETY: InternetSetOptionW accepts NULL handle and zero buffer length for global refresh options.
    unsafe {
        InternetSetOptionW(
            ptr::null_mut(),
            INTERNET_OPTION_SETTINGS_CHANGED,
            ptr::null(),
            0,
        );
        InternetSetOptionW(ptr::null_mut(), INTERNET_OPTION_REFRESH, ptr::null(), 0);
    }
}
