use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use reqwest::Url;

pub fn open(url: &Url) -> Result<()> {
    let mut command = if cfg!(target_os = "macos") {
        Command::new("open")
    } else if cfg!(target_os = "windows") {
        // Unlike `start`, this does not need the special characters of the URL to be escaped.
        let mut command = Command::new("rundll32");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else {
        Command::new("xdg-open")
    };
    command
        .arg(url.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("cannot open the browser")?;
    Ok(())
}
