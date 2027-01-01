//! Recognizes other bypass programs that change the same connections as viadns.

/// A program that runs as a service, or from a window the user keeps open.
struct Tool {
    name: &'static str,
    services: &'static [&'static str],
    processes: &'static [&'static str],
}

const TOOLS: [Tool; 3] = [
    Tool {
        name: "GoodbyeDPI",
        services: &["GoodbyeDPI"],
        processes: &["goodbyedpi.exe"],
    },
    Tool {
        name: "Zapret",
        services: &["zapret", "zapret2", "winws1", "winws2"],
        processes: &["winws.exe", "winws2.exe"],
    },
    Tool {
        name: "ByeDPI",
        services: &["ByeDPI"],
        processes: &["ciadpi.exe"],
    },
];

pub const SPLITWIRE: &str = "SplitWire-Turkey";
pub const DROVER: &str = "Drover (files inside the Discord folder)";

/// People also use these on their own, so they only count as a part of SplitWire-Turkey.
const SPLITWIRE_SERVICES: [&str; 5] = [
    "wiresock-client-service",
    "WireSockConnectService",
    "WireSockAppService",
    "ProxiFyreService",
    "dnscrypt-proxy",
];
const SPLITWIRE_PROCESS: &str = "sing-box.exe";

/// The parts of the system that show which programs are there.
pub struct Snapshot {
    /// Services out of `known_services` that exist.
    pub services: Vec<&'static str>,
    /// The output of `tasklist`.
    pub processes: String,
    pub has_splitwire: bool,
    pub has_drover: bool,
}

impl Snapshot {
    /// The names of the programs that get in the way of viadns.
    pub fn conflicts(&self) -> Vec<&'static str> {
        let mut names: Vec<&str> = TOOLS
            .iter()
            .filter(|tool| {
                tool.services.iter().any(|name| self.has_service(name))
                    || tool.processes.iter().any(|name| self.is_running(name))
            })
            .map(|tool| tool.name)
            .collect();
        if self.has_drover {
            names.push(DROVER);
        }
        // Installed but switched off, it does not touch any connection.
        let is_splitwire_active = !names.is_empty()
            || SPLITWIRE_SERVICES.iter().any(|name| self.has_service(name))
            || self.is_running(SPLITWIRE_PROCESS);
        if self.has_splitwire && is_splitwire_active {
            names.insert(0, SPLITWIRE);
        }
        names
    }

    fn has_service(&self, name: &str) -> bool {
        self.services.contains(&name)
    }

    fn is_running(&self, process: &str) -> bool {
        self.processes.lines().any(|line| {
            line.split_whitespace()
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(process))
        })
    }
}

#[cfg(target_os = "windows")]
pub fn known_services() -> impl Iterator<Item = &'static str> {
    removable_services().chain(SPLITWIRE_SERVICES)
}

#[cfg(target_os = "windows")]
pub fn removable_services() -> impl Iterator<Item = &'static str> {
    TOOLS.iter().flat_map(|tool| tool.services).copied()
}

#[cfg(target_os = "windows")]
pub fn removable_processes() -> impl Iterator<Item = &'static str> {
    TOOLS.iter().flat_map(|tool| tool.processes).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(services: &[&'static str], processes: &str) -> Snapshot {
        Snapshot {
            services: services.to_vec(),
            processes: processes.to_string(),
            has_splitwire: false,
            has_drover: false,
        }
    }

    #[test]
    fn finds_nothing_on_a_clean_system() {
        let processes =
            "\nDiscord.exe   4242 Console   1   120,000 K\nviadns.exe  1 Console 1 9 K\n";
        assert!(snapshot(&[], processes).conflicts().is_empty());
    }

    #[test]
    fn finds_services_and_programs_in_a_window() {
        assert_eq!(snapshot(&["GoodbyeDPI"], "").conflicts(), ["GoodbyeDPI"]);
        assert_eq!(snapshot(&["winws2"], "").conflicts(), ["Zapret"]);
        let processes = "GoodbyeDPI.exe   77 Console   1   3,000 K";
        assert_eq!(snapshot(&[], processes).conflicts(), ["GoodbyeDPI"]);
    }

    #[test]
    fn blames_splitwire_only_when_it_is_installed_and_active() {
        let mut snapshot = snapshot(&["dnscrypt-proxy"], "");
        assert!(snapshot.conflicts().is_empty());
        snapshot.has_splitwire = true;
        assert_eq!(snapshot.conflicts(), [SPLITWIRE]);
        snapshot.services.clear();
        assert!(snapshot.conflicts().is_empty());
        snapshot.has_drover = true;
        assert_eq!(snapshot.conflicts(), [SPLITWIRE, DROVER]);
    }

    #[test]
    fn finds_discord_files_left_behind() {
        let mut snapshot = snapshot(&[], "");
        snapshot.has_drover = true;
        assert_eq!(snapshot.conflicts(), [DROVER]);
    }
}
