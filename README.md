# Scry

> **WIP (Work-In-Progress):** Scry is currently in active pre-release development (`0.2.0-pre.1`). Features, configuration formats, and packaging are still being tested and refined.

<p align="center">
  <img src="data/icons/org.lilith.Scry.svg" alt="Scry Logo" width="128" height="128">
</p>

<p align="center">
  <strong>Simple, secure, unified web terminal sharing for Linux.</strong>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Language-Rust-orange.svg" alt="Rust">
  <img src="https://img.shields.io/badge/GUI-GTK4%20%2B%20Libadwaita-blue.svg" alt="GTK4 / Libadwaita">
  <img src="https://img.shields.io/badge/Framework-Relm4-purple.svg" alt="Relm4">
  <img src="https://img.shields.io/badge/Auth-Argon2id-green.svg" alt="Argon2id">
  <img src="https://img.shields.io/badge/Tunnel-Tailscale%20Funnel-informational.svg" alt="Tailscale">
  <img src="https://img.shields.io/badge/Platform-Lilith%20Linux%20%2F%20Ubuntu-lightgrey.svg" alt="Platform">
</p>

---

## Overview

**Scry** is a native GTK4 / Libadwaita desktop application built in Rust for **Lilith Linux** and modern Linux distributions. It lets anyone securely share a terminal session and access it from a phone, tablet, or another computer using a standard web browser.

Scry includes its own self-contained Rust PTY daemon and embedded `xterm.js` web client — no external reverse proxy (`ferron`), `termpair`, or `zellij web` server is required.

---

## Features

- **Unified Terminal Sharing**
  - **Regular Terminal**: Shares your default shell (`$SHELL`) with full TTY/PTY support.
  - **Persistent Workspace**: Optional [Zellij](https://zellij.dev)-backed multi-tab workspace (when `zellij` is installed) for reboot-resilient sessions.
  - **Specific Command / AI Session**: Share a specific terminal application directly (such as `claude`, `codex`, `opencode`, or `htop`).
- **Session Persistence Options**
  - **Until I stop it manually (recommended)**: Runs via `systemd --user` (`scry.service`) with optional `loginctl enable-linger` so sessions survive browser disconnects, closing the Scry window, and desktop logouts.
  - **Until the terminal is closed**: Runs until the shell or command exits.
  - **Until I close Scry**: Stops cleanly when you close the Scry GUI.
  - **Temporary**: Automatically stops 30 seconds after all browser tabs disconnect.
- **Three Network Access Modes**
  - **Only this computer**: Binds `127.0.0.1` (loopback only).
  - **Devices on my home/local network**: Accessible via mDNS (`<hostname>.local:<port>`) or LAN IP on your local Wi-Fi/network.
  - **Anywhere on the internet**: Uses **Tailscale Funnel** to provide automatic, publicly trusted HTTPS (`https://<node>.ts.net/`) with zero manual port forwarding or DNS configuration.
- **Security & Authentication**
  - Passwords and PINs are hashed using **Argon2id** with per-credential random salts and stored separately in `~/.config/scry/credentials.json` (`0600` permissions).
  - Brute-force rate limiting (5 failed attempts lock out for 60 seconds).
  - Unauthenticated access is blocked on local network and internet modes.
  - **Revoke All Access** immediately invalidates all active browser cookies and observer links.
  - **View-Only / Observer Links**: Server-enforced read-only WebSocket connections so others can watch without typing.
- **Automatic HTTPS & Certificates**
  - Tailscale Funnel provides automatic publicly trusted HTTPS for internet access.
  - Local network mode supports automatic self-signed SAN certificates (`rcgen`) or custom PEM certificate/key pairs.
- **QR Codes & Mobile-Friendly Web Terminal**
  - High-contrast QR codes for both full-control and view-only links.
  - Embedded `xterm.js` web client works 100% offline on LAN and includes touch-friendly helper keys (`Esc`, `Tab`, `Ctrl`, arrow keys, `^C`).

---

## Architecture

- **GUI (`scry`)**: Native Relm4 / GTK4 / Libadwaita interface communicating with the daemon over a `0600` Unix domain socket (`$XDG_RUNTIME_DIR/scry/daemon.sock`).
- **Daemon (`scry daemon`)**: Async `tokio` + `axum` / `axum-server` + `portable-pty` backend managing PTYs, 128 KB scrollback buffers, Argon2id authentication, rate limiting, and WebSocket streaming.
- **Systemd Integration**: `~/.config/systemd/user/scry.service` runs `scry daemon` directly without shell interpolation.

---

## Building & Installing

### Prerequisites

On Ubuntu / Lilith Linux / Debian:

```bash
sudo apt update
sudo apt install -y \
    build-essential \
    pkg-config \
    libgtk-4-dev \
    libadwaita-1-dev \
    curl \
    git
```

Optional:
- **Tailscale** (for *Anywhere on the internet* mode): https://tailscale.com
- **Zellij** (for *Persistent Workspace* reboot-resurrection): `cargo install zellij`

### Build & Install

```bash
git clone https://github.com/BlancoBAM/Scry.git ~/Scry
cd ~/Scry
./install.sh
```

---

## Configuration & Data Paths

| Item | Path | Purpose |
|------|------|---------|
| **Preferences** | `~/.config/scry/config.json` | Session name, access scope, persistence, port, TLS mode |
| **Credentials** | `~/.config/scry/credentials.json` | Argon2id password hash & observer tokens (`0600`) |
| **Local Certificates** | `~/.config/scry/certs/` | Auto-generated local SAN TLS cert & key (`0600`) |
| **Systemd Unit** | `~/.config/systemd/user/scry.service` | User service running `scry daemon` |
| **IPC Socket** | `$XDG_RUNTIME_DIR/scry/daemon.sock` | Local GUI-to-daemon control socket (`0600`) |

---

## License

Distributed under the MIT License.
