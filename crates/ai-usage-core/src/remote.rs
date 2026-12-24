//! Remote machines: pull their agent files over ssh, then count them here.
//!
//! A remote machine is a name, an ssh target and a home directory. Its agent
//! files are mirrored into a local folder with rsync, with the rsync of WSL when
//! this machine has none, or with a tar pipe over ssh, and the mirror is then
//! read like a home directory. Every rescan syncs again, so only the changed
//! files travel.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::agents::AgentConfig;
use crate::paths::{Paths, Roots};

fn default_port() -> u16 {
    22
}

/// How many paths of one machine travel at the same time, so a machine does
/// not get too many connections at once.
const SYNC_PARALLEL: usize = 6;

fn default_enabled() -> bool {
    true
}

/// A remote machine whose agent files are pulled here and counted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteMachine {
    /// The name the rows carry in the report.
    pub name: String,
    /// `user@host` to ssh into.
    pub target: String,
    /// The ssh port.
    #[serde(default = "default_port")]
    pub port: u16,
    /// The private key to authenticate with.
    #[serde(default)]
    pub identity: Option<String>,
    /// The remote home directory that holds the agent files.
    pub remote_home: String,
    /// Where the mirrored files land on this machine.
    pub mirror: PathBuf,
    /// Extra paths under the remote home to sync as well.
    #[serde(default)]
    pub extra_paths: Vec<String>,
    /// Whether the machine is counted.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

impl RemoteMachine {
    /// The mirrored home directory: the mirror root plus `home`.
    pub fn mirror_home(&self) -> PathBuf {
        self.mirror.join("home")
    }

    /// The paths under the remote home to sync, the ones the agent configuration
    /// names plus the extras.
    ///
    /// The configuration says where the files of every agent are, so the machine
    /// that is pulled is asked for the same places. The paths that are not under
    /// the remote home are not there, so they are left out.
    pub fn sync_paths(&self, agents: &AgentConfig) -> Vec<String> {
        let roots = Roots::mirror(self.mirror_home());
        let mut paths: Vec<String> = Vec::new();
        for (_, templates) in agents.enabled_paths() {
            for template in templates {
                // The roaming folder is a thing of Windows; the machine that is
                // pulled has no such folder.
                if template.starts_with("%APPDATA%") {
                    continue;
                }
                let Some(path) = roots.under_home(&template) else {
                    continue;
                };
                // A database is pulled with the files that sit beside it, so it
                // comes with the writes that are not in it yet.
                let mut wanted = vec![path.clone()];
                wanted.extend(database_companions(&path));
                for path in wanted {
                    if !paths.contains(&path) {
                        paths.push(path);
                    }
                }
            }
        }
        for extra in &self.extra_paths {
            let extra = extra.trim().trim_start_matches('/').trim_end_matches('/').to_string();
            if !extra.is_empty() && !paths.contains(&extra) {
                paths.push(extra);
            }
        }
        paths
    }

    /// The ssh options, shared by rsync's `-e` and the plain ssh calls.
    pub fn ssh_options(&self) -> Vec<String> {
        let mut options = vec![
            "-p".to_string(),
            self.port.to_string(),
            "-o".to_string(),
            "BatchMode=yes".to_string(),
            "-o".to_string(),
            "ConnectTimeout=10".to_string(),
            "-o".to_string(),
            "StrictHostKeyChecking=accept-new".to_string(),
        ];
        if let Some(key) = &self.identity {
            let key = key.trim();
            if !key.is_empty() {
                options.push("-i".to_string());
                options.push(key.replace('\\', "/"));
            }
        }
        options
    }

    /// An ssh command that talks to this machine.
    fn ssh_command(&self) -> Command {
        let mut command = Command::new(ssh_program());
        command.args(ssh_arguments());
        command.args(self.ssh_options());
        command.arg(&self.target);
        without_console(&mut command);
        command
    }

    /// The ssh command line, for rsync's `-e`.
    fn ssh_shell(&self) -> String {
        let mut parts = vec![quote_shell(&ssh_program())];
        for argument in ssh_arguments() {
            parts.push(quote_shell(&argument));
        }
        for option in self.ssh_options() {
            parts.push(quote_shell(&option));
        }
        parts.join(" ")
    }
}

/// Keeps a child process from opening a console window of its own.
///
/// The app is a window, so a console would pop up on the screen every time a
/// machine is pulled.
fn without_console(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: the child runs without a console of its own.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

/// The ssh program to run, which the user can point elsewhere.
pub fn ssh_program() -> String {
    std::env::var("AI_USAGE_SSH").unwrap_or_else(|_| "ssh".to_string())
}

/// The arguments the ssh program is called with, before the machine options.
fn ssh_arguments() -> Vec<String> {
    match std::env::var("AI_USAGE_SSH_ARGS") {
        Ok(args) => args.split_whitespace().map(|a| a.to_string()).collect(),
        Err(_) => Vec::new(),
    }
}

/// The remote machines we know about, as they are written on disk.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RemoteConfig {
    #[serde(default)]
    pub machines: Vec<RemoteMachine>,
}

impl RemoteConfig {
    /// Reads the config.
    ///
    /// A file that cannot be read is an error and is left alone, so a mistake in
    /// it does not cost the machine list.
    pub fn load(path: &Path) -> Result<RemoteConfig, String> {
        match std::fs::read(path) {
            Ok(body) => {
                serde_json::from_slice(&body).map_err(|e| format!("{}: {e}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(RemoteConfig::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Writes the config, creating the folder it lives in.
    ///
    /// The file is written beside the real one and then moved into place, so a
    /// crash halfway does not leave a half-written file that cannot be read.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let body = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, format!("{body}\n")).map_err(|e| format!("{}: {e}", temp.display()))?;
        std::fs::rename(&temp, path).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// Whether the name is the one this machine's own rows carry.
///
/// A remote machine may not take it: the two would write over each other's
/// rows, and the numbers of both would be a mixture.
pub fn is_reserved_name(name: &str) -> bool {
    name.eq_ignore_ascii_case(crate::store::LOCAL_HOST)
}

/// Where the remote machine list is kept.
pub fn config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("ai-usage-stat").join("remotes.json")
}

/// The folder every machine is mirrored into, when the user does not pick one.
pub fn default_mirror_root() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ai-usage-stat")
}

/// The mirror folder of one machine, when the user does not pick one.
pub fn default_mirror(name: &str) -> PathBuf {
    let safe: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    default_mirror_root().join(safe)
}

/// What one sync moved.
#[derive(Clone, Debug, Default)]
pub struct SyncReport {
    pub name: String,
    /// `rsync`, `wsl+rsync` or `ssh+tar`.
    pub method: String,
    pub files: usize,
    pub bytes: u64,
    pub elapsed_ms: u64,
}

/// Whether rsync can be run here.
pub fn rsync_available() -> bool {
    let mut command = Command::new("rsync");
    command.arg("--version");
    without_console(&mut command);
    command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Pulls the agent files of one machine into its mirror folder.
pub fn sync(machine: &RemoteMachine, agents: &AgentConfig) -> Result<SyncReport, String> {
    sync_with(machine, agents, true)
}

/// Pulls the agent files of one machine, with rsync when there is one.
fn sync_with(
    machine: &RemoteMachine,
    agents: &AgentConfig,
    prefer_rsync: bool,
) -> Result<SyncReport, String> {
    let started = Instant::now();
    let home = machine.mirror_home();
    std::fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
    let (method, files, bytes) = if prefer_rsync {
        // The machine is asked for its rsync while the one of this side is
        // prepared, as the two have to wait for each other anyway.
        let (remote, local) = std::thread::scope(|scope| {
            let remote = scope.spawn(|| remote_rsync(machine));
            let local = scope.spawn(|| local_rsync(machine));
            (remote.join().unwrap_or(None), local.join().unwrap_or(None))
        });
        match (local, remote) {
            // The machine has an rsync, so the paths travel with it.
            (Some(rsync), Some(path)) => {
                let (files, bytes) = sync_rsync(&rsync, machine, agents, &path)?;
                (rsync.name(), files, bytes)
            }
            // Without an rsync on both sides the files come over a tar pipe.
            _ => {
                let (files, bytes) = sync_tar(machine, agents)?;
                ("ssh+tar".to_string(), files, bytes)
            }
        }
    } else {
        let (files, bytes) = sync_tar(machine, agents)?;
        ("ssh+tar".to_string(), files, bytes)
    };
    Ok(SyncReport {
        name: machine.name.clone(),
        method,
        files,
        bytes,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

/// The rsync on the remote machine, with the path it was found at.
///
/// The rsync is looked for where it is usually installed and not only on the
/// path, as the session of a machine often does not have the whole path. A
/// rsync installed by a package manager is often the newer one, and the one of
/// the system the older, so the newer one is the one that is taken.
fn remote_rsync(machine: &RemoteMachine) -> Option<String> {
    let mut command = machine.ssh_command();
    command.arg(
        "for c in rsync /usr/local/bin/rsync /opt/homebrew/bin/rsync /usr/local/opt/rsync/bin/rsync; do \
         p=$(command -v \"$c\" 2>/dev/null) || p=\"$c\"; \
         [ -x \"$p\" ] || continue; \
         echo \"$p|$($p --version 2>/dev/null | head -1)\"; \
         done",
    );
    let Ok(output) = command.output() else {
        return None;
    };
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut old: Option<String> = None;
    for line in text.lines() {
        let Some((path, version)) = line.split_once('|') else {
            continue;
        };
        let path = path.trim().to_string();
        match remote_rsync_version(version) {
            0 => {}
            1 | 2 => {
                if old.is_none() {
                    old = Some(path);
                }
            }
            _ => return Some(path),
        }
    }
    old
}


/// The major version of the rsync that reports this line, or 0 when there is
/// none.
fn remote_rsync_version(text: &str) -> u32 {
    // The line reads "rsync  version 3.5.2  protocol version 33".
    let mut parts = text.split_whitespace();
    while let Some(part) = parts.next() {
        if part == "version" {
            if let Some(number) = parts.next() {
                let major = number.split('.').next().unwrap_or("");
                return major.parse().unwrap_or(0);
            }
            break;
        }
    }
    0
}

/// The rsync of this side: the one installed here, or the one in WSL.
fn local_rsync(machine: &RemoteMachine) -> Option<Rsync> {
    if rsync_available() {
        return Some(Rsync::Native);
    }
    if !wsl_rsync_available() {
        return None;
    }
    wsl_rsync(machine).ok()
}

/// Checks that the machine answers over ssh, and returns its home directory.
pub fn probe(machine: &RemoteMachine) -> Result<String, String> {
    let mut command = machine.ssh_command();
    command.arg("printf 'ai-usage-stat-ok\\n%s\\n' \"$HOME\"");
    let output = command.output().map_err(|e| format!("ssh: {e}"))?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if message.is_empty() { "ssh failed".to_string() } else { message });
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines = text.lines();
    let answer = lines.next().unwrap_or("").trim();
    if answer != "ai-usage-stat-ok" {
        return Err(format!("the machine did not answer: {answer}"));
    }
    Ok(lines.next().unwrap_or("").trim().to_string())
}

/// The paths of a mirrored home, laid out so the collectors find their files.
pub fn mirrored_paths(machine: &RemoteMachine) -> Paths {
    // The mirror keeps the layout of the remote home, and the configuration
    // file says where the files of every agent are, so the same paths work here
    // as they do on the machine itself.
    Paths::from_home(machine.mirror_home(), None, false)
}

/// The rsync that pulls the files: the one installed here, or the one in WSL.
enum Rsync {
    /// The rsync that is installed on this machine.
    Native,
    /// The rsync inside WSL, which reads the paths in its own terms.
    Wsl { key: Option<WslKey> },
}

impl Rsync {
    /// The name of the way the files travel, for the report.
    fn name(&self) -> String {
        match self {
            Rsync::Native => "rsync".to_string(),
            Rsync::Wsl { .. } => "wsl+rsync".to_string(),
        }
    }

    /// The ssh command rsync uses to reach the machine.
    fn ssh_shell(&self, machine: &RemoteMachine) -> String {
        match self {
            Rsync::Native => machine.ssh_shell(),
            Rsync::Wsl { key } => {
                // The ssh of WSL, with the key the machine is configured with.
                let mut parts = vec!["ssh".to_string()];
                parts.push("-p".to_string());
                parts.push(machine.port.to_string());
                for option in [
                    "BatchMode=yes",
                    "ConnectTimeout=10",
                    "StrictHostKeyChecking=accept-new",
                ] {
                    parts.push("-o".to_string());
                    parts.push(option.to_string());
                }
                if let Some(key) = key {
                    parts.push("-i".to_string());
                    parts.push(key.path.clone());
                }
                parts.join(" ")
            }
        }
    }

    /// The command that runs rsync with these arguments.
    fn command(&self, args: &[String]) -> Command {
        let mut command = match self {
            Rsync::Native => Command::new("rsync"),
            Rsync::Wsl { .. } => {
                let mut command = Command::new("wsl.exe");
                command.arg("-e").arg("rsync");
                command
            }
        };
        command.args(args);
        without_console(&mut command);
        command
    }

    /// Where the files land, in the terms of this rsync.
    fn destination(&self, machine: &RemoteMachine) -> Result<String, String> {
        let home = machine.mirror_home();
        match self {
            Rsync::Native => Ok(home.to_string_lossy().replace('\\', "/")),
            Rsync::Wsl { .. } => wsl_path(&home).ok_or_else(|| {
                "the mirror is not on a drive, so WSL cannot write to it".to_string()
            }),
        }
    }
}

/// The rsync command line that pulls one machine, so it can be read and checked.
///
/// The paths are given one by one, instead of one rule for each of them, as
/// the rules of a new rsync do not reach an old one over the wire.
fn rsync_arguments(
    rsync: &Rsync,
    machine: &RemoteMachine,
    paths: &[String],
    remote_rsync: &str,
) -> Result<Vec<String>, String> {
    let mut args = vec![
        "-a".to_string(),
        "--delete".to_string(),
        "--partial".to_string(),
        "--prune-empty-dirs".to_string(),
        "--out-format=%l".to_string(),
        // The paths keep the place they have under the home, so the collectors
        // find them where they expect them.
        "--relative".to_string(),
    ];
    // The machine starts in its home, so the paths are relative to it.
    args.push(format!(
        "--rsync-path=cd {} && {}",
        quote(machine.remote_home.trim_end_matches('/')),
        quote(remote_rsync)
    ));
    args.push("-e".to_string());
    args.push(rsync.ssh_shell(machine));
    for path in paths {
        args.push(format!("{}:./{path}", machine.target));
    }
    args.push(rsync.destination(machine)?);
    Ok(args)
}

/// The paths the remote really has, so a missing one is not a failure.
fn remote_paths(machine: &RemoteMachine, agents: &AgentConfig) -> Result<Vec<String>, String> {
    let mut list = String::new();
    for path in machine.sync_paths(agents) {
        list.push(' ');
        list.push_str(&quote(&path));
    }
    let command = format!(
        "cd {home} || exit 9; \
         for p in{list}; do [ -e \"$p\" ] && echo \"$p\"; done; exit 0",
        home = quote(machine.remote_home.trim_end_matches('/')),
        list = list,
    );
    let mut ssh = machine.ssh_command();
    ssh.arg(command);
    let output = ssh.output().map_err(|e| format!("ssh: {e}"))?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if message.is_empty() { "ssh failed".to_string() } else { message });
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(text
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect())
}

/// Syncs with rsync, so only the changed files travel.
///
/// Every path travels alone, and the paths that do not write to the same place
/// travel at the same time, so the pull does not wait for one path after the
/// other.
fn sync_rsync(
    rsync: &Rsync,
    machine: &RemoteMachine,
    agents: &AgentConfig,
    remote_rsync: &str,
) -> Result<(usize, u64), String> {
    let paths = remote_paths(machine, agents)?;
    let groups = path_groups(&paths);
    let mut files = 0usize;
    let mut bytes = 0u64;
    for chunk in groups.chunks(SYNC_PARALLEL) {
        let results: Vec<Result<(usize, u64), String>> = std::thread::scope(|scope| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|group| {
                    scope.spawn(move || sync_group(rsync, machine, group, remote_rsync))
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap_or_else(|_| Err("the pull panicked".to_string())))
                .collect()
        });
        for result in results {
            let (group_files, group_bytes) = result?;
            files += group_files;
            bytes += group_bytes;
        }
    }
    Ok((files, bytes))
}

/// Pulls one group of paths with rsync.
fn sync_group(
    rsync: &Rsync,
    machine: &RemoteMachine,
    paths: &[String],
    remote_rsync: &str,
) -> Result<(usize, u64), String> {
    let args = rsync_arguments(rsync, machine, paths, remote_rsync)?;
    run_rsync(rsync, &args)
}

/// Runs rsync with these arguments and counts what it brought.
fn run_rsync(rsync: &Rsync, args: &[String]) -> Result<(usize, u64), String> {
    let mut command = rsync.command(args);
    let output = command.output().map_err(|e| format!("rsync: {e}"))?;
    // The code 23 means that some files could not be taken, so the rest is
    // there and the pull is not a failure.
    if !output.status.success() && output.status.code() != Some(23) {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if message.is_empty() { "rsync failed".to_string() } else { message });
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut files = 0usize;
    let mut bytes = 0u64;
    for line in text.lines() {
        if let Ok(size) = line.trim().parse::<u64>() {
            files += 1;
            bytes += size;
        }
    }
    Ok((files, bytes))
}

/// The files that sit beside a database: the log of the writes that are not in
/// the database yet, and the memory that goes with it.
///
/// A database that is read without them may miss what was written last, or may
/// not open at all.
fn database_companions(path: &str) -> Vec<String> {
    let last = path.rsplit('/').next().unwrap_or_default();
    if !last.contains('.') {
        return Vec::new();
    }
    vec![format!("{path}-wal"), format!("{path}-shm")]
}

/// The paths in groups that do not overlap, so they can be pulled at the same
/// time.
///
/// A path inside another one has to travel with it, as the two write to the
/// same place.
fn path_groups(paths: &[String]) -> Vec<Vec<String>> {
    let mut sorted: Vec<&String> = paths.iter().collect();
    // A path comes before the ones inside it.
    sorted.sort();
    let mut groups: Vec<Vec<String>> = Vec::new();
    for path in sorted {
        let inside = groups.iter_mut().find(|group| {
            group.iter().any(|other| path.starts_with(&format!("{other}/")))
        });
        match inside {
            Some(group) => group.push(path.clone()),
            None => groups.push(vec![path.clone()]),
        }
    }
    groups
}

/// The WSL path of a Windows path: `C:\Users\roc` is `/mnt/c/Users/roc`.
///
/// The Windows drives are mounted in WSL under `/mnt`, with the letter of the
/// drive in lower case. A path that is not on a drive has no WSL path.
fn wsl_path(path: &Path) -> Option<String> {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut parts = text.split('/');
    let drive = parts.next()?;
    let letter = drive.chars().next()?.to_ascii_lowercase();
    if drive.len() != 2 || !drive.ends_with(':') || !letter.is_ascii_alphabetic() {
        return None;
    }
    let rest: Vec<&str> = parts.collect();
    Some(format!("/mnt/{letter}/{}", rest.join("/")))
}

/// The private key inside WSL, where ssh is willing to read it.
struct WslKey {
    /// The path of the copy inside WSL.
    path: String,
}

impl Drop for WslKey {
    fn drop(&mut self) {
        let mut command = Command::new("wsl.exe");
        command.arg("-e").arg("rm").arg("-f").arg(&self.path);
        without_console(&mut command);
        let _ = command
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// The rsync of WSL, with the key the machine is configured with.
///
/// WSL's ssh refuses a key that others may read, and a file on a Windows
/// drive is readable by everyone, so the key is copied into WSL with the
/// permissions ssh wants. Without a key in the configuration the ssh of WSL
/// uses its own.
fn wsl_rsync(machine: &RemoteMachine) -> Result<Rsync, String> {
    // The mirror has to be on a drive, as WSL only knows those.
    wsl_path(&machine.mirror_home()).ok_or_else(|| {
        "the mirror is not on a drive, so WSL cannot write to it".to_string()
    })?;
    let mut key = None;
    if let Some(identity) = &machine.identity {
        let identity = identity.trim();
        if !identity.is_empty() {
            let source = wsl_path(Path::new(identity)).ok_or_else(|| {
                format!("the key {identity} is not on a drive, so WSL cannot read it")
            })?;
            // The name is of its own, so two machines never share a copy.
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let copy = format!(
                "/tmp/ai-usage-stat-key-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            );
            wsl_sh(&format!(
                "cp {source} {copy} && chmod 600 {copy}",
                source = quote(&source),
                copy = quote(&copy)
            ))?;
            key = Some(WslKey { path: copy });
        }
    }
    Ok(Rsync::Wsl { key })
}

/// Runs a shell command inside WSL.
fn wsl_sh(command: &str) -> Result<(), String> {
    let mut process = Command::new("wsl.exe");
    process.arg("-e").arg("sh").arg("-c").arg(command);
    without_console(&mut process);
    let output = process.output().map_err(|e| format!("wsl: {e}"))?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if message.is_empty() { "wsl failed".to_string() } else { message });
    }
    Ok(())
}

/// Whether WSL has an rsync that can be used.
fn wsl_rsync_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let mut command = Command::new("wsl.exe");
        command.arg("-e").arg("rsync").arg("--version");
        without_console(&mut command);
        command
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    })
}

/// The command that runs on the remote and streams the files we want.
fn tar_remote_command(machine: &RemoteMachine, agents: &AgentConfig) -> String {
    // Only the paths the remote really has are archived, so a missing one is not a
    // failure. The loop is plain shell, as macOS has no find with -maxdepth.
    // The files are counted on the remote and the number goes to its error
    // output, so the archive on the standard output is left alone.
    let mut list = String::new();
    for path in machine.sync_paths(agents) {
        list.push(' ');
        list.push_str(&quote(&path));
    }
    format!(
        "cd {home} || exit 9; \
         {{ for p in{list}; do [ -e \"$p\" ] && find \"$p\" -type f -print; done; }} | wc -l >&2; \
         for p in{list}; do [ -e \"$p\" ] && echo \"$p\"; done | tar -cf - -T -",
        home = quote(machine.remote_home.trim_end_matches('/')),
        list = list,
    )
}

/// The message of a pull that failed, with an empty archive turned into
/// something the reader understands.
fn pull_error(message: String, fallback: &str) -> String {
    let message = message.trim().to_string();
    if message.contains("empty archive") || message.contains("no files") {
        return "there is nothing to pull on that machine".to_string();
    }
    if message.is_empty() {
        fallback.to_string()
    } else {
        message
    }
}

/// Syncs with a tar pipe over ssh, for the machines without rsync.
fn sync_tar(machine: &RemoteMachine, agents: &AgentConfig) -> Result<(usize, u64), String> {
    let home = machine.mirror_home();
    let remote = tar_remote_command(machine, agents);
    let mut ssh = machine.ssh_command();
    ssh.arg(remote);
    ssh.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut reader = ssh.spawn().map_err(|e| format!("ssh: {e}"))?;

    let mut tar = Command::new("tar");
    tar.arg("-xf")
        .arg("-")
        .arg("-C")
        .arg(&home);
    tar.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
    without_console(&mut tar);
    let mut writer = tar.spawn().map_err(|e| format!("tar: {e}"))?;

    let ssh_errors = reader.stderr.take().map(drain);
    let tar_errors = writer.stderr.take().map(drain);
    let bytes = {
        let mut out = reader.stdout.take().expect("piped stdout");
        let mut into = writer.stdin.take().expect("piped stdin");
        std::io::copy(&mut out, &mut into).map_err(|e| format!("copy: {e}"))?
    };
    let tar_status = writer.wait().map_err(|e| format!("tar: {e}"))?;
    let ssh_status = reader.wait().map_err(|e| format!("ssh: {e}"))?;
    let ssh_message = ssh_errors.map(|h| h.join().unwrap_or_default()).unwrap_or_default();
    let tar_message = tar_errors.map(|h| h.join().unwrap_or_default()).unwrap_or_default();
    if !ssh_status.success() {
        return Err(pull_error(ssh_message, "ssh failed"));
    }
    if !tar_status.success() {
        return Err(pull_error(tar_message, "tar failed"));
    }
    // The files are counted by the remote, the bytes are what came over the wire.
    let files = ssh_message
        .lines()
        .find_map(|line| line.trim().parse::<usize>().ok())
        .unwrap_or(0);
    Ok((files, bytes))
}

/// Reads a pipe to the end on its own thread, so a chatty command cannot fill it.
fn drain(mut pipe: impl std::io::Read + Send + 'static) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut buffer = Vec::new();
        let _ = pipe.read_to_end(&mut buffer);
        String::from_utf8_lossy(&buffer).into_owned()
    })
}

/// Quotes a path for the remote shell.
fn quote(value: &str) -> String {
    if value.chars().any(|c| " \t'\"$`|&;<>()*?".contains(c)) {
        format!("'{}'", value.replace('\'', "'\\''"))
    } else {
        value.to_string()
    }
}

/// Quotes a word for a shell command line.
///
/// The command line is read by a shell, so a word with a space or a special
/// character in it has to be quoted.
fn quote_shell(value: &str) -> String {
    if value.is_empty() {
        return "\"\"".to_string();
    }
    if value
        .chars()
        .all(|c| c.is_alphanumeric() || "-_./=:@,+".contains(c))
    {
        return value.to_string();
    }
    // Double quotes hold a space together. A backslash is left alone, as a
    // Windows path is full of them.
    format!("\"{}\"", value.replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ssh program and its arguments, set for the length of a test and put
    /// back afterwards, so the other tests are not affected.
    struct EnvGuard {
        program: Option<String>,
        arguments: Option<String>,
    }

    impl EnvGuard {
        fn set(program: &str, arguments: &str) -> EnvGuard {
            let guard = EnvGuard {
                program: std::env::var("AI_USAGE_SSH").ok(),
                arguments: std::env::var("AI_USAGE_SSH_ARGS").ok(),
            };
            unsafe {
                std::env::set_var("AI_USAGE_SSH", program);
                std::env::set_var("AI_USAGE_SSH_ARGS", arguments);
            }
            guard
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            unsafe {
                match &self.program {
                    Some(value) => std::env::set_var("AI_USAGE_SSH", value),
                    None => std::env::remove_var("AI_USAGE_SSH"),
                }
                match &self.arguments {
                    Some(value) => std::env::set_var("AI_USAGE_SSH_ARGS", value),
                    None => std::env::remove_var("AI_USAGE_SSH_ARGS"),
                }
            }
        }
    }

    fn machine(name: &str, mirror: PathBuf) -> RemoteMachine {
        RemoteMachine {
            name: name.to_string(),
            target: "user@host".to_string(),
            port: 22,
            identity: None,
            remote_home: "/home/user".to_string(),
            mirror,
            extra_paths: Vec::new(),
            enabled: true,
        }
    }

    /// The tar path, checked without a server: a fake ssh hands back a tar of a
    /// local folder, and the files have to land in the mirror.
    #[cfg(windows)]
    #[test]
    fn tar_sync_pulls_the_files() {
        let root = std::env::temp_dir().join("ai-usage-stat-remote-test");
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        std::fs::create_dir_all(home.join(".claude/projects")).unwrap();
        std::fs::write(home.join(".claude/projects/a.jsonl"), "{}\n").unwrap();
        let script = root.join("fake_ssh.cmd");
        // The count of the files is written to the error output, like the real
        // machine does it.
        std::fs::write(
            &script,
            format!(
                "@echo off\r\necho 1 1>&2\r\ntar -cf - -C \"{}\" .claude/projects\r\n",
                home.to_string_lossy().replace('\\', "/")
            ),
        )
        .unwrap();
        let _env = EnvGuard::set("cmd", &format!("/c {}", script.to_string_lossy()));
        let machine = machine("test", root.join("mirror"));
        // The tar path is asked for, so the test runs whether rsync is there or not.
        let report = sync_with(&machine, &AgentConfig::defaults(), false).expect("sync");
        assert_eq!(report.method, "ssh+tar");
        assert!(root.join("mirror/home/.claude/projects/a.jsonl").exists());
        assert_eq!(report.files, 1);
        assert!(report.bytes > 0);
    }

    /// The rsync command line, read to be sure it pulls the right files.
    #[test]
    fn rsync_arguments_pull_the_agent_paths() {
        let machine = RemoteMachine {
            name: "server".to_string(),
            target: "user@host".to_string(),
            port: 2222,
            identity: None,
            remote_home: "/home/user".to_string(),
            mirror: PathBuf::from("C:/tmp/mirror"),
            extra_paths: Vec::new(),
            enabled: true,
        };
        let paths = vec![".claude/projects".to_string()];
        let args = rsync_arguments(&Rsync::Native, &machine, &paths, "/usr/bin/rsync").expect("arguments");
        assert!(args.contains(&"user@host:./.claude/projects".to_string()));
        assert!(args
            .iter()
            .any(|a| a == "--rsync-path=cd /home/user && /usr/bin/rsync"));
        assert!(args.iter().any(|a| a.contains("-p 2222")));
        assert_eq!(args.last().unwrap(), "C:/tmp/mirror/home");
    }

    /// The version on the machine tells which one is the better rsync.
    #[test]
    fn the_version_of_the_machine_is_read() {
        assert_eq!(remote_rsync_version("rsync  version 3.5.2  protocol version 33"), 3);
        assert_eq!(remote_rsync_version("rsync  version 2.6.9  protocol version 29"), 2);
        assert_eq!(remote_rsync_version(""), 0);
    }

    /// The rsync of WSL reads the mirror and the key in WSL's own terms.
    #[test]
    fn wsl_rsync_arguments_use_the_wsl_paths() {
        let machine = RemoteMachine {
            name: "server".to_string(),
            target: "user@host".to_string(),
            port: 2222,
            identity: None,
            remote_home: "/home/user".to_string(),
            mirror: PathBuf::from("C:/tmp/mirror"),
            extra_paths: Vec::new(),
            enabled: true,
        };
        let paths = vec![".claude/projects".to_string()];
        let key = WslKey {
            path: "/tmp/ai-usage-stat-key-1".to_string(),
        };
        let args = rsync_arguments(
            &Rsync::Wsl { key: Some(key) },
            &machine,
            &paths,
            "/usr/bin/rsync",
        )
        .expect("arguments");
        assert!(args.contains(&"user@host:./.claude/projects".to_string()));
        assert_eq!(args.last().unwrap(), "/mnt/c/tmp/mirror/home");
        let ssh = args.iter().find(|a| a.starts_with("ssh ")).unwrap();
        assert!(ssh.contains("-i /tmp/ai-usage-stat-key-1"));
    }

    /// A path inside another one travels with it, as the two write to the
    /// same place.
    #[test]
    fn nested_paths_travel_together() {
        let paths = vec![
            ".claude/projects".to_string(),
            ".claude".to_string(),
            ".pi/sessions".to_string(),
        ];
        let groups = path_groups(&paths);
        assert_eq!(groups.len(), 2);
        let claude = groups
            .iter()
            .find(|group| group.contains(&".claude".to_string()))
            .expect("the group of .claude");
        assert!(claude.contains(&".claude/projects".to_string()));
        let pi = groups
            .iter()
            .find(|group| group.contains(&".pi/sessions".to_string()))
            .expect("the group of .pi");
        assert_eq!(pi.len(), 1);
    }

    /// A Windows path is a WSL path under `/mnt`.
    #[test]
    fn a_windows_path_becomes_a_wsl_path() {
        assert_eq!(
            wsl_path(Path::new(r"C:\Users\roc\.ssh\id_rsa")).unwrap(),
            "/mnt/c/Users/roc/.ssh/id_rsa"
        );
        assert_eq!(
            wsl_path(Path::new("R:/temp/mac13")).unwrap(),
            "/mnt/r/temp/mac13"
        );
        // A path that is not on a drive has no WSL path.
        assert!(wsl_path(Path::new(r"\\server\share\key")).is_none());
    }

    /// The tar command runs on macOS too, which has no find with -maxdepth.
    #[test]
    fn tar_command_is_portable() {
        let machine = RemoteMachine {
            name: "server".to_string(),
            target: "user@host".to_string(),
            port: 22,
            identity: None,
            remote_home: "/Users/roc".to_string(),
            mirror: PathBuf::from("C:/tmp/mirror"),
            extra_paths: Vec::new(),
            enabled: true,
        };
        let command = tar_remote_command(&machine, &AgentConfig::defaults());
        assert!(command.starts_with("cd /Users/roc || exit 9;"));
        assert!(command.contains("; do [ -e \"$p\" ] && echo \"$p\"; done | tar -cf - -T -"));
        assert!(!command.contains("-maxdepth"));
    }

    /// A home that is not there says so, instead of the tar complaining about an
    /// archive of nothing.
    #[test]
    fn a_missing_home_is_not_an_empty_archive() {
        let machine = RemoteMachine {
            name: "server".to_string(),
            target: "user@host".to_string(),
            port: 22,
            identity: None,
            remote_home: "/Users/nobody".to_string(),
            mirror: PathBuf::from("C:/tmp/mirror"),
            extra_paths: Vec::new(),
            enabled: true,
        };
        let command = tar_remote_command(&machine, &AgentConfig::defaults());
        assert!(command.contains("|| exit 9"));
    }

    /// The pull list of the default configuration holds the places of the agents.
    #[test]
    fn the_pull_list_holds_the_agent_folders() {
        let machine = RemoteMachine {
            name: "server".to_string(),
            target: "user@host".to_string(),
            port: 22,
            identity: None,
            remote_home: "/home/user".to_string(),
            mirror: PathBuf::from("C:/tmp/mirror"),
            extra_paths: Vec::new(),
            enabled: true,
        };
        let paths = machine.sync_paths(&AgentConfig::defaults());
        assert!(paths.contains(&".claude/projects".to_string()));
        // A database is asked for by its own name and not with the folder
        // around it, as that folder can hold gigabytes.
        assert!(paths.contains(&".local/share/opencode/opencode.db".to_string()));
        assert!(!paths.contains(&".local/share/opencode".to_string()));
        // The files that sit beside it come as well.
        assert!(paths.contains(&".local/share/opencode/opencode.db-wal".to_string()));
        assert!(paths.contains(&".local/share/opencode/opencode.db-shm".to_string()));
        // The database of Hermes on macOS and the one of the data folder.
        assert!(paths.contains(&".hermes/state.db".to_string()));
        assert!(paths.contains(&".local/share/hermes/state.db".to_string()));
        assert!(paths.contains(&".minimax/sqlite.db".to_string()));
        assert!(paths.contains(&".minimax/v2/sqlite/runtime-state.sqlite".to_string()));
        // The roaming folder of Windows is not on the machine that is pulled.
        assert!(!paths.iter().any(|path| path.contains("globalStorage")));
    }

    /// The machine list survives a round trip through the file.
    #[test]
    fn config_round_trip() {
        let root = std::env::temp_dir().join("ai-usage-stat-remote-config");
        let _ = std::fs::remove_dir_all(&root);
        let path = root.join("remotes.json");
        let config = RemoteConfig {
            machines: vec![RemoteMachine {
                name: "server".to_string(),
                target: "user@host".to_string(),
                port: 2222,
                identity: Some("C:/keys/id".to_string()),
                remote_home: "/home/user".to_string(),
                mirror: root.join("mirror"),
                extra_paths: vec![".config/foo".to_string()],
                enabled: true,
            }],
        };
        config.save(&path).expect("save");
        let loaded = RemoteConfig::load(&path).expect("load");
        assert_eq!(loaded.machines, config.machines);
    }

    /// A machine list that cannot be read is an error, so it is not written over
    /// with an empty one.
    #[test]
    fn a_broken_machine_list_is_an_error() {
        let root = std::env::temp_dir().join("ai-usage-stat-remote-broken");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("mkdir");
        let path = root.join("remotes.json");
        std::fs::write(&path, "{ not json").expect("write");
        assert!(RemoteConfig::load(&path).is_err());
        // There is no file yet: that is no machines, and no error.
        let missing = root.join("nothing.json");
        assert!(RemoteConfig::load(&missing).expect("load").machines.is_empty());
    }

    /// The name of this machine is not up for grabs.
    #[test]
    fn the_name_of_this_machine_is_reserved() {
        assert!(is_reserved_name("local"));
        assert!(is_reserved_name("LOCAL"));
        assert!(!is_reserved_name("mac13"));
    }

    /// A word with a space or a special character in it is quoted.
    #[test]
    fn a_word_with_a_space_is_quoted() {
        assert_eq!(quote_shell("ssh"), "ssh");
        assert_eq!(quote_shell("C:/keys/id"), "C:/keys/id");
        assert_eq!(quote_shell("C:/my keys/id"), "\"C:/my keys/id\"");
        assert_eq!(quote_shell("a&b"), "\"a&b\"");
    }
}

