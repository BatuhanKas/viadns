use std::path::PathBuf;

use anyhow::Result;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as imp;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as imp;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
use windows as imp;

pub fn install(args: &[String]) -> Result<PathBuf> {
    imp::install(args)
}

pub fn uninstall() -> Result<()> {
    imp::uninstall()
}

pub fn status() -> Result<String> {
    imp::status()
}

#[cfg(any(target_os = "linux", test))]
#[allow(dead_code)]
pub(crate) mod systemd_unit {
    pub const UNIT_NAME: &str = "viadns.service";

    pub fn render_unit(binary_path: &str, args: &[String]) -> String {
        let mut exec = quote_arg(binary_path);
        for arg in args {
            exec.push(' ');
            exec.push_str(&quote_arg(arg));
        }

        format!(
            "[Unit]\n\
Description=viadns encrypted DNS and DPI bypass proxy\n\
After=network-online.target\n\
Wants=network-online.target\n\
\n\
[Service]\n\
ExecStart={exec}\n\
Restart=on-failure\n\
RestartSec=2\n\
\n\
[Install]\n\
WantedBy=default.target\n"
        )
    }

    fn quote_arg(arg: &str) -> String {
        if arg.contains([' ', '\t', '"', '\\']) {
            let escaped = arg.replace('\\', "\\\\").replace('"', "\\\"");
            format!("\"{escaped}\"")
        } else {
            arg.to_string()
        }
    }
}

#[cfg(any(target_os = "windows", test))]
#[allow(dead_code)]
pub(crate) mod win_run {
    pub const RUN_VALUE_NAME: &str = "ViaDNS";

    pub fn format_command(binary_path: &str, args: &[String]) -> String {
        let mut cmd = quote_arg(binary_path);
        for arg in args {
            cmd.push(' ');
            cmd.push_str(&quote_arg(arg));
        }
        cmd
    }

    fn quote_arg(arg: &str) -> String {
        if arg.is_empty() || arg.contains([' ', '\t', '"']) {
            let escaped = arg.replace('"', "\\\"");
            format!("\"{escaped}\"")
        } else {
            arg.to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_valid_systemd_unit() {
        let args = vec![
            "--system-proxy".to_string(),
            "--bypass-domain".to_string(),
            "my site.com".to_string(),
        ];
        let unit = systemd_unit::render_unit("/usr/local/bin/viadns", &args);
        assert!(unit.contains(
            "ExecStart=/usr/local/bin/viadns --system-proxy --bypass-domain \"my site.com\""
        ));
        assert!(unit.contains("Restart=on-failure"));
        assert!(unit.contains("WantedBy=default.target"));
    }

    #[test]
    fn formats_windows_run_command() {
        let args = vec!["--system-proxy".to_string()];
        let cmd = win_run::format_command(r"C:\Program Files\ViaDNS\viadns.exe", &args);
        assert_eq!(
            cmd,
            r#""C:\Program Files\ViaDNS\viadns.exe" --system-proxy"#
        );
    }
}
