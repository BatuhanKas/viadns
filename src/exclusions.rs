//! Sites viadns leaves alone. They connect as if viadns were off.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};

use crate::dpi::DomainMatcher;
use crate::recovery::state_dir;
use crate::site_check::parse_host;

const FILE_NAME: &str = "excluded-sites.txt";

/// Riot Games, Valve, and FACEIT. Their games have anti-cheat software, so nothing about their connections
/// may look different because of viadns.
pub const GAME_DOMAINS: [&str; 22] = [
    "riotgames.com",
    "riotcdn.net",
    "rgpub.io",
    "lolstatic-a.akamaihd.net",
    "pvp.net",
    "playvalorant.com",
    "leagueoflegends.com",
    "steampowered.com",
    "steamcommunity.com",
    "steamstatic.com",
    "steamcontent.com",
    "steamserver.net",
    "steamusercontent.com",
    "steamgames.com",
    "steam-chat.com",
    "steamcdn-a.akamaihd.net",
    "s.team",
    "valvesoftware.com",
    "valve.net",
    "counter-strike.net",
    "faceit.com",
    "faceit-cdn.net",
];

/// Includes subdomains. Reads the file every time, so changes apply without restarting viadns.
pub fn contains(host: &str) -> bool {
    let sites = list();
    is_game(host) || (!sites.is_empty() && DomainMatcher::new(false, sites).should_bypass(host))
}

pub fn is_game(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    GAME_DOMAINS.iter().any(|domain| {
        host.strip_suffix(domain)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    })
}

/// The sites the user excluded.
pub fn list() -> Vec<String> {
    file_path().map_or_else(|_| Vec::new(), |path| read(&path))
}

/// Returns the site as it was added.
pub fn add(input: &str) -> Result<String> {
    let site = parse_site(input)?;
    add_to(&file_path()?, &site)?;
    Ok(site)
}

/// Returns the site as it was removed.
pub fn remove(input: &str) -> Result<String> {
    let site = parse_site(input)?;
    remove_from(&file_path()?, &site)?;
    Ok(site)
}

/// Drops `www.` so that excluding a copied address covers the whole site.
fn parse_site(input: &str) -> Result<String> {
    let host =
        parse_host(input).ok_or_else(|| anyhow!("not a site address, use one like example.com"))?;
    Ok(host.strip_prefix("www.").unwrap_or(&host).to_string())
}

fn file_path() -> Result<PathBuf> {
    let dir = state_dir().ok_or_else(|| anyhow!("no home directory"))?;
    Ok(dir.join(FILE_NAME))
}

fn read(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn add_to(path: &Path, site: &str) -> Result<()> {
    let mut sites = read(path);
    if !sites.iter().any(|known| known == site) {
        sites.push(site.to_string());
        sites.sort();
        write(path, &sites)?;
    }
    Ok(())
}

fn remove_from(path: &Path, site: &str) -> Result<()> {
    let mut sites = read(path);
    let count = sites.len();
    sites.retain(|known| known != site);
    if sites.len() == count {
        return Err(anyhow!("{site} is not excluded"));
    }
    write(path, &sites)
}

fn write(path: &Path, sites: &[String]) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // Replaced in one step, because the proxy may read the file at any moment.
    let staged = path.with_extension("new");
    fs::write(&staged, sites.join("\n"))
        .and_then(|()| fs::rename(&staged, path))
        .with_context(|| format!("cannot save {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_sites_without_duplicates() {
        let dir = std::env::temp_dir().join(format!("viadns-exclusions-{}", std::process::id()));
        let path = dir.join(FILE_NAME);

        add_to(&path, "example.com").unwrap();
        add_to(&path, "bank.example").unwrap();
        add_to(&path, "example.com").unwrap();
        assert_eq!(read(&path), ["bank.example", "example.com"]);
        remove_from(&path, "bank.example").unwrap();
        assert!(remove_from(&path, "bank.example").is_err());
        assert_eq!(read(&path), ["example.com"]);
        remove_from(&path, "example.com").unwrap();
        assert!(read(&path).is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn always_leaves_games_alone() {
        for host in [
            "auth.riotgames.com",
            "S.team.",
            "anticheat-client.faceit-cdn.net",
        ] {
            assert!(contains(host), "{host}");
        }
        for host in ["discord.com", "notriotgames.com", "a1843.g1.akamai.net"] {
            assert!(!is_game(host), "{host}");
        }
    }

    #[test]
    fn covers_the_whole_site_of_a_copied_address() {
        let site = |input| parse_site(input).ok();
        assert_eq!(
            site("https://www.Bank.example/login?x=1"),
            Some("bank.example".to_string())
        );
        assert_eq!(site("not a site"), None);
    }
}
