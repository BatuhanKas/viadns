use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(target_os = "windows")]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(target_os = "windows")]
const TRAY_VALUE: &str = "viadns-tray";

// Windows limits the length of a command line, and anything longer is not an address anyway.
#[cfg(target_os = "windows")]
const MAX_ADDRESS_LEN: usize = 4096;

const UPDATE_CHECK_RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(30),
];

#[derive(Debug, PartialEq, Eq)]
pub enum UpdateCheck {
    Available(String),
    UpToDate,
    Failed,
}

/// What `viadns verify` found out, as opposed to viadns merely running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protection {
    Protected,
    Blocked,
    Offline,
    Unknown,
}

impl Protection {
    pub fn describe(self) -> &'static str {
        match self {
            Self::Protected => "Protected",
            Self::Blocked => "On, but blocked sites do not open",
            Self::Offline => "On, but there is no internet",
            Self::Unknown => "On",
        }
    }
}

pub struct DaemonController {
    binary: PathBuf,
    child: Option<Child>,
    protecting: bool,
    pub global_bypass: bool,
}

impl DaemonController {
    pub fn new() -> Result<Self, String> {
        let binary = find_viadns_binary()
            .ok_or_else(|| "viadns binary not found next to viadns-tray or in PATH".to_string())?;
        Ok(Self {
            binary,
            child: None,
            protecting: false,
            global_bypass: true,
        })
    }

    pub fn is_running(&mut self) -> bool {
        self.has_process() && self.protecting
    }

    /// Also true after `stop`, while viadns only relays connections.
    pub fn has_process(&mut self) -> bool {
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(None) => return true,
                _ => self.child = None,
            }
        }
        false
    }

    pub fn start(&mut self) -> Result<(), String> {
        if self.is_running() {
            return Ok(());
        }
        self.shut_down();

        let mut cmd = hidden_command(&self.binary);
        cmd.args(["--system-proxy", "--control-stdin"]);
        if !self.global_bypass {
            cmd.arg("--selective");
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(fs::File::create(error_log_path()).map_or_else(|_| Stdio::null(), Stdio::from));

        let child = cmd
            .spawn()
            .map_err(|e| format!("failed to start viadns: {e}"))?;
        self.child = Some(child);
        self.protecting = true;
        Ok(())
    }

    /// Why the last viadns process ended on its own.
    pub fn exit_reason(&self) -> String {
        summarize_error(&fs::read_to_string(error_log_path()).unwrap_or_default())
    }

    /// Turns protection off. viadns keeps relaying for apps that still use the proxy address.
    pub fn stop(&mut self) {
        self.protecting = false;
        let stdin = self.child.as_mut().and_then(|child| child.stdin.as_mut());
        if stdin.is_none_or(|stdin| stdin.write_all(b"stop\n").is_err()) {
            self.shut_down();
        }
    }

    pub fn shut_down(&mut self) {
        self.protecting = false;
        let Some(mut child) = self.child.take() else {
            return;
        };

        // Closing stdin makes viadns restore the system proxy and exit.
        drop(child.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.restore_proxy();
        let _ = child.kill();
        let _ = child.wait();
    }

    /// Undoes a system proxy left behind by a viadns that died. Does nothing while one is running.
    pub fn recover(&self) {
        let _ = hidden_command(&self.binary)
            .arg("recover")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    pub fn restore_proxy(&self) -> Result<(), String> {
        let status = hidden_command(&self.binary)
            .arg("proxy-off")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("failed to run proxy-off: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("proxy-off exited with {status}"))
        }
    }

    #[cfg(target_os = "linux")]
    pub fn is_service_installed(&self) -> bool {
        autostart_entry_path().is_some_and(|path| path.exists())
            || self.is_daemon_service_installed()
    }

    // Autostarts the tray, which then starts viadns, so the icon is there after login.
    #[cfg(target_os = "linux")]
    pub fn set_service_installed(&self, enable: bool) -> Result<(), String> {
        // Older versions autostarted viadns alone through systemd.
        if self.is_daemon_service_installed() {
            let _ = hidden_command(&self.binary)
                .args(["service", "uninstall"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }

        let path = autostart_entry_path().ok_or("HOME is not set")?;
        if enable {
            let exe = env::current_exe().map_err(|e| e.to_string())?;
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            fs::write(&path, autostart_entry(&exe, self.global_bypass)).map_err(|e| e.to_string())
        } else if path.exists() {
            fs::remove_file(&path).map_err(|e| e.to_string())
        } else {
            Ok(())
        }
    }

    #[cfg(not(target_os = "windows"))]
    fn is_daemon_service_installed(&self) -> bool {
        let Ok(output) = hidden_command(&self.binary)
            .args(["service", "status"])
            .output()
        else {
            return false;
        };
        let text = String::from_utf8_lossy(&output.stdout);
        text.contains("installed=true")
    }

    #[cfg(target_os = "macos")]
    pub fn is_service_installed(&self) -> bool {
        self.is_daemon_service_installed()
    }

    #[cfg(target_os = "macos")]
    pub fn set_service_installed(&self, enable: bool) -> Result<(), String> {
        let mut cmd = hidden_command(&self.binary);
        if enable {
            cmd.args(["service", "install", "--", "--system-proxy"]);
            if !self.global_bypass {
                cmd.arg("--selective");
            }
        } else {
            cmd.args(["service", "uninstall"]);
        }
        let status = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("failed to toggle service: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("service command exited with {status}"))
        }
    }

    #[cfg(target_os = "windows")]
    pub fn is_service_installed(&self) -> bool {
        hidden_command(Path::new("reg"))
            .args(["query", RUN_KEY, "/v", TRAY_VALUE])
            .output()
            .map(|out| out.status.success())
            .unwrap_or(false)
    }

    #[cfg(target_os = "windows")]
    pub fn set_service_installed(&self, enable: bool) -> Result<(), String> {
        let _ = hidden_command(&self.binary)
            .args(["service", "uninstall"])
            .status();

        let mut cmd = hidden_command(Path::new("reg"));
        if enable {
            let exe = env::current_exe().map_err(|e| e.to_string())?;
            let mut value = format!("\"{}\" --autostart", exe.display());
            if !self.global_bypass {
                value.push_str(" --selective");
            }
            cmd.args(["add", RUN_KEY, "/v", TRAY_VALUE, "/t", "REG_SZ", "/d"])
                .arg(value)
                .arg("/f");
        } else {
            if !self.is_service_installed() {
                return Ok(());
            }
            cmd.args(["delete", RUN_KEY, "/v", TRAY_VALUE, "/f"]);
        }

        let status = cmd
            .status()
            .map_err(|e| format!("failed to toggle auto-start: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("reg exited with {status}"))
        }
    }

    pub fn spawn_verify(&self) -> std::sync::mpsc::Receiver<Protection> {
        let (tx, rx) = std::sync::mpsc::channel();
        let binary = self.binary.clone();
        std::thread::spawn(move || {
            let result = hidden_command(&binary)
                .arg("verify")
                .stdin(Stdio::null())
                .output()
                .map_or(Protection::Unknown, |out| {
                    parse_protection(&String::from_utf8_lossy(&out.stdout))
                });
            let _ = tx.send(result);
        });
        rx
    }

    pub fn excluded_sites(&self) -> Vec<String> {
        self.run_command(&["exclude", "list"])
            .map(|sites| sites.lines().map(ToOwned::to_owned).collect())
            .unwrap_or_default()
    }

    /// `action` is `add` or `remove`. Returns the site as viadns understood it.
    pub fn change_excluded_site(&self, action: &str, site: &str) -> Result<String, String> {
        self.run_command(&["exclude", action, "--", site])
    }

    /// Sends the text of the report. This takes a few seconds, because viadns also tests the
    /// network for it.
    #[cfg(target_os = "windows")]
    pub fn spawn_report(
        &self,
        mut details: String,
    ) -> std::sync::mpsc::Receiver<Result<String, String>> {
        self.spawn_command(move || {
            let conflicts = crate::conflict_removal::find();
            if !conflicts.is_empty() {
                details = format!("Other programs: {}\n\n{details}", conflicts.join(", "));
            }
            vec!["report".to_string(), "--details".to_string(), details]
        })
    }

    /// Opens the report as a prefilled GitHub issue.
    #[cfg(not(target_os = "windows"))]
    pub fn spawn_report(
        &self,
        details: String,
    ) -> std::sync::mpsc::Receiver<Result<String, String>> {
        self.spawn_command(move || {
            vec![
                "report".to_string(),
                "--open".to_string(),
                "--details".to_string(),
                details,
            ]
        })
    }

    /// Sends the report to the developer, exactly as the user saw it.
    #[cfg(target_os = "windows")]
    pub fn spawn_send_report(
        &self,
        report: String,
    ) -> std::sync::mpsc::Receiver<Result<String, String>> {
        self.spawn_command(move || vec!["report".to_string(), "--send".to_string(), report])
    }

    pub fn open_star_page(&self) -> Result<String, String> {
        self.run_command(&["star"])
    }

    /// Counts a start that made blocked sites open. True at most once, also across updates.
    #[cfg(target_os = "windows")]
    pub fn is_star_question_due(&self) -> bool {
        self.run_command(&["star", "--count-success"])
            .is_ok_and(|answer| answer == "ask")
    }

    fn run_command(&self, args: &[&str]) -> Result<String, String> {
        run_viadns(&self.binary, args)
    }

    fn spawn_command(
        &self,
        make_args: impl FnOnce() -> Vec<String> + Send + 'static,
    ) -> std::sync::mpsc::Receiver<Result<String, String>> {
        let (tx, rx) = std::sync::mpsc::channel();
        let binary = self.binary.clone();
        std::thread::spawn(move || {
            let _ = tx.send(run_viadns(&binary, &make_args()));
        });
        rx
    }

    /// `wait_for_network` keeps retrying, because at login the network is often not up yet.
    pub fn spawn_update_check(
        &self,
        wait_for_network: bool,
    ) -> std::sync::mpsc::Receiver<UpdateCheck> {
        let (tx, rx) = std::sync::mpsc::channel();
        let binary = self.binary.clone();
        std::thread::spawn(move || {
            let check = || {
                hidden_command(&binary)
                    .args(["update", "--check"])
                    .output()
                    .map_or(UpdateCheck::Failed, |out| {
                        parse_update_check(&String::from_utf8_lossy(&out.stdout))
                    })
            };
            let mut result = check();
            if wait_for_network {
                for delay in UPDATE_CHECK_RETRY_DELAYS {
                    if result != UpdateCheck::Failed {
                        break;
                    }
                    std::thread::sleep(delay);
                    result = check();
                }
            }
            let _ = tx.send(result);
        });
        rx
    }

    /// Sends the explanation to show, or nothing if the text is not a site address.
    #[cfg(target_os = "windows")]
    pub fn spawn_site_check(&self, text: String) -> std::sync::mpsc::Receiver<Option<String>> {
        let (tx, rx) = std::sync::mpsc::channel();
        let binary = self.binary.clone();
        std::thread::spawn(move || {
            let result = Some(text)
                .filter(|text| text.len() <= MAX_ADDRESS_LEN)
                .and_then(|text| {
                    hidden_command(&binary)
                        .args(["check", "--", text.trim()])
                        .output()
                        .ok()
                })
                .filter(|out| out.status.success())
                .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string());
            let _ = tx.send(result);
        });
        rx
    }

    pub fn install_update_and_relaunch(&mut self) -> Result<(), String> {
        // Resolved before updating: Linux reports a "(deleted)" path once the binary is replaced.
        let tray_exe =
            env::current_exe().map_err(|e| format!("failed to locate viadns-tray: {e}"))?;
        let was_running = self.is_running();
        self.shut_down();

        let result = self
            .install_update()
            .and_then(|()| self.relaunch_tray(&tray_exe, was_running));
        if result.is_err() && was_running {
            let _ = self.start();
        }
        result
    }

    // The tray relaunches itself instead of passing --relaunch: a tray spawned by the updater
    // would inherit its output pipes on Windows and block output() below indefinitely.
    fn install_update(&self) -> Result<(), String> {
        let output = hidden_command(&self.binary)
            .arg("update")
            .output()
            .map_err(|e| format!("failed to run updater: {e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(format!("update failed: {}", stderr.trim()))
        }
    }

    fn relaunch_tray(&self, tray_exe: &Path, start_daemon: bool) -> Result<(), String> {
        let mut cmd = Command::new(tray_exe);
        if start_daemon {
            cmd.arg("--autostart");
        }
        if !self.global_bypass {
            cmd.arg("--selective");
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("updated, but failed to relaunch viadns-tray: {e}"))
    }

    pub fn run_doctor_to_file(&self) -> Result<PathBuf, String> {
        let output = hidden_command(&self.binary)
            .arg("doctor")
            .output()
            .map_err(|e| format!("failed to run doctor: {e}"))?;

        let mut content = String::new();
        content.push_str(&String::from_utf8_lossy(&output.stdout));
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !stderr.trim().is_empty() {
            content.push('\n');
            content.push_str(&stderr);
        }

        let path = env::temp_dir().join("viadns-doctor.txt");
        fs::write(&path, content).map_err(|e| format!("failed to write doctor report: {e}"))?;
        open_file_in_os(&path);
        Ok(path)
    }
}

impl Drop for DaemonController {
    fn drop(&mut self) {
        self.shut_down();
    }
}

fn run_viadns(binary: &Path, args: &[impl AsRef<OsStr>]) -> Result<String, String> {
    let output = hidden_command(binary)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("failed to run viadns: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        Err(summarize_error(&String::from_utf8_lossy(&output.stderr)))
    }
}

fn error_log_path() -> PathBuf {
    env::temp_dir().join("viadns-error.log")
}

#[cfg(target_os = "linux")]
fn autostart_entry_path() -> Option<PathBuf> {
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(config.join("autostart").join("viadns-tray.desktop"))
}

#[cfg(any(target_os = "linux", test))]
fn autostart_entry(exe: &Path, global_bypass: bool) -> String {
    let selective = if global_bypass { "" } else { " --selective" };
    format!(
        "[Desktop Entry]\n\
Type=Application\n\
Name=ViaDNS\n\
Icon=viadns\n\
Exec=\"{}\" --autostart{selective}\n\
Terminal=false\n",
        exe.display()
    )
}

fn parse_protection(stdout: &str) -> Protection {
    match stdout.trim() {
        "protected" => Protection::Protected,
        "blocked" => Protection::Blocked,
        "offline" => Protection::Offline,
        _ => Protection::Unknown,
    }
}

fn parse_update_check(stdout: &str) -> UpdateCheck {
    let latest = stdout
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix("latest="));
    match latest {
        Some(version) if stdout.contains("update_available=true") => {
            UpdateCheck::Available(version.to_owned())
        }
        Some(_) => UpdateCheck::UpToDate,
        None => UpdateCheck::Failed,
    }
}

/// Turns the error report of viadns into a single line.
fn summarize_error(report: &str) -> String {
    let lines: Vec<&str> = report
        .lines()
        .map(|line| line.trim().trim_start_matches("Error: "))
        .filter(|line| !line.is_empty() && *line != "Caused by:")
        .collect();
    if lines.is_empty() {
        "no error was reported".to_string()
    } else {
        lines.join(": ")
    }
}

#[cfg(target_os = "windows")]
fn hidden_command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(not(target_os = "windows"))]
fn hidden_command(program: &Path) -> Command {
    Command::new(program)
}

fn find_viadns_binary() -> Option<PathBuf> {
    let exe_name = if cfg!(target_os = "windows") {
        "viadns.exe"
    } else {
        "viadns"
    };

    if let Ok(current) = env::current_exe() {
        if let Some(dir) = current.parent() {
            let sibling = dir.join(exe_name);
            if sibling.is_file() {
                return Some(sibling);
            }
            if let Some(parent) = dir.parent() {
                let target_release = parent.join("target").join("release").join(exe_name);
                if target_release.is_file() {
                    return Some(target_release);
                }
            }
        }
    }

    if let Ok(cwd) = env::current_dir() {
        let local = cwd.join("target").join("release").join(exe_name);
        if local.is_file() {
            return Some(local);
        }
        let parent_local = cwd.join("..").join("target").join("release").join(exe_name);
        if parent_local.is_file() {
            return Some(parent_local);
        }
    }

    if let Some(paths) = env::var_os("PATH") {
        for dir in env::split_paths(&paths) {
            let candidate = dir.join(exe_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

fn open_file_in_os(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        let _ = Command::new("cmd")
            .args(["/C", "start", "", &path.to_string_lossy()])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(path).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = Command::new("xdg-open").arg(path).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_autostart_entry_for_tray() {
        let exe = Path::new("/home/a b/.local/bin/viadns-tray");
        let entry = autostart_entry(exe, true);
        assert!(entry.starts_with("[Desktop Entry]\nType=Application\n"));
        assert!(entry.contains("Exec=\"/home/a b/.local/bin/viadns-tray\" --autostart\n"));
        assert!(autostart_entry(exe, false).contains("--autostart --selective\n"));
    }

    #[test]
    fn distinguishes_update_check_results() {
        assert_eq!(
            parse_update_check("update_available=true current=1.2.6 latest=1.2.7 url=x"),
            UpdateCheck::Available("1.2.7".to_string())
        );
        assert_eq!(
            parse_update_check("update_available=false current=1.2.6 latest=1.2.6"),
            UpdateCheck::UpToDate
        );
        assert_eq!(parse_update_check(""), UpdateCheck::Failed);
    }

    #[test]
    fn summarizes_error_reports() {
        let report = "Error: cannot listen on 127.0.0.1:8080\n\nCaused by:\n    Address in use\n";
        assert_eq!(
            summarize_error(report),
            "cannot listen on 127.0.0.1:8080: Address in use"
        );
        assert_eq!(summarize_error("\n"), "no error was reported");
    }

    #[cfg(unix)]
    #[test]
    fn stop_keeps_the_process_until_shut_down() {
        use std::os::unix::fs::PermissionsExt;

        let dir = env::temp_dir().join(format!("viadns-tray-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let log = dir.join("log");
        let binary = dir.join("viadns");
        let script = format!(
            "#!/bin/sh\nwhile read -r line; do echo \"$line\"; done > '{0}'\necho exit >> '{0}'\n",
            log.display()
        );
        fs::write(&binary, script).unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
        let mut controller = DaemonController {
            binary,
            child: None,
            protecting: false,
            global_bypass: true,
        };

        controller.start().unwrap();
        assert!(controller.is_running());
        controller.stop();
        assert!(!controller.is_running());
        assert!(controller.has_process());
        controller.shut_down();
        assert!(!controller.has_process());
        assert_eq!(fs::read_to_string(&log).unwrap(), "stop\nexit\n");

        fs::remove_dir_all(&dir).unwrap();
    }
}
