<div align="center">

<img src="assets/icon.svg" alt="ViaDNS logo" width="128">

# ViaDNS

**Open Discord, Roblox, and other sites your ISP blocks. No VPN needed.**

[![Release](https://img.shields.io/github/v/release/BatuhanKas/viadns?label=release&labelColor=1D1024&color=FF6B6B)](https://github.com/BatuhanKas/viadns/releases/latest)
![Platforms](https://img.shields.io/badge/macOS%20%7C%20Windows%20%7C%20Linux-C93A7C)
![Rust](https://img.shields.io/badge/built%20with-Rust-C93A7C?labelColor=1D1024)
[![License](https://img.shields.io/github/license/BatuhanKas/viadns?labelColor=1D1024&color=FF6B6B)](LICENSE)

If ViaDNS helps you, a ⭐ helps other people find it.

[Install](#install) · [How it works](#how-it-works) · [Commands](#commands) · [FAQ](#faq)

</div>

---

## Why ViaDNS?

- **No VPN slowdown:** your traffic goes straight to the site, not through a remote server.
- **Tiny:** one Rust binary of about 5 MB that uses only a few MB of memory.
- **One click:** start and stop it from the menu bar or system tray.
- **Cleans up after itself:** your previous proxy settings come back when you stop it.
- **Encrypted DNS:** lookups go over HTTPS, so your ISP cannot read or fake them.

## Install

### macOS (Apple Silicon)

```bash
curl -fsSL https://raw.githubusercontent.com/BatuhanKas/viadns/main/scripts/install.sh | bash
```

Click the **shield icon** in the menu bar and press **Play**.

### Windows

Run this in PowerShell. No admin rights needed.

```powershell
irm https://raw.githubusercontent.com/BatuhanKas/viadns/main/scripts/install.ps1 | iex
```

Click the **ViaDNS icon** in the system tray at the bottom right and choose **Start**.

### Linux (x86_64)

```bash
curl -fsSL https://raw.githubusercontent.com/BatuhanKas/viadns/main/scripts/install-linux.sh | bash
```

Click the **ViaDNS icon** in the top bar or system tray and choose **Start**.

Needs Ubuntu 20.04, Debian 11, or newer and `libayatana-appindicator3`. GNOME outside Ubuntu also needs the [AppIndicator extension](https://extensions.gnome.org/extension/615/appindicator-support/).

<details>
<summary><b>Manual download</b></summary>

<br>

Get the archive for your system from [Releases](https://github.com/BatuhanKas/viadns/releases/latest):

| System | File | Then |
|---|---|---|
| macOS (Apple Silicon) | `ViaDNS-macos-arm64.zip` | Move `ViaDNS.app` to `/Applications` |
| Windows (x86_64) | `viadns-windows-x86_64.zip` | Unzip both files into one folder and open `viadns-tray.exe` |
| Linux (x86_64) | `viadns-linux-x86_64.tar.gz` | Extract and run `./viadns-tray` |

If macOS refuses to open the app, run this once:

```bash
xattr -dr com.apple.quarantine /Applications/ViaDNS.app
```

</details>

## How it works

<img src="assets/how-it-works.svg" alt="Without ViaDNS the ISP filter reads the name discord.com and blocks the connection. With ViaDNS the name is split into fragments, so the connection reaches Discord." width="100%">

1. **Encrypted DNS:** names are resolved over HTTPS through Cloudflare, Quad9, or Google, whichever answers fastest.
2. **Split handshake:** the first message of each HTTPS connection carries the site's name. ViaDNS splits it in two, so the filter cannot match it.
3. **Automatic fallback:** the few servers that reject a split message get the normal one instead.

## Commands

The apps cover everyday use. The `viadns` command line tool can do a bit more:

| System | Where to find it |
|---|---|
| macOS | `/Applications/ViaDNS.app/Contents/Resources/viadns` |
| Windows | `%LOCALAPPDATA%\Programs\ViaDNS\viadns.exe` |
| Linux | `~/.local/bin/viadns` |

| Command | What it does |
|---|---|
| `viadns --system-proxy` | Run without the app. `Ctrl+C` stops it and restores your proxy settings |
| `viadns check example.com` | Find out why a site does not open |
| `viadns exclude add example.com` | Leave a site alone. `remove` undoes it, `list` shows all |
| `viadns report --open` | Open a prefilled problem report on GitHub |
| `viadns verify` | Check that blocked sites open through the running ViaDNS |
| `viadns doctor` | Check DNS, bypass, and Discord voice (UDP) |
| `viadns bench` | Find your fastest DNS server |
| `viadns update` | Install the latest release |
| `viadns proxy-off` | Reset the system proxy if it ever stays on |

To bypass only the sites you choose, along with Discord:

```bash
viadns --system-proxy --selective --bypass-domain roblox.com
```

<details>
<summary><b>Build from source</b></summary>

<br>

You need [Rust](https://rustup.rs).

```bash
cargo build --release
./target/release/viadns --system-proxy
```

For the macOS menu bar app:

```bash
./macos-app/scripts/bundle.sh
open macos-app/dist/ViaDNS.app
```

For the Windows and Linux tray app:

```bash
cargo build --release --manifest-path tray/Cargo.toml
```

</details>

## FAQ

**Is this a VPN?**
No. There is no remote server and no account. Sites still see your real IP address.

**Which apps does it work with?**
Any app that follows the system proxy settings, such as Chrome, Safari, Edge, and Discord.

**A site is still blocked. Why?**
ViaDNS gets past DNS and SNI (DPI) blocks. It tries several ways and keeps the one that works with your provider, so the first attempt can take a few seconds. If your ISP blocks the site's IP address itself, you need a VPN.

**Discord works, but blocked sites do not open in my browser. Why?**
A VPN app or extension, or a proxy extension, keeps the browser from using ViaDNS. Turn it off and restart the browser.

**Is it safe to use with games like VALORANT and CS2?**
ViaDNS has no driver and does not touch games. It also leaves all Riot Games, Steam, and FACEIT addresses alone, so they connect as if ViaDNS were off. Only the publishers decide about bans, so nobody can promise more than that. If you want to be completely sure, quit ViaDNS while you play. Tools with the WinDivert driver, such as GoodbyeDPI and Zapret, are known to conflict with anti-cheat software. Remove them and restart your computer.

**Can I keep a site out of ViaDNS?**
Yes. On Windows, copy its address and choose Excluded Sites → Exclude Copied Site. On macOS, add it in Settings. On Linux, use `viadns exclude add`. The site then connects as if ViaDNS were off.

**How do I report a problem?**
Choose Report a Problem in the app. You see the whole report before anything is sent. Send passes it on to the developer, together with the name of your internet provider and your country. It lists sites that failed to open, but not the ones you visit. You do not need an account. On Linux, it opens a prefilled GitHub issue.

**I used GoodbyeDPI, Zapret, or SplitWire-Turkey before. Is that a problem?**
Yes, two bypass programs get in each other's way, even if only parts of one are left. On Windows, ViaDNS finds them when it starts and offers to remove them.

**Another program already uses port 8080. Is that a problem?**
No. ViaDNS moves to a free port and tells the system about it.

**An app says it is offline after I quit ViaDNS.**
Restart that app. Some apps keep using the old proxy setting until they are reopened.

## License

[MIT](LICENSE)
