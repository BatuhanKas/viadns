use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use anyhow::{anyhow, Result};

pub const SERVICE_LABEL: &str = "com.viadns.agent";

pub fn plist_path() -> Result<PathBuf> {
    let home = env::var("HOME").map_err(|_| anyhow!("HOME environment variable is not set"))?;
    Ok(PathBuf::from(home)
        .join("Library")
        .join("LaunchAgents")
        .join(format!("{SERVICE_LABEL}.plist")))
}

pub fn render_plist(binary_path: &str, args: &[String], log_path: &str) -> String {
    let mut arg_xml = format!("        <string>{}</string>\n", escape_xml(binary_path));
    for arg in args {
        arg_xml.push_str(&format!("        <string>{}</string>\n", escape_xml(arg)));
    }

    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{SERVICE_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
{arg_xml}    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>StandardOutPath</key>
    <string>{log}</string>
    <key>StandardErrorPath</key>
    <string>{log}</string>
</dict>
</plist>
"#,
        log = escape_xml(log_path)
    )
}

pub fn install(args: &[String]) -> Result<PathBuf> {
    let exe = env::current_exe()?;
    let exe_str = exe
        .to_str()
        .ok_or_else(|| anyhow!("binary path is not valid UTF-8"))?;

    let home = env::var("HOME").map_err(|_| anyhow!("HOME environment variable is not set"))?;
    let log_dir = PathBuf::from(&home).join("Library").join("Logs");
    fs::create_dir_all(&log_dir)?;
    let log_path = log_dir.join("viadns.log");
    let log_str = log_path
        .to_str()
        .ok_or_else(|| anyhow!("log path is not valid UTF-8"))?;

    let path = plist_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&path, render_plist(exe_str, args, log_str))?;

    let domain = launchctl_domain()?;
    let path_str = path
        .to_str()
        .ok_or_else(|| anyhow!("plist path is not valid UTF-8"))?;

    // Ignore bootout failure in case the service was not previously loaded.
    let _ = Command::new("launchctl")
        .args(["bootout", &domain, path_str])
        .output();

    let output = Command::new("launchctl")
        .args(["bootstrap", &domain, path_str])
        .output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("launchctl bootstrap failed: {}", stderr.trim()));
    }

    Ok(path)
}

pub fn uninstall() -> Result<()> {
    let path = plist_path()?;
    let domain = launchctl_domain()?;
    if let Some(path_str) = path.to_str() {
        let _ = Command::new("launchctl")
            .args(["bootout", &domain, path_str])
            .output();
    }
    if path.exists() {
        fs::remove_file(&path)?;
    }
    Ok(())
}

pub fn status() -> Result<String> {
    let path = plist_path()?;
    let installed = path.exists();
    let output = Command::new("launchctl")
        .args([
            "print",
            &format!("{}/{}", launchctl_domain()?, SERVICE_LABEL),
        ])
        .output()?;

    if output.status.success() {
        Ok(format!(
            "installed={} ({}) state=loaded",
            installed,
            path.display()
        ))
    } else {
        Ok(format!(
            "installed={} ({}) state=not-loaded",
            installed,
            path.display()
        ))
    }
}

fn launchctl_domain() -> Result<String> {
    let output = Command::new("id").arg("-u").output()?;
    if !output.status.success() {
        return Err(anyhow!("failed to determine current uid"));
    }
    let uid = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok(format!("gui/{uid}"))
}

fn escape_xml(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_valid_launchd_plist() {
        let args = vec!["--system-proxy".to_string(), "--bypass-all".to_string()];
        let plist = render_plist("/usr/local/bin/viadns", &args, "/tmp/viadns.log");
        assert!(plist.contains(&format!("<string>{SERVICE_LABEL}</string>")));
        assert!(plist.contains("<string>/usr/local/bin/viadns</string>"));
        assert!(plist.contains("<string>--system-proxy</string>"));
        assert!(plist.contains("<string>--bypass-all</string>"));
        assert!(plist.contains("<key>KeepAlive</key>"));
    }
}
