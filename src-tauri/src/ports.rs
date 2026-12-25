use netstat2::{
    get_sockets_info, AddressFamilyFlags, ProtocolFlags, ProtocolSocketInfo, TcpState,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// Language runtimes and dev tools, matched on the process name without `.exe`.
const DEV_RUNTIMES: &[&str] = &[
    "node", "bun", "deno", "python", "python3", "pythonw", "ruby", "php", "java", "javaw",
    "dotnet", "go", "air", "caddy", "nginx", "httpd", "hugo", "esbuild", "workerd", "uvicorn",
    "gunicorn", "beam.smp", "erl", "mongod", "mysqld", "postgres", "redis-server", "ngrok",
];

/// Ending any of these takes down Windows or the user's session.
const PROTECTED: &[&str] = &[
    "system", "registry", "smss", "csrss", "wininit", "winlogon", "services", "lsass", "lsaiso",
    "svchost", "spoolsv", "dwm", "explorer", "fontdrvhost", "memory compression",
];

/// Shipped in the Windows folder, but commonly started by the user.
const USER_TOOLS_IN_WINDOWS: &[&str] = &["powershell", "cmd", "wslrelay", "wsl", "py", "pyw"];

/// Folders that hold build output or project-local tools.
const BUILD_DIRS: &[&str] = &[
    "\\target\\debug\\", "\\target\\release\\", "\\bin\\debug\\", "\\bin\\release\\",
    "\\node_modules\\", "\\go-build", "\\.venv\\", "\\venv\\",
];

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Dev,
    App,
    System,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ChildProcess {
    pub pid: u32,
    pub name: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PortEntry {
    port: u16,
    pid: u32,
    name: String,
    kind: Kind,
    addresses: Vec<String>,
    folder: Option<String>,
    command: Option<String>,
    /// Unix seconds, 0 when unknown. Identifies the process together with the PID.
    started_at: u64,
    /// The owner has exited but a child process still holds its socket.
    orphaned: bool,
    children: Vec<ChildProcess>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KillOutcome {
    freed: bool,
    /// Name of a different process that is listening on the port after the kill.
    taken_by: Option<String>,
}

#[derive(Clone, Debug)]
struct Proc {
    pid: u32,
    parent: Option<u32>,
    name: String,
    exe: Option<String>,
    started_at: u64,
}

type Procs = HashMap<u32, Proc>;

pub struct Scanner {
    system: System,
}

impl Scanner {
    pub fn new() -> Result<Self, String> {
        let system = System::new().map_err(|e| format!("Could not read processes: {e}"))?;
        Ok(Self { system })
    }

    fn snapshot(&mut self) -> Procs {
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_exe(UpdateKind::OnlyIfNotSet)
                .with_cmd(UpdateKind::OnlyIfNotSet)
                .with_cwd(UpdateKind::OnlyIfNotSet)
                .without_tasks(),
        );
        self.system
            .processes()
            .values()
            .map(|p| {
                let pid = p.pid().as_u32();
                let proc = Proc {
                    pid,
                    parent: p.parent().map(|p| p.as_u32()),
                    name: p.name().to_string_lossy().into_owned(),
                    exe: p.exe().map(|e| e.to_string_lossy().into_owned()),
                    started_at: p.start_time(),
                };
                (pid, proc)
            })
            .collect()
    }

    pub fn scan(&mut self) -> Result<Vec<PortEntry>, String> {
        let listeners = listeners()?;
        let procs = self.snapshot();
        Ok(listeners
            .into_iter()
            .map(|((port, pid), addresses)| {
                let proc = procs.get(&pid);
                let details = self.system.process(sysinfo::Pid::from_u32(pid));
                PortEntry {
                    port,
                    pid,
                    name: proc.map_or_else(|| "Exited process".into(), |p| p.name.clone()),
                    kind: classify(pid, proc),
                    addresses: addresses.into_iter().collect(),
                    folder: details.and_then(|p| p.cwd()).and_then(folder_label),
                    command: details.and_then(|p| {
                        let parts: Vec<_> = p.cmd().iter().map(|s| s.to_string_lossy()).collect();
                        (!parts.is_empty()).then(|| parts.join(" "))
                    }),
                    started_at: proc.map_or(0, |p| p.started_at),
                    orphaned: proc.is_none(),
                    children: descendants(pid, &procs)
                        .into_iter()
                        .map(|p| ChildProcess { pid: p.pid, name: p.name.clone() })
                        .collect(),
                }
            })
            .collect())
    }
}

/// Listening TCP sockets, with IPv4 and IPv6 merged per (port, pid) and sorted by port.
fn listeners() -> Result<BTreeMap<(u16, u32), BTreeSet<String>>, String> {
    let sockets = get_sockets_info(
        AddressFamilyFlags::IPV4 | AddressFamilyFlags::IPV6,
        ProtocolFlags::TCP,
    )
    .map_err(|e| format!("Could not read open ports: {e}"))?;

    let mut found: BTreeMap<(u16, u32), BTreeSet<String>> = BTreeMap::new();
    for socket in sockets {
        let ProtocolSocketInfo::Tcp(tcp) = socket.protocol_socket_info else {
            continue;
        };
        if tcp.state != TcpState::Listen {
            continue;
        }
        for pid in socket.associated_pids {
            found
                .entry((tcp.local_port, pid))
                .or_default()
                .insert(tcp.local_addr.to_string());
        }
    }
    Ok(found)
}

/// Windows reports a trailing separator on working directories.
fn folder_label(path: &Path) -> Option<String> {
    let text = path.to_string_lossy();
    let trimmed = text.trim_end_matches(['\\', '/']);
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn base_name(name: &str) -> String {
    let lower = name.to_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
}

fn is_protected(proc: &Proc) -> bool {
    let name = base_name(&proc.name);
    if proc.pid <= 4 || proc.pid == std::process::id() || PROTECTED.contains(&name.as_str()) {
        return true;
    }
    let in_windows = proc.exe.as_ref().is_some_and(|exe| {
        let exe = exe.to_lowercase().replace('/', "\\");
        exe.get(1..).is_some_and(|rest| rest.starts_with(":\\windows\\"))
    });
    in_windows && !USER_TOOLS_IN_WINDOWS.contains(&name.as_str())
}

fn classify(pid: u32, proc: Option<&Proc>) -> Kind {
    let Some(proc) = proc else {
        // A socket that outlived its process is what this app exists to clean up.
        return if pid <= 4 { Kind::System } else { Kind::Dev };
    };
    if is_protected(proc) {
        return Kind::System;
    }
    if DEV_RUNTIMES.contains(&base_name(&proc.name).as_str()) {
        return Kind::Dev;
    }
    // Binaries the user compiled, or that a project's own tooling runs.
    let Some(exe) = &proc.exe else { return Kind::App };
    let exe = exe.to_lowercase().replace('/', "\\");
    let is_build = BUILD_DIRS.iter().any(|dir| exe.contains(dir));
    let in_home = exe.contains(":\\users\\") && !exe.contains("\\appdata\\");
    if is_build || in_home { Kind::Dev } else { Kind::App }
}

/// Everything `root` started, parents before children. Protected processes, and
/// whatever they started, are left out.
fn descendants(root: u32, procs: &Procs) -> Vec<&Proc> {
    let mut found: Vec<&Proc> = Vec::new();
    let mut queue = vec![(root, procs.get(&root).map_or(0, |p| p.started_at))];
    while let Some((parent, parent_started)) = queue.pop() {
        for child in procs.values() {
            let is_child = child.parent == Some(parent)
                // A child older than its parent means Windows reused the parent's PID.
                && child.started_at >= parent_started
                && child.pid != root
                && !is_protected(child)
                && !found.iter().any(|p| p.pid == child.pid);
            if is_child {
                found.push(child);
                queue.push((child.pid, child.started_at));
            }
        }
    }
    found
}

pub fn kill(port: u16, pid: u32, started_at: u64) -> Result<KillOutcome, String> {
    if !listeners()?.contains_key(&(port, pid)) {
        return outcome(port, pid);
    }

    let procs = Scanner::new()?.snapshot();
    let owner = procs.get(&pid);
    if owner.map_or(0, |p| p.started_at) != started_at {
        return Err("A different process took this port. Check it and try again.".into());
    }
    if pid <= 4 || owner.is_some_and(is_protected) {
        return Err("Windows needs this process, so Port Killer will not stop it.".into());
    }

    let children = descendants(pid, &procs);
    match owner {
        // The owner goes first so it cannot restart its workers.
        Some(owner) => terminate(owner.pid)?,
        None if children.is_empty() => {
            return Err(
                "The process has exited, but Windows still holds the port. Restart Windows to release it."
                    .into(),
            )
        }
        None => {}
    }
    let mut child_error = None;
    for child in children {
        if let Err(e) = terminate(child.pid) {
            child_error = Some(format!("{} (PID {}): {e}", child.name, child.pid));
        }
    }

    // Windows can take a moment to close the sockets of a terminated process.
    let deadline = Instant::now() + Duration::from_secs(3);
    while listeners()?.contains_key(&(port, pid)) {
        if Instant::now() >= deadline {
            return match child_error {
                Some(e) => Err(e),
                None => outcome(port, pid),
            };
        }
        sleep(Duration::from_millis(50));
    }
    // Long enough for a watcher to restart the server, so the result is honest.
    sleep(Duration::from_millis(250));
    outcome(port, pid)
}

fn outcome(port: u16, pid: u32) -> Result<KillOutcome, String> {
    let owners: Vec<u32> = listeners()?
        .into_keys()
        .filter(|(p, _)| *p == port)
        .map(|(_, owner)| owner)
        .collect();
    let taken_by = match owners.iter().find(|owner| **owner != pid) {
        Some(owner) => Some(
            Scanner::new()?
                .snapshot()
                .get(owner)
                .map_or_else(|| format!("PID {owner}"), |p| p.name.clone()),
        ),
        None => None,
    };
    Ok(KillOutcome { freed: owners.is_empty(), taken_by })
}

#[cfg(windows)]
fn terminate(pid: u32) -> Result<(), String> {
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};

    // SAFETY: the handle is checked before use and closed exactly once.
    let error = unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if handle.is_null() {
            GetLastError()
        } else {
            let ok = TerminateProcess(handle, 1);
            let error = if ok == 0 { GetLastError() } else { 0 };
            CloseHandle(handle);
            error
        }
    };
    match error {
        // Invalid parameter: the process had already exited.
        0 | ERROR_INVALID_PARAMETER => Ok(()),
        ERROR_ACCESS_DENIED => {
            Err("Access denied. Run Port Killer as administrator to stop this process.".into())
        }
        code => Err(format!("Windows could not stop the process (error {code}).")),
    }
}

#[cfg(not(windows))]
fn terminate(pid: u32) -> Result<(), String> {
    let pid = sysinfo::Pid::from_u32(pid);
    let mut system = System::new().map_err(|e| e.to_string())?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing(),
    );
    match system.process(pid) {
        Some(p) if !p.kill() => Err("Permission denied. Run Port Killer with sudo.".into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: u32, parent: u32, name: &str, exe: &str, started_at: u64) -> Proc {
        Proc {
            pid,
            parent: Some(parent),
            name: name.into(),
            exe: (!exe.is_empty()).then(|| exe.into()),
            started_at,
        }
    }

    fn kind(name: &str, exe: &str) -> Kind {
        classify(5000, Some(&proc(5000, 1, name, exe, 10)))
    }

    #[test]
    fn classifies_processes() {
        assert_eq!(kind("node.exe", r"C:\Program Files\nodejs\node.exe"), Kind::Dev);
        assert_eq!(kind("api.exe", r"C:\code\api\target\debug\api.exe"), Kind::Dev);
        assert_eq!(kind("main.exe", r"C:\Users\a\AppData\Local\Temp\go-build1\main.exe"), Kind::Dev);
        assert_eq!(kind("Spotify.exe", r"C:\Users\a\AppData\Roaming\Spotify\Spotify.exe"), Kind::App);
        assert_eq!(kind("server.exe", r"C:\Users\a\code\server.exe"), Kind::Dev);
        assert_eq!(kind("RiotClientServices.exe", r"C:\Riot Games\Riot Client\RiotClientServices.exe"), Kind::App);
        assert_eq!(kind("svchost.exe", ""), Kind::System);
        assert_eq!(kind("sshd.exe", r"C:\Windows\System32\OpenSSH\sshd.exe"), Kind::System);
        assert_ne!(kind("powershell.exe", r"C:\Windows\System32\powershell.exe"), Kind::System);
        assert_eq!(classify(4, None), Kind::System);
    }

    #[test]
    fn descendants_skip_protected_and_reused_pids() {
        let procs: Procs = [
            proc(100, 1, "node.exe", "", 50),
            proc(101, 100, "esbuild.exe", "", 51),
            proc(102, 101, "node.exe", "", 52),
            proc(103, 100, "older.exe", "", 10),
            proc(104, 100, "explorer.exe", "", 60),
            proc(105, 104, "chrome.exe", "", 61),
            proc(106, 1, "unrelated.exe", "", 60),
        ]
        .into_iter()
        .map(|p| (p.pid, p))
        .collect();
        let mut pids: Vec<u32> = descendants(100, &procs).iter().map(|p| p.pid).collect();
        pids.sort();
        assert_eq!(pids, [101, 102]);
    }

    #[test]
    fn refuses_to_kill_protected_owner() {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        let pid = std::process::id();
        let started = Scanner::new().unwrap().snapshot()[&pid].started_at;
        assert!(kill(port, pid, started).unwrap_err().contains("will not stop"));
        assert!(kill(port, pid, started + 1).unwrap_err().contains("different process"));
    }
}
