use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::recovery::{self, login_repair, Record, Store};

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyState {
    pub enabled: bool,
    pub server: String,
    pub port: u16,
}

/// What the proxy of a target was before viadns changed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedProxy {
    pub target: String,
    pub previous: ProxyState,
}

pub struct ProxyGuard {
    saved: Vec<SavedProxy>,
    restored: bool,
}

impl ProxyState {
    const DISABLED: Self = Self {
        enabled: false,
        server: String::new(),
        port: 0,
    };

    pub fn points_to(&self, host: &str, port: u16) -> bool {
        self.enabled && self.server == host && self.port == port
    }
}

impl ProxyGuard {
    /// Takes over all targets. Only the first one, which is in use, has to succeed.
    pub fn enable(targets: &[String], host: &str, port: u16) -> Result<Self> {
        let store = Store::open()?;
        let _lock = store.lock()?;

        if let Some(record) = store.load() {
            let is_own = record.host == host && record.port == port;
            if !is_own && recovery::is_viadns(&record.host, record.port) {
                return Err(anyhow!("another ViaDNS is already running"));
            }
        }
        // Can fail for good, for example when the recorded network adapter was removed.
        if let Err(err) = recovery::repair(&store, Some((host, port))) {
            warn!(error = %err, "failed to repair the system proxy from the last run");
        }
        let mut saved = Vec::new();
        for (index, target) in targets.iter().enumerate() {
            match get_https_proxy(target) {
                // Never snapshot our own proxy endpoint as the restore target,
                // otherwise stopping viadns leaves the OS pointing at a closed port.
                Ok(state) => saved.push(SavedProxy {
                    target: target.clone(),
                    previous: if state.points_to(host, port) {
                        ProxyState::DISABLED
                    } else {
                        state
                    },
                }),
                Err(err) if index == 0 => return Err(err),
                Err(err) => warn!(target, error = %err, "skipping this network"),
            }
        }
        let (active, others) = saved
            .split_first()
            .ok_or_else(|| anyhow!("no network to protect"))?;

        store.save(&Record {
            host: host.to_string(),
            port,
            active: active.clone(),
            others: others.to_vec(),
        })?;
        if let Err(err) = login_repair::install() {
            warn!(error = %err, "failed to schedule the proxy repair at login");
        }
        set_https_proxy(&active.target, host, port)?;
        for SavedProxy { target, .. } in others {
            if let Err(err) = set_https_proxy(target, host, port) {
                warn!(target, error = %err, "failed to protect this network");
            }
        }
        info!(?targets, host, port, "enabled system HTTPS proxy");
        Ok(Self {
            saved,
            restored: false,
        })
    }

    pub fn restore(&mut self) {
        if self.restored {
            return;
        }
        self.restored = true;

        match recovery::finish(|| restore_all(&self.saved)) {
            Ok(()) => info!("restored system HTTPS proxy"),
            Err(err) => warn!(error = %err, "failed to restore system HTTPS proxy"),
        }
    }
}

/// Goes through all of them even if one fails, and returns the first error.
pub fn restore_all<'a>(saved: impl IntoIterator<Item = &'a SavedProxy>) -> Result<()> {
    let mut result = Ok(());
    for SavedProxy { target, previous } in saved {
        result = result.and(apply_https_proxy(target, previous));
    }
    result
}

impl Drop for ProxyGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

pub fn resolve_target(explicit: Option<&str>) -> Result<String> {
    imp::resolve_target(explicit)
}

/// Every place where the proxy has to be set. The first one is in use right now.
pub fn resolve_targets(explicit: Option<&str>) -> Result<Vec<String>> {
    #[cfg(target_os = "macos")]
    return imp::resolve_targets(explicit);
    #[cfg(not(target_os = "macos"))]
    return Ok(vec![resolve_target(explicit)?]);
}

pub fn get_https_proxy(target: &str) -> Result<ProxyState> {
    imp::get_https_proxy(target)
}

pub fn set_https_proxy(target: &str, host: &str, port: u16) -> Result<()> {
    imp::set_https_proxy(target, host, port)
}

pub fn disable_https_proxy(target: &str) -> Result<()> {
    imp::disable_https_proxy(target)
}

/// Sets the proxy to a saved state, or turns it off if there was none.
fn apply_https_proxy(target: &str, state: &ProxyState) -> Result<()> {
    if state.enabled && !state.server.is_empty() && state.port > 0 {
        set_https_proxy(target, &state.server, state.port)
    } else {
        disable_https_proxy(target)
    }
}

#[cfg(any(target_os = "windows", test))]
#[allow(dead_code)]
pub(crate) mod win_proxy {
    use super::ProxyState;
    use crate::exclusions::GAME_DOMAINS;

    pub fn parse_https_proxy(proxy_enable: bool, raw: &str) -> ProxyState {
        if !proxy_enable {
            return ProxyState {
                enabled: false,
                server: String::new(),
                port: 0,
            };
        }

        let trimmed = raw.trim();
        let entry = if trimmed.contains('=') {
            trimmed
                .split(';')
                .find_map(|part| part.trim().strip_prefix("https="))
                .unwrap_or("")
        } else {
            trimmed
        };

        if let Some((host, port_str)) = parse_host_port(entry) {
            if let Ok(port) = port_str.parse::<u16>() {
                return ProxyState {
                    enabled: true,
                    server: host.to_string(),
                    port,
                };
            }
        }

        ProxyState {
            enabled: false,
            server: String::new(),
            port: 0,
        }
    }

    pub fn upsert_https_entry(existing: &str, host: &str, port: u16) -> String {
        let bare = format!("{host}:{port}");
        let new_entry = format!("https={bare}");
        let trimmed = existing.trim();
        // Apps such as the Epic Games Launcher only understand a bare host:port value.
        if trimmed.is_empty() || trimmed == bare || trimmed == new_entry {
            return bare;
        }

        let mut parts: Vec<String> = if trimmed.contains('=') {
            trimmed
                .split(';')
                .map(str::trim)
                .filter(|p| !p.is_empty() && !p.starts_with("https="))
                .map(ToOwned::to_owned)
                .collect()
        } else {
            vec![format!("http={trimmed}"), format!("ftp={trimmed}")]
        };
        parts.push(new_entry);
        parts.join(";")
    }

    pub fn remove_https_entry(existing: &str) -> Option<String> {
        let trimmed = existing.trim();
        if trimmed.is_empty() || !trimmed.contains('=') {
            return None;
        }
        let remaining: Vec<&str> = trimmed
            .split(';')
            .map(str::trim)
            .filter(|p| !p.is_empty() && !p.starts_with("https="))
            .collect();
        if remaining.is_empty() {
            None
        } else {
            Some(remaining.join(";"))
        }
    }

    /// Windows does not let Store apps connect to this computer, so they cannot use the proxy of
    /// viadns. Nothing here is blocked, so the Microsoft Store and its sign-in go around it.
    const STORE_EXCEPTIONS: &str = "*.microsoft.com;*.s-microsoft.com;*.live.com;*.windows.com;\
        *.windowsupdate.com;*.microsoftonline.com;*.msauth.net;*.msftauth.net;*.xbox.com;\
        *.xboxlive.com";

    /// Adds everything that should never reach viadns to the exceptions of the user.
    pub fn add_exceptions(existing: &str) -> String {
        [
            remove_exceptions(existing),
            &game_exceptions(),
            STORE_EXCEPTIONS,
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(";")
    }

    /// Gives back the list as the user had it, even if it contains some of the same addresses.
    pub fn remove_exceptions(existing: &str) -> &str {
        // Version 1.2.14 only added the second part.
        let own = strip_end(existing, STORE_EXCEPTIONS);
        strip_end(own, &game_exceptions())
    }

    fn game_exceptions() -> String {
        GAME_DOMAINS
            .map(|domain| format!("{domain};*.{domain}"))
            .join(";")
    }

    fn strip_end<'a>(list: &'a str, end: &str) -> &'a str {
        list.strip_suffix(end)
            .map_or(list, |rest| rest.strip_suffix(';').unwrap_or(rest))
    }

    fn parse_host_port(entry: &str) -> Option<(&str, &str)> {
        if let Some(rest) = entry.strip_prefix('[') {
            return rest.split_once("]:");
        }
        let (host, port) = entry.rsplit_once(':')?;
        if host.is_empty() {
            return None;
        }
        Some((host, port))
    }
}

#[cfg(any(target_os = "linux", test))]
#[allow(dead_code)]
pub(crate) mod linux_proxy {
    use super::ProxyState;

    /// KDE systems often ship `gsettings` too, so the running desktop decides which comes first.
    pub fn detect_target(desktop: &str, has: impl Fn(&str) -> bool) -> Option<&'static str> {
        const GNOME: (&str, &str) = ("gsettings", "gnome");
        const KDE6: (&str, &str) = ("kwriteconfig6", "kde6");
        const KDE5: (&str, &str) = ("kwriteconfig5", "kde5");
        let order = if desktop.split(':').any(|d| d.eq_ignore_ascii_case("KDE")) {
            [KDE6, KDE5, GNOME]
        } else {
            [GNOME, KDE6, KDE5]
        };
        order
            .into_iter()
            .find(|(tool, _)| has(tool))
            .map(|(_, target)| target)
    }

    pub fn parse_gsettings_https(mode: &str, host: &str, port: &str) -> ProxyState {
        let clean_mode = strip_gsettings_quotes(mode);
        let clean_host = strip_gsettings_quotes(host);
        let parsed_port = port.trim().parse::<u16>().unwrap_or(0);
        let enabled = clean_mode == "manual" && !clean_host.is_empty() && parsed_port > 0;
        ProxyState {
            enabled,
            server: clean_host.to_string(),
            port: parsed_port,
        }
    }

    fn strip_gsettings_quotes(val: &str) -> &str {
        let s = val.trim();
        s.strip_prefix('\'')
            .and_then(|inner| inner.strip_suffix('\''))
            .unwrap_or(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_own_proxy_endpoint() {
        let own = ProxyState {
            enabled: true,
            server: "127.0.0.1".to_string(),
            port: 8080,
        };
        assert!(own.points_to("127.0.0.1", 8080));

        let other = ProxyState {
            enabled: true,
            server: "10.0.0.1".to_string(),
            port: 3128,
        };
        assert!(!other.points_to("127.0.0.1", 8080));
        assert!(!ProxyState::DISABLED.points_to("", 0));
    }

    #[test]
    fn parses_and_updates_windows_proxy_strings() {
        let state = win_proxy::parse_https_proxy(true, "http=10.0.0.1:3128;https=127.0.0.1:8080");
        assert_eq!(
            state,
            ProxyState {
                enabled: true,
                server: "127.0.0.1".to_string(),
                port: 8080,
            }
        );

        assert_eq!(win_proxy::parse_https_proxy(true, "127.0.0.1:8080"), state);
        assert!(!win_proxy::parse_https_proxy(false, "https=127.0.0.1:8080").enabled);

        for replaceable in ["", "127.0.0.1:8080", "https=127.0.0.1:8080"] {
            assert_eq!(
                win_proxy::upsert_https_entry(replaceable, "127.0.0.1", 8080),
                "127.0.0.1:8080"
            );
        }
        assert_eq!(
            win_proxy::upsert_https_entry("https=10.0.0.1:3128", "127.0.0.1", 8080),
            "https=127.0.0.1:8080"
        );
        assert_eq!(
            win_proxy::upsert_https_entry("http=10.0.0.1:3128;https=old:1", "127.0.0.1", 8080),
            "http=10.0.0.1:3128;https=127.0.0.1:8080"
        );
        assert_eq!(
            win_proxy::upsert_https_entry("10.0.0.1:3128", "127.0.0.1", 8080),
            "http=10.0.0.1:3128;ftp=10.0.0.1:3128;https=127.0.0.1:8080"
        );

        assert_eq!(win_proxy::remove_https_entry("127.0.0.1:8080"), None);
        assert_eq!(win_proxy::remove_https_entry("https=127.0.0.1:8080"), None);
        assert_eq!(
            win_proxy::remove_https_entry("http=10.0.0.1:3128;https=127.0.0.1:8080"),
            Some("http=10.0.0.1:3128".to_string())
        );
    }

    #[test]
    fn detects_linux_proxy_backend_from_desktop() {
        let detect = |desktop, tools: &[&str]| {
            linux_proxy::detect_target(desktop, |tool| tools.contains(&tool))
        };
        assert_eq!(detect("KDE", &["gsettings", "kwriteconfig6"]), Some("kde6"));
        assert_eq!(detect("KDE", &["gsettings", "kwriteconfig5"]), Some("kde5"));
        assert_eq!(detect("KDE", &["gsettings"]), Some("gnome"));
        assert_eq!(
            detect("ubuntu:GNOME", &["gsettings", "kwriteconfig6"]),
            Some("gnome")
        );
        assert_eq!(detect("", &["kwriteconfig5"]), Some("kde5"));
        assert_eq!(detect("KDE", &[]), None);
    }

    #[test]
    fn parses_gsettings_https_output() {
        assert_eq!(
            linux_proxy::parse_gsettings_https("'manual'\n", "'127.0.0.1'\n", "8080\n"),
            ProxyState {
                enabled: true,
                server: "127.0.0.1".to_string(),
                port: 8080,
            }
        );
        assert!(!linux_proxy::parse_gsettings_https("'none'", "'127.0.0.1'", "8080").enabled);
    }

    #[test]
    fn adds_exceptions_once_and_gives_back_the_list_of_the_user() {
        for own in ["", "localhost;<local>", "*.live.com;*.xboxlive.com"] {
            let added = win_proxy::add_exceptions(own);
            assert!(added.starts_with(own));
            assert!(added.contains("*.microsoft.com;") && !added.contains(char::is_whitespace));
            assert!(added.contains(";*.riotgames.com;") && added.contains("s.team;*.s.team;"));
            assert_eq!(win_proxy::add_exceptions(&added), added);
            assert_eq!(win_proxy::remove_exceptions(&added), own);
            assert_eq!(win_proxy::remove_exceptions(own), own);
        }
        let (_, of_version_1_2_14) = win_proxy::add_exceptions("")
            .split_once("counter-strike.net;*.counter-strike.net;")
            .map(|(games, store)| (games.to_string(), format!("<local>;{store}")))
            .unwrap();
        assert_eq!(win_proxy::remove_exceptions(&of_version_1_2_14), "<local>");
    }
}
