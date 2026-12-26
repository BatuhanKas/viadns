use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use anyhow::{anyhow, Result};

use super::systemd_unit::{render_unit, UNIT_NAME};

pub fn unit_path() -> Result<PathBuf> {
    let base = env::var("XDG_CONFIG_HOME")
        .or_else(|_| env::var("HOME").map(|h| format!("{h}/.config")))?;
    Ok(PathBuf::from(base)
        .join("systemd")
        .join("user")
        .join(UNIT_NAME))
}

pub fn install(args: &[String]) -> Result<PathBuf> {
    let exe = env::current_exe()?;
    let exe_str = exe
        .to_str()
        .ok_or_else(|| anyhow!("binary path is not valid UTF-8"))?;

    let path = unit_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&path, render_unit(exe_str, args))?;

    run_systemctl(&["--user", "daemon-reload"])?;
    run_systemctl(&["--user", "enable", "--now", UNIT_NAME])?;
    Ok(path)
}

pub fn uninstall() -> Result<()> {
    let _ = Command::new("systemctl")
        .args(["--user", "disable", "--now", UNIT_NAME])
        .output();
    let path = unit_path()?;
    if path.exists() {
        fs::remove_file(&path)?;
    }
    let _ = Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .output();
    Ok(())
}

pub fn status() -> Result<String> {
    let path = unit_path()?;
    let installed = path.exists();
    let output = Command::new("systemctl")
        .args(["--user", "is-active", UNIT_NAME])
        .output()?;
    let state = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let state_label = if state.is_empty() { "inactive" } else { &state };
    Ok(format!(
        "installed={} ({}) state={state_label}",
        installed,
        path.display()
    ))
}

fn run_systemctl(args: &[&str]) -> Result<()> {
    let output = Command::new("systemctl").args(args).output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("systemctl {:?} failed: {}", args, stderr.trim()));
    }
    Ok(())
}
