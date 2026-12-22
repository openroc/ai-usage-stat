//! Remote machines: pull their agent files over ssh, then count them here.
//!
//! A remote machine is a name, an ssh target and a home directory. Its agent
//! files are mirrored into a local folder with rsync, or with a tar pipe over
//! ssh when rsync is not installed, and the mirror is then read like a home
//! directory. Every rescan syncs again, so only the changed files travel.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::agents::AgentConfig;
use crate::paths::{Paths, Roots};

fn default_port() -> u16 {
    22
}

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
                if !paths.contains(&path) {
                    paths.push(path);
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
    /// `rsync` or `ssh+tar`.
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

/// Pulls the agent files of one machine, with rsync when it is there.
fn sync_with(
    machine: &RemoteMachine,
    agents: &AgentConfig,
    prefer_rsync: bool,
) -> Result<SyncReport, String> {
    let started = Instant::now();
    let home = machine.mirror_home();
    std::fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
    let (method, files, bytes) = if prefer_rsync && rsync_available() {
        let (files, bytes) = sync_rsync(machine, agents)?;
        ("rsync".to_string(), files, bytes)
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

/// The rsync include rules that pull one path and the folders above it.
fn include_rules(path: &str) -> Vec<String> {
    let mut rules = Vec::new();
    let mut acc = String::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        acc.push('/');
        acc.push_str(part);
        rules.push(format!("{acc}/"));
    }
    rules.push(acc.clone());
    rules.push(format!("{acc}/***"));
    rules
}

/// The rsync command line that pulls one machine, so it can be read and checked.
pub fn rsync_arguments(machine: &RemoteMachine, agents: &AgentConfig) -> Vec<String> {
    let mut args = vec![
        "-a".to_string(),
        "--delete".to_string(),
        "--partial".to_string(),
        "--prune-empty-dirs".to_string(),
        "--out-format=%l".to_string(),
    ];
    for path in machine.sync_paths(agents) {
        for rule in include_rules(&path) {
            args.push(format!("--include={rule}"));
        }
    }
    args.push("--exclude=*".to_string());
    args.push("-e".to_string());
    args.push(machine.ssh_shell());
    args.push(format!("{}:{}", machine.target, machine.remote_home.trim_end_matches('/')));
    args.push(machine.mirror_home().to_string_lossy().replace('\\', "/"));
    args
}

/// Syncs with rsync, so only the changed files travel.
fn sync_rsync(machine: &RemoteMachine, agents: &AgentConfig) -> Result<(usize, u64), String> {
    let mut command = Command::new("rsync");
    command.args(rsync_arguments(machine, agents));
    without_console(&mut command);
    let output = command.output().map_err(|e| format!("rsync: {e}"))?;
    if !output.status.success() {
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
        let args = rsync_arguments(&machine, &AgentConfig::defaults());
        assert!(args.contains(&"--include=/.claude/projects/***".to_string()));
        assert!(args.contains(&"--include=/.local/share/opencode/***".to_string()));
        assert!(args.contains(&"--exclude=*".to_string()));
        assert!(args.contains(&"user@host:/home/user".to_string()));
        assert!(args.iter().any(|a| a.contains("-p 2222")));
        assert_eq!(args.last().unwrap(), "C:/tmp/mirror/home");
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

    /// The pull list of the default configuration holds the folders of the agents.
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
        assert!(paths.contains(&".local/share/opencode".to_string()));
        assert!(paths.contains(&".local/share/hermes".to_string()));
        assert!(paths.contains(&".minimax".to_string()));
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

