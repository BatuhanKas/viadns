use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Context, Result};
use reqwest::header::USER_AGENT;
use reqwest::Client;
use serde::Deserialize;
use sha2::{Digest, Sha256};

const REPO: &str = "BatuhanKas/viadns";
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Deserialize)]
struct ReleaseInfo {
    tag_name: String,
    html_url: String,
    assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCheck {
    pub current: String,
    pub latest: String,
    pub available: bool,
    pub release_url: String,
}

pub fn cleanup_old_binaries() {
    let Ok(exe) = env::current_exe() else {
        return;
    };
    let old = PathBuf::from(format!("{}.old", exe.display()));
    let _ = fs::remove_file(old);
    if let Some(dir) = exe.parent() {
        let tray_name = if cfg!(target_os = "windows") {
            "viadns-tray.exe.old"
        } else {
            "viadns-tray.old"
        };
        let _ = fs::remove_file(dir.join(tray_name));
    }
}

pub async fn run_check() -> Result<()> {
    let client = build_client()?;
    let release = fetch_latest_release(&client).await?;
    let check = evaluate_release(CURRENT_VERSION, &release);

    if check.available {
        println!(
            "update_available=true current={} latest={} url={}",
            check.current, check.latest, check.release_url
        );
    } else {
        println!(
            "update_available=false current={} latest={}",
            check.current, check.latest
        );
    }
    Ok(())
}

pub async fn run_update(relaunch: bool) -> Result<()> {
    let client = build_client()?;
    let release = fetch_latest_release(&client).await?;
    let check = evaluate_release(CURRENT_VERSION, &release);

    if !check.available {
        println!("Already up to date (v{}).", check.current);
        return Ok(());
    }

    let exe = env::current_exe()?;
    let app_bundle = detect_macos_app_bundle(&exe);
    let tray_sibling = exe.parent().map(|d| {
        d.join(if cfg!(target_os = "windows") {
            "viadns-tray.exe"
        } else {
            "viadns-tray"
        })
    });
    let has_gui_bundle = app_bundle.is_some() || tray_sibling.as_ref().is_some_and(|p| p.is_file());

    let asset_name =
        select_asset(env::consts::OS, env::consts::ARCH, has_gui_bundle).ok_or_else(|| {
            anyhow!(
                "no prebuilt release asset for {}/{}",
                env::consts::OS,
                env::consts::ARCH
            )
        })?;

    let asset = release
        .assets
        .iter()
        .find(|a| a.name == asset_name)
        .ok_or_else(|| {
            anyhow!(
                "release {} is missing asset '{asset_name}'",
                release.tag_name
            )
        })?;

    let sums_asset = release
        .assets
        .iter()
        .find(|a| a.name == "SHA256SUMS.txt")
        .ok_or_else(|| anyhow!("release {} is missing SHA256SUMS.txt", release.tag_name))?;

    println!("Downloading {} ({})...", asset.name, release.tag_name);
    let sums_text =
        String::from_utf8(download_bytes(&client, &sums_asset.browser_download_url).await?)
            .context("SHA256SUMS.txt is not valid UTF-8")?;
    let expected_hash = parse_sha256sums(&sums_text, &asset.name).ok_or_else(|| {
        anyhow!(
            "SHA256SUMS.txt does not contain checksum for '{}'",
            asset.name
        )
    })?;

    let archive_bytes = download_bytes(&client, &asset.browser_download_url).await?;
    let actual_hash = sha256_hex(&archive_bytes);
    if !actual_hash.eq_ignore_ascii_case(&expected_hash) {
        return Err(anyhow!(
            "checksum mismatch for {}: expected {expected_hash}, got {actual_hash}",
            asset.name
        ));
    }

    let tmp_dir = make_temp_dir()?;
    let archive_path = tmp_dir.join(&asset.name);
    fs::write(&archive_path, &archive_bytes)?;

    if let Some(bundle_path) = app_bundle {
        install_macos_app_bundle(&archive_path, &tmp_dir, &bundle_path, relaunch)?;
    } else if cfg!(target_os = "windows") {
        let install_dir = exe
            .parent()
            .ok_or_else(|| anyhow!("failed to determine install directory"))?;
        install_windows_zip(
            &archive_path,
            &tmp_dir,
            install_dir,
            tray_sibling.filter(|p| p.is_file()),
            relaunch,
        )?;
    } else {
        let install_dir = exe
            .parent()
            .ok_or_else(|| anyhow!("failed to determine install directory"))?;
        install_unix_tar(
            &archive_path,
            &tmp_dir,
            install_dir,
            tray_sibling.filter(|p| p.is_file()),
            relaunch,
        )?;
    }

    println!("Updated to v{} (checksum verified).", check.latest);
    Ok(())
}

fn install_macos_app_bundle(
    archive: &Path,
    tmp_dir: &Path,
    bundle_path: &Path,
    relaunch: bool,
) -> Result<()> {
    let extract_dir = tmp_dir.join("extracted");
    fs::create_dir_all(&extract_dir)?;
    let status = Command::new("ditto")
        .args(["-x", "-k"])
        .arg(archive)
        .arg(&extract_dir)
        .status()?;
    if !status.success() {
        return Err(anyhow!("ditto failed to extract {}", archive.display()));
    }

    let new_app = extract_dir.join("ViaDNS.app");
    if !new_app.is_dir() {
        return Err(anyhow!("extracted archive did not contain ViaDNS.app"));
    }

    let _ = Command::new("xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(&new_app)
        .status();

    // Swap in a detached shell helper so a running ViaDNS.app can exit cleanly first.
    let reopen = if relaunch {
        format!(
            "open \"{}\"\n",
            escape_sh(&bundle_path.display().to_string())
        )
    } else {
        String::new()
    };
    let script = format!(
        "sleep 1\nrm -rf \"{dest}\"\nditto \"{src}\" \"{dest}\"\nxattr -dr com.apple.quarantine \"{dest}\" 2>/dev/null || true\n{reopen}rm -rf \"{tmp}\"\n",
        dest = escape_sh(&bundle_path.display().to_string()),
        src = escape_sh(&new_app.display().to_string()),
        tmp = escape_sh(&tmp_dir.display().to_string()),
    );
    // The app reads our output until it ends. Inherited by the script, it would stay open until
    // the script opens the new app, which does nothing while the old one is still running.
    Command::new("sh")
        .args(["-c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

fn install_unix_tar(
    archive: &Path,
    tmp_dir: &Path,
    install_dir: &Path,
    tray_sibling: Option<PathBuf>,
    relaunch: bool,
) -> Result<()> {
    let extract_dir = tmp_dir.join("extracted");
    fs::create_dir_all(&extract_dir)?;
    extract_with_tar(archive, &extract_dir)?;

    replace_unix_binary(&extract_dir.join("viadns"), &install_dir.join("viadns"))?;
    if let Some(tray_path) = &tray_sibling {
        let new_tray = extract_dir.join("viadns-tray");
        if new_tray.is_file() {
            replace_unix_binary(&new_tray, tray_path)?;
        }
        if relaunch {
            let script = format!(
                "sleep 1\n\"{tray}\" >/dev/null 2>&1 &\n",
                tray = escape_sh(&tray_path.display().to_string())
            );
            let _ = Command::new("sh").args(["-c", &script]).spawn();
        }
    }

    let _ = fs::remove_dir_all(tmp_dir);
    Ok(())
}

fn extract_with_tar(archive: &Path, dest: &Path) -> Result<()> {
    let tar = tar_path();
    let status = Command::new(&tar)
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(dest)
        .status()
        .with_context(|| format!("failed to run {}", tar.display()))?;
    if !status.success() {
        return Err(anyhow!("tar failed to extract {}", archive.display()));
    }
    Ok(())
}

/// Windows ships a tar that also reads zip files. PowerShell's Expand-Archive breaks when viadns
/// was started from PowerShell 7, and another tar in PATH, such as Git's, cannot read zip files.
fn tar_path() -> PathBuf {
    if cfg!(target_os = "windows") {
        let root = env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        PathBuf::from(root).join(r"System32\tar.exe")
    } else {
        PathBuf::from("tar")
    }
}

fn replace_unix_binary(src: &Path, dest: &Path) -> Result<()> {
    if !src.is_file() {
        return Err(anyhow!("expected binary not found: {}", src.display()));
    }
    let staged = dest.with_extension("new");
    fs::copy(src, &staged)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))?;
    }
    fs::rename(&staged, dest)?;
    Ok(())
}

fn install_windows_zip(
    archive: &Path,
    tmp_dir: &Path,
    install_dir: &Path,
    tray_sibling: Option<PathBuf>,
    relaunch: bool,
) -> Result<()> {
    let extract_dir = tmp_dir.join("extracted");
    fs::create_dir_all(&extract_dir)?;
    extract_with_tar(archive, &extract_dir)?;

    // viadns.exe carries the version used by update checks, so it is replaced last: a failed
    // tray replacement must leave the update available for a retry.
    if let Some(tray_path) = &tray_sibling {
        let new_tray = extract_dir.join("viadns-tray.exe");
        if new_tray.is_file() {
            replace_windows_binary(&new_tray, tray_path)?;
        }
    }
    replace_windows_binary(
        &extract_dir.join("viadns.exe"),
        &install_dir.join("viadns.exe"),
    )?;

    if let Some(tray_path) = tray_sibling.filter(|_| relaunch) {
        // Spawned directly because cmd.exe misparses Rust's \"-escaped quotes and makes
        // `start` fail with "Windows cannot find '\\'".
        Command::new(&tray_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("failed to relaunch {}", tray_path.display()))?;
    }

    let _ = fs::remove_dir_all(tmp_dir);
    Ok(())
}

fn replace_windows_binary(src: &Path, dest: &Path) -> Result<()> {
    if !src.is_file() {
        return Err(anyhow!("expected binary not found: {}", src.display()));
    }
    let staged = PathBuf::from(format!("{}.new", dest.display()));
    fs::copy(src, &staged).with_context(|| format!("failed to write {}", staged.display()))?;

    // Windows prevents overwriting a running .exe, but allows renaming it out of the way.
    let old = PathBuf::from(format!("{}.old", dest.display()));
    let had_previous = dest.exists();
    if had_previous {
        let _ = fs::remove_file(&old);
        fs::rename(dest, &old)
            .with_context(|| format!("failed to move {} aside", dest.display()))?;
    }
    if let Err(err) = fs::rename(&staged, dest) {
        if had_previous {
            let _ = fs::rename(&old, dest);
        }
        return Err(err).with_context(|| format!("failed to replace {}", dest.display()));
    }
    Ok(())
}

fn build_client() -> Result<Client> {
    Ok(Client::builder()
        .use_rustls_tls()
        .timeout(HTTP_TIMEOUT)
        .connect_timeout(Duration::from_secs(10))
        .build()?)
}

async fn fetch_latest_release(client: &Client) -> Result<ReleaseInfo> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let resp = client
        .get(&url)
        .header(USER_AGENT, format!("viadns/{CURRENT_VERSION}"))
        .send()
        .await?
        .error_for_status()
        .context("failed to query GitHub releases API")?;
    let bytes = resp.bytes().await?;
    Ok(serde_json::from_slice(&bytes)?)
}

async fn download_bytes(client: &Client, url: &str) -> Result<Vec<u8>> {
    let resp = client
        .get(url)
        .header(USER_AGENT, format!("viadns/{CURRENT_VERSION}"))
        .send()
        .await?
        .error_for_status()
        .with_context(|| format!("failed to download {url}"))?;
    Ok(resp.bytes().await?.to_vec())
}

fn make_temp_dir() -> Result<PathBuf> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = env::temp_dir().join(format!("viadns-update-{nanos}"));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn evaluate_release(current: &str, release: &ReleaseInfo) -> UpdateCheck {
    let clean_latest = release.tag_name.trim_start_matches('v').to_string();
    let clean_current = current.trim_start_matches('v').to_string();
    UpdateCheck {
        available: is_newer_version(&clean_current, &clean_latest),
        current: clean_current,
        latest: clean_latest,
        release_url: release.html_url.clone(),
    }
}

pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let cleaned = raw.trim().trim_start_matches('v');
    let core = cleaned.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

pub fn parse_sha256sums(contents: &str, target_asset: &str) -> Option<String> {
    for line in contents.lines() {
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next() else {
            continue;
        };
        let clean_name = name.trim_start_matches('*');
        if clean_name == target_asset && hash.len() == 64 {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

pub fn detect_macos_app_bundle(exe_path: &Path) -> Option<PathBuf> {
    let res_dir = exe_path.parent()?;
    if res_dir.file_name()? != "Resources" {
        return None;
    }
    let contents_dir = res_dir.parent()?;
    if contents_dir.file_name()? != "Contents" {
        return None;
    }
    let app_dir = contents_dir.parent()?;
    if app_dir.extension()? == "app" {
        Some(app_dir.to_path_buf())
    } else {
        None
    }
}

pub fn select_asset(os: &str, arch: &str, has_gui_bundle: bool) -> Option<&'static str> {
    match (os, arch, has_gui_bundle) {
        ("macos", "aarch64", true) => Some("ViaDNS-macos-arm64.zip"),
        ("macos", "aarch64", false) => Some("viadns-cli-macos-arm64.tar.gz"),
        ("linux", "x86_64", true) => Some("viadns-linux-x86_64.tar.gz"),
        ("linux", "x86_64", false) => Some("viadns-cli-linux-x86_64.tar.gz"),
        ("windows", "x86_64", true) => Some("viadns-windows-x86_64.zip"),
        ("windows", "x86_64", false) => Some("viadns-cli-windows-x86_64.zip"),
        _ => None,
    }
}

fn escape_sh(input: &str) -> String {
    input.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_versions_correctly() {
        assert!(is_newer_version("1.1.0", "v1.2.0"));
        assert!(is_newer_version("1.1.0", "1.1.1"));
        assert!(is_newer_version("1.9.9", "2.0.0"));
        assert!(!is_newer_version("1.1.0", "1.1.0"));
        assert!(!is_newer_version("1.2.0", "v1.1.9"));
        assert!(!is_newer_version("invalid", "1.2.0"));
    }

    #[test]
    fn parses_sha256sums_lines() {
        let hash_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let hash_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let sums =
            format!("{hash_a}  ViaDNS-macos-arm64.zip\n{hash_b} *viadns-windows-x86_64.zip\n");
        assert_eq!(
            parse_sha256sums(&sums, "ViaDNS-macos-arm64.zip"),
            Some(hash_a.to_string())
        );
        assert_eq!(
            parse_sha256sums(&sums, "viadns-windows-x86_64.zip"),
            Some(hash_b.to_string())
        );
        assert_eq!(parse_sha256sums(&sums, "missing.zip"), None);
    }

    #[test]
    fn hashes_bytes_to_expected_sha256() {
        assert_eq!(
            sha256_hex(b"hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    #[test]
    fn detects_macos_app_bundle_path() {
        let bundled = Path::new("/Applications/ViaDNS.app/Contents/Resources/viadns");
        assert_eq!(
            detect_macos_app_bundle(bundled),
            Some(PathBuf::from("/Applications/ViaDNS.app"))
        );
        assert_eq!(
            detect_macos_app_bundle(Path::new("/usr/local/bin/viadns")),
            None
        );
    }

    #[test]
    fn replaces_binary_and_keeps_previous_as_old() {
        let dir = make_temp_dir().unwrap();
        let src = dir.join("src.exe");
        let dest = dir.join("viadns.exe");
        fs::write(&src, "new").unwrap();
        fs::write(&dest, "previous").unwrap();

        replace_windows_binary(&src, &dest).unwrap();

        assert_eq!(fs::read_to_string(&dest).unwrap(), "new");
        assert_eq!(
            fs::read_to_string(dir.join("viadns.exe.old")).unwrap(),
            "previous"
        );
        assert!(!dir.join("viadns.exe.new").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn selects_matching_release_asset() {
        assert_eq!(
            select_asset("macos", "aarch64", true),
            Some("ViaDNS-macos-arm64.zip")
        );
        assert_eq!(
            select_asset("macos", "aarch64", false),
            Some("viadns-cli-macos-arm64.tar.gz")
        );
        assert_eq!(
            select_asset("windows", "x86_64", true),
            Some("viadns-windows-x86_64.zip")
        );
        assert_eq!(
            select_asset("linux", "x86_64", true),
            Some("viadns-linux-x86_64.tar.gz")
        );
        assert_eq!(select_asset("windows", "aarch64", true), None);
    }

    #[test]
    fn extracts_release_archive_format() {
        let dir = env::temp_dir().join(format!("viadns-extract-test-{}", std::process::id()));
        let extracted = dir.join("extracted");
        fs::create_dir_all(&extracted).unwrap();
        fs::write(dir.join("viadns"), b"binary").unwrap();
        let archive = dir.join(if cfg!(target_os = "windows") {
            "release.zip"
        } else {
            "release.tar.gz"
        });
        let status = Command::new(tar_path())
            .arg("-acf")
            .arg(&archive)
            .arg("-C")
            .arg(&dir)
            .arg("viadns")
            .status()
            .unwrap();
        assert!(status.success());

        extract_with_tar(&archive, &extracted).unwrap();
        assert_eq!(fs::read(extracted.join("viadns")).unwrap(), b"binary");
        fs::remove_dir_all(dir).unwrap();
    }
}
