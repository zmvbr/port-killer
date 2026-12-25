<div align="center">
  <img src="app-icon.svg" width="88" alt="" />
  <h1>Port Killer</h1>
  <p>See what is listening on your ports, and stop it.</p>
</div>

![Port Killer showing local dev servers, with the details of the one on port 3000 open](docs/screenshot.png)

You closed the terminal, but the dev server is still running and port 3000 is taken. Port Killer finds the process and stops it, without `netstat` and `taskkill`.

It is a small Windows desktop app built with [Tauri](https://tauri.app), Rust and TypeScript.

## Features

- **Live list** of listening TCP ports, with the process, project folder, PID and uptime.
- **Dev filter** that shows runtimes such as Node, Python and Java, plus binaries you built. **All** adds other apps and Windows services.
- **Search** by port, process name or folder.
- **Stops child processes too**, and lists them before you confirm.
- **Releases orphaned ports** that are still held after their process has exited.
- **Honest results**: it checks the port after a kill and tells you if something restarted on it.
- **Protects Windows**: system processes can't be stopped from the app.

## Install

There is no signed release yet, so [build it from source](#build-from-source). The build creates an installer. Because it is unsigned, Windows SmartScreen may show a warning when you run it.

## Use

1. Type a port, such as `3000`.
2. Press `Enter` to see the process and what else will stop.
3. Press `Enter` again to kill it.

| Key | Action |
| --- | --- |
| `/` or `Ctrl+F` | Search |
| `Enter` | Open the first result, then confirm the kill |
| `Esc` | Close the details, or clear the search |

A kill ends the process immediately, so unsaved work in it is lost.

If you see "Access denied", the process runs as administrator. Run Port Killer as administrator to stop it.

## Build from source

You need:

- [Node.js](https://nodejs.org) 22.12 or later
- [Rust](https://rustup.rs)
- [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with **Desktop development with C++**

```powershell
npm install
npm run tauri build
```

The results are in `src-tauri/target/release`:

- App: `port-killer.exe`
- Installer: `bundle/nsis/Port Killer_0.1.0_x64-setup.exe`

## Develop

```powershell
npm run tauri dev
```

Run the Rust tests:

```powershell
cargo test --manifest-path src-tauri/Cargo.toml
```

| Path | Contents |
| --- | --- |
| `src/` | Interface, in plain TypeScript and CSS |
| `src-tauri/src/ports.rs` | Port scan, process classification and kill logic |
| `src-tauri/src/motion.rs` | Native window animations for the frameless window |

## Limits

- Windows only. It is built and tested on Windows 11.
- TCP only. UDP ports are not listed.
- A port that Windows has reserved, for example for Hyper-V, has no process and does not appear.
