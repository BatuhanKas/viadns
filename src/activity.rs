//! Remembers how connections went, for problem reports. Sites that always open are only counted,
//! except for Discord, so that a report does not show which sites someone visits.

use std::sync::Mutex;

const DISCORD_DOMAINS: [&str; 5] = [
    "discord.com",
    "discord.gg",
    "discordapp.com",
    "discordapp.net",
    "discord.media",
];
/// The report has to fit on the screen.
const MAX_SITES: usize = 8;
const MAX_ERROR_CHARS: usize = 60;

#[derive(Default)]
pub struct Activity(Mutex<Counts>);

#[derive(Default)]
struct Counts {
    /// The site that failed last is at the end.
    sites: Vec<Site>,
    others_opened: u32,
}

#[derive(Default)]
struct Site {
    host: String,
    opened: u32,
    failed: u32,
    last_error: String,
}

impl Activity {
    pub fn opened(&self, host: &str) {
        let Ok(mut counts) = self.0.lock() else {
            return;
        };
        let host = normalize(host);
        if let Some(site) = counts.sites.iter_mut().find(|site| site.host == host) {
            site.opened += 1;
        } else if is_discord(&host) {
            counts.add(Site {
                host,
                opened: 1,
                ..Site::default()
            });
        } else {
            counts.others_opened += 1;
        }
    }

    pub fn failed(&self, host: &str, error: &str) {
        let Ok(mut counts) = self.0.lock() else {
            return;
        };
        let host = normalize(host);
        let known = counts.sites.iter().position(|site| site.host == host);
        let mut site = match known {
            Some(index) => counts.sites.remove(index),
            None => Site {
                host,
                ..Site::default()
            },
        };
        site.failed += 1;
        site.last_error = error.chars().take(MAX_ERROR_CHARS).collect();
        counts.add(site);
    }

    pub fn summary(&self) -> String {
        let Ok(counts) = self.0.lock() else {
            return String::new();
        };
        let mut lines: Vec<String> = counts.sites.iter().rev().map(Site::describe).collect();
        if !counts.sites.iter().any(|site| is_discord(&site.host)) {
            lines.push("none to Discord".to_string());
        }
        lines.push(format!("other sites: {} opened", counts.others_opened));
        lines.join("\n")
    }
}

impl Counts {
    /// Makes room by forgetting the site that did not fail for the longest time.
    fn add(&mut self, site: Site) {
        if self.sites.len() >= MAX_SITES {
            self.sites.remove(0);
        }
        self.sites.push(site);
    }
}

impl Site {
    fn describe(&self) -> String {
        let Self {
            host,
            opened,
            failed,
            last_error,
        } = self;
        match failed {
            0 => format!("{host}: {opened} opened"),
            _ => format!("{host}: {opened} opened, {failed} failed ({last_error})"),
        }
    }
}

fn normalize(host: &str) -> String {
    host.trim_end_matches('.').to_ascii_lowercase()
}

fn is_discord(host: &str) -> bool {
    DISCORD_DOMAINS.iter().any(|domain| {
        host.strip_suffix(domain)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_sites_that_fail_but_only_counts_those_that_open() {
        let activity = Activity::default();
        assert_eq!(activity.summary(), "none to Discord\nother sites: 0 opened");
        activity.opened("Discord.com.");
        activity.opened("discord.com");
        activity.opened("private.example");
        activity.opened("notdiscord.com");
        activity.failed("blocked.example", "no answer");
        activity.opened("blocked.example");
        activity.failed("updates.discord.com", &"reset ".repeat(50));
        let summary = activity.summary();
        let lines: Vec<&str> = summary.lines().collect();
        assert!(lines[0].starts_with("updates.discord.com: 0 opened, 1 failed (reset reset"));
        assert!(lines[0].len() < 120);
        assert_eq!(lines[1], "blocked.example: 1 opened, 1 failed (no answer)");
        assert_eq!(lines[2], "discord.com: 2 opened");
        assert_eq!(lines[3], "other sites: 2 opened");
    }

    #[test]
    fn keeps_the_latest_failures() {
        let activity = Activity::default();
        for number in 0..100 {
            activity.failed(&format!("site{number}.example"), "reset");
        }
        let summary = activity.summary();
        assert_eq!(summary.lines().count(), MAX_SITES + 2);
        assert!(summary.starts_with("site99.example"));
    }
}
