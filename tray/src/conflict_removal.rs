use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::mem;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Threading::{WaitForSingleObject, INFINITE};
use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY};
use winreg::RegKey;

use crate::conflicts::{
    known_services, removable_processes, removable_services, Snapshot, DROVER, SPLITWIRE,
};
use crate::dialog::wide;

pub const REMOVE_FLAG: &str = "--remove-conflicts";

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const SERVICES_KEY: &str = r"SYSTEM\CurrentControlSet\Services";
const SPLITWIRE_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{06b842bd-739c-4958-841e-b398791dfaf6}_is1";
/// The network driver of GoodbyeDPI and Zapret.
const DRIVER_SERVICES: [&str; 2] = ["WinDivert", "WinDivert14"];
const DISCORD_FOLDERS: [&str; 3] = ["Discord", "DiscordPTB", "DiscordCanary"];
/// Windows keeps a service listed for a moment after it was deleted.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(10);

/// The names of the programs that get in the way of viadns. Takes about a second.
pub fn find() -> Vec<&'static str> {
    take_snapshot().conflicts()
}

pub fn spawn_find() -> Receiver<Vec<&'static str>> {
    run_in_background(find)
}

/// Removes the programs and sends the message to show.
pub fn spawn_remove(found: Vec<&'static str>) -> Receiver<String> {
    run_in_background(move || {
        // Done here because Windows may run the elevated part as a different user.
        for folder in drover_folders() {
            let _ = remove_drover(&folder);
        }
        if take_snapshot()
            .conflicts()
            .iter()
            .any(|name| *name != DROVER)
        {
            if let Err(err) = run_elevated() {
                return format!(
                    "The programs are still there, because ViaDNS did not get permission to \
                     remove them.\n\n{err}"
                );
            }
        }
        describe_result(&found, &find())
    })
}

/// Runs in a separate process with administrator rights.
pub fn remove_all() {
    let found = find();
    // Its own uninstaller also gives back the DNS settings it changed.
    if found.contains(&SPLITWIRE) {
        let _ = uninstall_splitwire();
    }
    if found.iter().any(|name| *name != DROVER) {
        for service in removable_services() {
            remove_service(service);
        }
        for process in removable_processes() {
            run("taskkill", ["/F", "/IM", process]);
        }
        for service in DRIVER_SERVICES {
            remove_service(service);
        }
    }

    let deadline = Instant::now() + SETTLE_TIMEOUT;
    while Instant::now() < deadline
        && take_snapshot()
            .conflicts()
            .iter()
            .any(|name| *name != DROVER)
    {
        thread::sleep(Duration::from_millis(500));
    }
}

fn describe_result(found: &[&str], left: &[&str]) -> String {
    let removed: Vec<&str> = found
        .iter()
        .filter(|name| !left.contains(name))
        .copied()
        .collect();
    let mut text = String::new();
    if !removed.is_empty() {
        text = format!(
            "Removed: {}\n\nRestart your computer before you open Discord or other blocked apps.",
            removed.join(", ")
        );
    }
    if !left.is_empty() {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&format!(
            "Could not be removed: {}\n\nRestart your computer and open ViaDNS to try again.",
            left.join(", ")
        ));
    }
    text
}

fn take_snapshot() -> Snapshot {
    let processes = command("tasklist")
        .arg("/NH")
        .stdout(Stdio::piped())
        .output();
    Snapshot {
        services: known_services()
            .filter(|name| open_key(&format!(r"{SERVICES_KEY}\{name}")).is_ok())
            .collect(),
        processes: processes
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
            .unwrap_or_default(),
        has_splitwire: open_key(SPLITWIRE_KEY).is_ok(),
        has_drover: !drover_folders().is_empty(),
    }
}

fn open_key(path: &str) -> io::Result<RegKey> {
    RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY)
}

fn uninstall_splitwire() -> io::Result<()> {
    let uninstaller: String = open_key(SPLITWIRE_KEY)?.get_value("UninstallString")?;
    command(uninstaller.trim_matches('"'))
        .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
        .status()
        .map(|_| ())
}

fn remove_service(name: &str) {
    run("sc", ["stop", name]);
    run("sc", ["delete", name]);
}

/// Discord folders with the files that send Discord to the proxy of another program.
fn drover_folders() -> Vec<PathBuf> {
    let Some(local) = env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
        return Vec::new();
    };
    DISCORD_FOLDERS
        .iter()
        .filter_map(|folder| fs::read_dir(local.join(folder)).ok())
        .flat_map(|versions| versions.flatten())
        .map(|version| version.path())
        .filter(|path| path.join("drover.ini").is_file())
        .collect()
}

fn remove_drover(folder: &Path) -> io::Result<()> {
    let library = folder.join("version.dll");
    if library.exists() && fs::remove_file(&library).is_err() {
        // Windows does not delete a library in use, but it lets us move it out of the way.
        fs::rename(&library, folder.join("version.dll.old"))?;
    }
    let _ = fs::remove_file(folder.join("drover.dll"));
    fs::remove_file(folder.join("drover.ini"))
}

/// Starts this program again as administrator, which makes Windows ask the user, and waits for it.
fn run_elevated() -> io::Result<()> {
    let program = wide(env::current_exe()?.as_os_str());
    let verb = wide("runas");
    let arguments = wide(REMOVE_FLAG);
    // SAFETY: the struct is plain data for which zero means "not set".
    let mut info: SHELLEXECUTEINFOW = unsafe { mem::zeroed() };
    info.cbSize = mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = verb.as_ptr();
    info.lpFile = program.as_ptr();
    info.lpParameters = arguments.as_ptr();
    // SAFETY: the strings are NUL-terminated and outlive the call, and the process handle it
    // returns is closed exactly once.
    unsafe {
        if ShellExecuteExW(&mut info) == 0 {
            return Err(io::Error::last_os_error());
        }
        if !info.hProcess.is_null() {
            WaitForSingleObject(info.hProcess, INFINITE);
            CloseHandle(info.hProcess);
        }
    }
    Ok(())
}

fn run<const N: usize>(program: &str, args: [&str; N]) {
    let _ = command(program).args(args).status();
}

fn command(program: impl AsRef<OsStr>) -> Command {
    let mut cmd = Command::new(program);
    cmd.creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

fn run_in_background<T: Send + 'static>(task: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tx, rx) = channel();
    thread::spawn(move || {
        let _ = tx.send(task());
    });
    rx
}
