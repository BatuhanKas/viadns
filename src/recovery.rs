//! Undoes the system proxy change when viadns died before it could, such as after a power loss.

use std::env;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::iter;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use tracing::info;

use crate::platform::{self, SavedProxy};
use crate::proxy::METHOD_NOT_ALLOWED;

const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
const ANSWER_TIMEOUT: Duration = Duration::from_secs(2);

/// Written before the system proxy is changed and deleted once it is restored.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub host: String,
    pub port: u16,
    /// Flattened because versions up to 1.2.9 only stored this one.
    #[serde(flatten)]
    pub active: SavedProxy,
    #[serde(default)]
    pub others: Vec<SavedProxy>,
}

impl Record {
    /// The targets that still use the proxy address of this record.
    fn in_use(&self) -> Vec<&SavedProxy> {
        iter::once(&self.active)
            .chain(&self.others)
            .filter(|saved| {
                // Fails for a network adapter that was removed since.
                platform::get_https_proxy(&saved.target)
                    .is_ok_and(|state| state.points_to(&self.host, self.port))
            })
            .collect()
    }
}

pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn open() -> Result<Self> {
        let dir = state_dir().ok_or_else(|| anyhow!("no home directory"))?;
        Self::at(dir)
    }

    fn at(dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&dir)
            .with_context(|| format!("cannot create state directory {}", dir.display()))?;
        Ok(Self { dir })
    }

    /// Held while the system proxy and the record change together, so that a repair at login
    /// cannot undo what a viadns starting at the same moment is setting up.
    pub fn lock(&self) -> Result<File> {
        let file = File::create(self.dir.join("proxy.lock"))?;
        file.lock()?;
        Ok(file)
    }

    pub fn load(&self) -> Option<Record> {
        serde_json::from_slice(&fs::read(self.record_path()).ok()?).ok()
    }

    pub fn save(&self, record: &Record) -> Result<()> {
        let mut file = File::create(self.record_path())?;
        file.write_all(&serde_json::to_vec(record)?)?;
        // The record is for sudden power loss, so it cannot stay in the write cache.
        file.sync_all()?;
        Ok(())
    }

    pub fn clear(&self) -> Result<()> {
        match fs::remove_file(self.record_path()) {
            Err(err) if err.kind() != ErrorKind::NotFound => Err(err.into()),
            _ => Ok(()),
        }
    }

    fn record_path(&self) -> PathBuf {
        self.dir.join("proxy.json")
    }
}

/// Restores the system proxy if it still points at a viadns that is gone.
pub fn recover() -> Result<()> {
    let store = Store::open()?;
    let _lock = store.lock()?;
    repair(&store, None)
}

/// The caller must hold the lock. `own` is the address the calling viadns has just bound, so
/// anything else that used it before is gone.
pub fn repair(store: &Store, own: Option<(&str, u16)>) -> Result<()> {
    let Some(record) = store.load() else {
        return Ok(());
    };
    let left_behind = record.in_use();
    if !left_behind.is_empty() {
        let endpoint = (record.host.as_str(), record.port);
        if own != Some(endpoint) && is_viadns(&record.host, record.port) {
            return Ok(());
        }
        platform::restore_all(left_behind)?;
        info!("repaired system proxy left behind by viadns");
    }
    login_repair::remove();
    store.clear()
}

/// Runs a change that takes viadns out of the system proxy, then forgets the record. A broken
/// state directory must not keep the change from happening.
pub fn finish(change: impl FnOnce() -> Result<()>) -> Result<()> {
    let store = Store::open();
    let _lock = store.as_ref().ok().and_then(|store| store.lock().ok());
    change()?;
    login_repair::remove();
    store?.clear()
}

/// Turns the proxy off on request, including the other networks viadns took over.
pub fn turn_off(target: &str) -> Result<()> {
    finish(|| {
        if let Some(record) = Store::open().ok().and_then(|store| store.load()) {
            platform::restore_all(record.in_use())?;
        }
        platform::disable_https_proxy(target)
    })
}

/// Asks whatever listens there instead of only connecting, because another program may have taken
/// the port of a viadns that died. Every version gives the same answer to an unknown method.
pub fn is_viadns(host: &str, port: u16) -> bool {
    (host, port).to_socket_addrs().is_ok_and(|mut addrs| {
        addrs.any(|addr| {
            let Ok(mut stream) = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) else {
                return false;
            };
            let mut reply = vec![0; METHOD_NOT_ALLOWED.len()];
            let answer = stream
                .set_read_timeout(Some(ANSWER_TIMEOUT))
                .and_then(|()| stream.write_all(b"VIADNS / HTTP/1.1\r\n\r\n"))
                .and_then(|()| stream.read_exact(&mut reply));
            match answer {
                Ok(()) => reply == METHOD_NOT_ALLOWED,
                // Probably a busy viadns. Taking it for dead would turn its protection off.
                Err(err) => matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
            }
        })
    })
}

pub fn state_dir() -> Option<PathBuf> {
    let from_env = |name| env::var_os(name).map(PathBuf::from);
    if cfg!(target_os = "windows") {
        Some(from_env("LOCALAPPDATA")?.join("ViaDNS"))
    } else if cfg!(target_os = "macos") {
        Some(from_env("HOME")?.join("Library/Application Support/ViaDNS"))
    } else {
        let base =
            from_env("XDG_STATE_HOME").or_else(|| Some(from_env("HOME")?.join(".local/state")))?;
        Some(base.join("viadns"))
    }
}

/// Runs `recover` at the next login, for users who do not start viadns automatically.
#[cfg(target_os = "windows")]
pub mod login_repair {
    use std::env;

    use anyhow::Result;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_WRITE};
    use winreg::RegKey;

    // Windows deletes RunOnce entries when it runs them.
    const RUN_ONCE_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\RunOnce";
    const VALUE_NAME: &str = "ViaDNSRepair";

    pub fn install() -> Result<()> {
        let exe = env::current_exe()?;
        // The tray has no console window that would flash at login.
        let tray = exe.with_file_name("viadns-tray.exe");
        let command = if tray.is_file() {
            format!("\"{}\" --recover", tray.display())
        } else {
            format!("\"{}\" recover", exe.display())
        };
        let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_ONCE_KEY)?;
        key.set_value(VALUE_NAME, &command)?;
        Ok(())
    }

    pub fn remove() {
        if let Ok(key) =
            RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN_ONCE_KEY, KEY_WRITE)
        {
            let _ = key.delete_value(VALUE_NAME);
        }
    }
}

#[cfg(target_os = "linux")]
pub mod login_repair {
    use std::env;
    use std::fs;
    use std::path::PathBuf;

    use anyhow::{anyhow, Result};

    pub fn install() -> Result<()> {
        let path = entry_path().ok_or_else(|| anyhow!("HOME is not set"))?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let exe = env::current_exe()?;
        fs::write(
            path,
            format!(
                "[Desktop Entry]\nType=Application\nName=ViaDNS connection repair\n\
                 Exec=\"{}\" recover\nNoDisplay=true\nTerminal=false\n",
                exe.display()
            ),
        )?;
        Ok(())
    }

    pub fn remove() {
        if let Some(path) = entry_path() {
            let _ = fs::remove_file(path);
        }
    }

    fn entry_path() -> Option<PathBuf> {
        let config = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
        Some(config.join("autostart").join("viadns-repair.desktop"))
    }
}

/// macOS shows a "Background Items Added" alert for every new login item, so there the repair
/// only runs when the app opens.
#[cfg(target_os = "macos")]
pub mod login_repair {
    pub fn install() -> anyhow::Result<()> {
        Ok(())
    }

    pub fn remove() {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::ProxyState;

    #[test]
    fn stores_and_clears_the_previous_proxy() {
        let dir = env::temp_dir().join(format!("viadns-recovery-{}", std::process::id()));
        let store = Store::at(dir.clone()).unwrap();
        let saved = |target: &str| SavedProxy {
            target: target.to_string(),
            previous: ProxyState {
                enabled: true,
                server: "10.0.0.9".to_string(),
                port: 3128,
            },
        };
        let record = Record {
            host: "127.0.0.1".to_string(),
            port: 8080,
            active: saved("Wi-Fi"),
            others: vec![saved("Ethernet")],
        };

        assert_eq!(store.load(), None);
        store.save(&record).unwrap();
        assert_eq!(store.load(), Some(record));
        store.clear().unwrap();
        store.clear().unwrap();
        assert_eq!(store.load(), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reads_records_of_older_versions() {
        let old = r#"{"target":"Wi-Fi","host":"127.0.0.1","port":8080,
            "previous":{"enabled":false,"server":"","port":0}}"#;
        let record: Record = serde_json::from_str(old).unwrap();
        assert_eq!(record.active.target, "Wi-Fi");
        assert_eq!(record.port, 8080);
        assert!(record.others.is_empty());
    }

    #[test]
    fn recognizes_viadns_among_other_programs() {
        let serve = |reply: &'static [u8]| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 64]);
                stream.write_all(reply).unwrap();
            });
            port
        };
        assert!(is_viadns("127.0.0.1", serve(METHOD_NOT_ALLOWED)));
        assert!(!is_viadns(
            "127.0.0.1",
            serve(b"HTTP/1.1 400 Bad Request\r\n\r\n")
        ));
        assert!(!is_viadns("127.0.0.1", serve(b"")));

        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        assert!(!is_viadns("127.0.0.1", port));
    }
}
