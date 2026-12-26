use std::env;
use std::path::PathBuf;

use anyhow::{anyhow, Result};
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};
use winreg::RegKey;

use super::win_run::{format_command, RUN_VALUE_NAME};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

pub fn install(args: &[String]) -> Result<PathBuf> {
    let exe = env::current_exe()?;
    let exe_str = exe
        .to_str()
        .ok_or_else(|| anyhow!("binary path is not valid UTF-8"))?;
    let cmd = format_command(exe_str, args);

    let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN_KEY, KEY_WRITE)?;
    key.set_value(RUN_VALUE_NAME, &cmd)?;
    Ok(PathBuf::from(format!(r"HKCU\{RUN_KEY}\{RUN_VALUE_NAME}")))
}

pub fn uninstall() -> Result<()> {
    let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN_KEY, KEY_WRITE)?;
    let _ = key.delete_value(RUN_VALUE_NAME);
    Ok(())
}

pub fn status() -> Result<String> {
    let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN_KEY, KEY_READ)?;
    match key.get_value::<String, _>(RUN_VALUE_NAME) {
        Ok(val) => Ok(format!(
            "installed=true (HKCU\\{RUN_KEY}\\{RUN_VALUE_NAME}) cmd={val}"
        )),
        Err(_) => Ok(format!(
            "installed=false (HKCU\\{RUN_KEY}\\{RUN_VALUE_NAME})"
        )),
    }
}
