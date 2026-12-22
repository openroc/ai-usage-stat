//! The dashboard: a native Rune window over the usage cache.
//!
//! The heavy work (reading the agents, caching and aggregating) runs on Rune's task pool
//! through `Latest`, so the window stays responsive while a scan is running.

// A release build is a windowed app, so no console pops up behind it. Debug builds
// keep the console, where the runtime's diagnostics are worth reading.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use ai_usage_core::remote;
use ai_usage_core::{
    Agent, AgentConfig, Filter, Paths, RemoteMachine, Report, SyncReport, fmt_cost, fmt_tokens,
};
use rune::{App, AppSpec, Cx, El, Icon, Latest, TextEdit, Titlebar, Tx, col, el, row, text};
use rune_kit::{
    BarChart, Button, ButtonVariant, Card, Cell, Field, IconButton, IconButtonVariant, Kit, LineChart,
    Table, TableColumn, TextInput,
};

/// The height of the header, which is also the window's titlebar.
const HEADER_HEIGHT: f32 = 56.0;

/// The app's icon: the taskbar, the window's title bar and Alt+Tab.
const APP_ICON: &[u8] = include_bytes!("../assets/icon.png");

/// The glyph of the minimize button: a line near the bottom of the square.
static MINIMIZE_ICON: Icon = Icon {
    name: "app-minimize",
    view: 16.0,
    body: r#"<path d="M3 12.25H13" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};
/// The glyph of the maximize button: a square.
static MAXIMIZE_ICON: Icon = Icon {
    name: "app-maximize",
    view: 16.0,
    body: r#"<rect x="3.25" y="3.25" width="9.5" height="9.5" rx="1.25" stroke="currentColor" stroke-width="1.25"/>"#,
};
/// The glyph of the restore button: two squares, one behind the other.
static RESTORE_ICON: Icon = Icon {
    name: "app-restore",
    view: 16.0,
    body: r#"<rect x="3.25" y="5.75" width="8" height="7" rx="1" stroke="currentColor" stroke-width="1.25"/><path d="M6 5.75V4.5A1.25 1.25 0 0 1 7.25 3.25h4.25A1.25 1.25 0 0 1 12.75 4.5v4.25A1.25 1.25 0 0 1 11.5 10h-1.25" stroke="currentColor" stroke-width="1.25"/>"#,
};
/// The glyph of the close button: a cross.
static CLOSE_ICON: Icon = Icon {
    name: "app-close",
    view: 16.0,
    body: r#"<path d="M4.25 11.75L11.75 4.25" stroke="currentColor"/><path d="M11.75 11.75L4.25 4.25" stroke="currentColor"/>"#,
};

struct Outcome {
    report: Report,
    sync: SyncReport,
    hosts: Vec<String>,
    /// What the last sync did, one note per remote machine.
    notes: Vec<(String, String)>,
    /// The machines that could not be pulled, so they are tried again.
    failed: Vec<String>,
    error: Option<String>,
    /// Whether the local machine was read in this scan.
    local: bool,
    /// The machine the numbers belong to.
    host: Option<String>,
    /// The agent configuration, read again when the scan started.
    agents: AgentConfig,
    /// Why the agent configuration could not be read, when it could not.
    config_error: Option<String>,
}

/// The numbers that were put together in the background.
struct Refresh {
    report: Report,
    /// The tokens every agent has, for the machine that is shown.
    agent_totals: Vec<(Agent, i64)>,
    /// The machine the numbers belong to.
    host: Option<String>,
    /// The scan that was running when the numbers were asked for.
    epoch: u64,
}

/// The numbers of a machine that were shown, kept so they can be shown again
/// without reading the cache again.
#[derive(Clone)]
struct Cached {
    /// The filter the numbers belong to.
    key: String,
    /// The scan that was running when the numbers were built.
    epoch: u64,
    report: Report,
    /// The tokens every agent has, for the same filter.
    agent_totals: Vec<(Agent, i64)>,
}

/// What a connection test found.
struct ProbeOutcome {
    ok: bool,
    message: String,
    /// The home directory the machine reported, when it answered.
    home: Option<String>,
}

/// The scan that opening a machine asks for, if any.
///
/// Only a remote machine that was not pulled yet is pulled; the local machine and
/// the machines that were pulled already only change what is shown.
fn scan_for_host(
    host: Option<&str>,
    remotes: &[RemoteMachine],
    pulled: &[String],
) -> Option<Scan> {
    let name = host?;
    if !remotes.iter().any(|m| m.name == name) {
        return None;
    }
    if pulled.iter().any(|p| p == name) {
        return None;
    }
    Some(Scan::Remote(name.to_string()))
}

/// The name of the filter the numbers are shown for.
fn filter_key(agents: &[Agent], days: Option<i64>, host: Option<&str>) -> String {
    let agents: Vec<&str> = agents.iter().map(|a| a.as_str()).collect();
    format!(
        "{}|{}|{}",
        agents.join(","),
        days.unwrap_or_default(),
        host.unwrap_or_default()
    )
}

/// The filter the report and the cache work with.
fn filter_for(agents: &[Agent], days: Option<i64>, host: Option<String>) -> Filter {
    Filter {
        // An empty list is not every agent, it is no agent at all.
        agents: Some(agents.to_vec()),
        since: days.map(|d| ai_usage_core::now_millis() - d * 24 * 60 * 60 * 1000),
        until: None,
        hosts: host.map(|h| vec![h]),
    }
}

/// What a scan should do.
#[derive(Clone, Debug, PartialEq)]
enum Scan {
    /// The local machine only, as at startup.
    Local,
    /// One remote machine: pull its files and read the mirror.
    Remote(String),
    /// The local machine and every remote.
    All,
}

#[derive(Clone, PartialEq)]
struct ScanRequest {
    agents: Vec<Agent>,
    days: Option<i64>,
    host: Option<String>,
    /// The remote machines to pull from.
    remotes: Vec<RemoteMachine>,
    /// Whether the remote files are pulled first, or only read from the mirror.
    sync_remotes: bool,
    /// Whether the local machine is read too.
    local: bool,
}

impl ScanRequest {
    /// The filter the report and the cache work with.
    fn filter(&self) -> Filter {
        filter_for(&self.agents, self.days, self.host.clone())
    }
}

/// The fields of the remote machine form.
struct RemoteForm {
    /// The machine being edited, when the form edits one.
    editing: Option<String>,
    name: TextEdit,
    target: TextEdit,
    port: TextEdit,
    identity: TextEdit,
    remote_home: TextEdit,
    mirror: TextEdit,
    extra: TextEdit,
    /// Why the form refuses to save.
    error: Option<String>,
    /// What the last connection test found.
    note: Option<String>,
}

impl RemoteForm {
    fn new() -> RemoteForm {
        RemoteForm {
            editing: None,
            name: TextEdit::default(),
            target: TextEdit::default(),
            port: TextEdit::new("22"),
            identity: TextEdit::default(),
            remote_home: TextEdit::default(),
            mirror: TextEdit::default(),
            extra: TextEdit::default(),
            error: None,
            note: None,
        }
    }

    /// The form of a machine we already know.
    fn of(machine: &RemoteMachine) -> RemoteForm {
        RemoteForm {
            editing: Some(machine.name.clone()),
            name: TextEdit::new(machine.name.clone()),
            target: TextEdit::new(machine.target.clone()),
            port: TextEdit::new(machine.port.to_string()),
            identity: TextEdit::new(machine.identity.clone().unwrap_or_default()),
            remote_home: TextEdit::new(machine.remote_home.clone()),
            mirror: TextEdit::new(machine.mirror.to_string_lossy().into_owned()),
            extra: TextEdit::new(machine.extra_paths.join(", ")),
            error: None,
            note: None,
        }
    }

    /// Why the port is not a number, when it is not one.
    fn port_error(&self) -> Option<String> {
        let port = self.port.text.trim();
        if port.is_empty() {
            return None;
        }
        match port.parse::<u16>() {
            Ok(_) => None,
            Err(_) => Some(format!("The port must be a number, not {port}")),
        }
    }

    /// The machine the form describes.
    fn machine(&self) -> RemoteMachine {
        let name = self.name.text.trim().to_string();
        let identity = self.identity.text.trim().to_string();
        RemoteMachine {
            mirror: if self.mirror.text.trim().is_empty() {
                remote::default_mirror(&name)
            } else {
                PathBuf::from(self.mirror.text.trim())
            },
            name,
            target: self.target.text.trim().to_string(),
            port: self.port.text.trim().parse::<u16>().unwrap_or(22),
            identity: (!identity.is_empty()).then_some(identity),
            remote_home: self.remote_home.text.trim().to_string(),
            extra_paths: self
                .extra
                .text
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            enabled: true,
        }
    }
}

struct State {
    scan: Latest<Outcome>,
    refresh: Latest<Refresh>,
    probe: Latest<ProbeOutcome>,
    paths: Paths,
    report: Report,
    /// The tokens every agent has on the machine that is shown, so the sidebar
    /// lists only the agents that have something to show.
    agent_totals: Vec<(Agent, i64)>,
    /// The numbers of the machines that were shown, so they can be shown again
    /// without reading the cache again.
    reports: Vec<Cached>,
    /// Counts the scans that landed, so a report that was built in the background
    /// and is older than the last scan is dropped.
    epoch: u64,
    table: rune_kit::TableState,
    /// The agents that are shown.
    agents: Vec<Agent>,
    /// The agents that were switched off, so an agent that is switched on in the
    /// configuration file shows up without taking the choice of the user away.
    excluded: Vec<Agent>,
    days: Option<i64>,
    /// The machine the numbers belong to, or None for all of them.
    host: Option<String>,
    /// The machines the cache knows about.
    hosts: Vec<String>,
    /// The remote machines we pull files from.
    remotes: Vec<RemoteMachine>,
    /// Why the machine list could not be read, when it could not.
    ///
    /// The list is not written over then, so a mistake in it does not cost the
    /// machines that are in it.
    remotes_error: Option<String>,
    /// The remote machines that were pulled already in this run.
    pulled: Vec<String>,
    /// The machine the numbers on screen belong to, or None for all of them.
    ///
    /// While it is not the machine that is picked, the numbers of that machine are
    /// still on their way, and the button says so.
    report_host: Option<String>,
    /// Whether the local machine was read already in this run.
    local_scanned: bool,
    /// The remote machine form, open while one is added or edited.
    form: Option<RemoteForm>,
    /// What the last sync did, one note per remote machine.
    synced: Vec<(String, String)>,
    status: String,
    scanning: bool,
    hover_day: Option<usize>,
    hover_model: Option<usize>,
}

impl State {
    fn init() -> State {
        let paths = Paths::detect();
        // Every agent the configuration file says is read is switched on, even
        // when it has no files today: what it wrote before is still in the cache.
        let agents = paths.agents.enabled_agents();
        let hosts = ai_usage_core::cached_hosts(&paths).unwrap_or_default();
        // A machine list that cannot be read is left alone: it is not written
        // over with an empty one.
        let (remotes, remotes_error) =
            match remote::RemoteConfig::load(&remote::config_path(&paths.data_dir)) {
                Ok(config) => (config.machines, None),
                Err(e) => (Vec::new(), Some(e)),
            };
        let status = match &remotes_error {
            Some(e) => format!("The machine list could not be read: {e}"),
            None => "Loading...".to_string(),
        };
        State {
            scan: Latest::default(),
            refresh: Latest::default(),
            probe: Latest::default(),
            paths,
            report: Report::default(),
            agent_totals: Vec::new(),
            reports: Vec::new(),
            epoch: 0,
            table: rune_kit::TableState::new().key("sessions"),
            agents,
            excluded: Vec::new(),
            // The last seven days is what is shown first.
            days: Some(7),
            host: None,
            hosts,
            remotes,
            remotes_error,
            pulled: Vec::new(),
            report_host: None,
            local_scanned: false,
            form: None,
            synced: Vec::new(),
            status,
            scanning: false,
            hover_day: None,
            hover_model: None,
        }
    }

    fn request(&self, plan: &Scan) -> ScanRequest {
        let (remotes, sync_remotes, local) = match plan {
            Scan::Local => (Vec::new(), false, true),
            Scan::Remote(name) => (
                self.remotes
                    .iter()
                    .filter(|m| &m.name == name)
                    .cloned()
                    .collect(),
                true,
                // The local machine is read along when it has not been read yet, so a
                // remote that is opened early does not lose the startup scan.
                !self.local_scanned,
            ),
            Scan::All => (self.remotes.clone(), true, true),
        };
        ScanRequest {
            agents: self.agents.clone(),
            days: self.days,
            host: self.host.clone(),
            remotes,
            sync_remotes,
            local,
        }
    }

    /// Kicks off a scan in the background.
    fn start_scan(&mut self, plan: Scan) {
        let paths = self.paths.clone();
        let request = self.request(&plan);
        if let Scan::Remote(name) = &plan {
            if !self.pulled.contains(name) {
                self.pulled.push(name.clone());
            }
        }
        if let Scan::All = plan {
            for machine in &self.remotes {
                if !self.pulled.contains(&machine.name) {
                    self.pulled.push(machine.name.clone());
                }
            }
        }
        self.scanning = true;
        self.status = "Scanning...".to_string();
        self.scan.request(request, move |request| {
            // The agent configuration may have been edited since the window opened,
            // so it is read again before the agents are looked at.
            let paths = Paths::from_home(
                paths.home.clone(),
                Some(paths.data_dir.clone()),
                true,
            );
            let filter = request.filter();
            let mut notes = Vec::new();
            let mut failed = Vec::new();
            let mut report = None;
            let mut sync = SyncReport::default();
            for machine in &request.remotes {
                if !machine.enabled {
                    continue;
                }
                if request.sync_remotes {
                    match ai_usage_core::sync_remote(machine, &filter, &paths.agents) {
                        Ok((pulled, report_for_machine, scanned)) => {
                            let units: usize =
                                scanned.per_agent.iter().map(|a| a.units_scanned).sum();
                            notes.push((
                                machine.name.clone(),
                                format!(
                                    "{} · {} files · {} KB · {} ms · {} units",
                                    pulled.method,
                                    pulled.files,
                                    pulled.bytes / 1024,
                                    pulled.elapsed_ms,
                                    units
                                ),
                            ));
                            report = Some(report_for_machine);
                            sync = scanned;
                        }
                        Err(e) => {
                            notes.push((machine.name.clone(), format!("failed: {e}")));
                            failed.push(machine.name.clone());
                        }
                    }
                } else {
                    // No pull this time, but read the mirror so the numbers stay fresh.
                    if let Ok((report_for_machine, scanned)) = ai_usage_core::collect_and_report_host(
                        &remote::mirrored_paths(machine),
                        &filter,
                        &machine.name,
                    ) {
                        report = Some(report_for_machine);
                        sync = scanned;
                    }
                }
            }
            if request.local {
                match ai_usage_core::collect_and_report(&paths, &filter) {
                    Ok((report_for_local, scanned)) => {
                        report = Some(report_for_local);
                        sync = scanned;
                    }
                    Err(e) => {
                        return Outcome {
                            report: Report::default(),
                            sync: SyncReport::default(),
                            hosts: Vec::new(),
                            notes,
                            failed,
                            error: Some(e),
                            local: false,
                            host: request.host.clone(),
                            agents: paths.agents.clone(),
                            config_error: paths.config_error.clone(),
                        };
                    }
                }
            }
            Outcome {
                hosts: ai_usage_core::cached_hosts(&paths).unwrap_or_default(),
                report: report.unwrap_or_default(),
                sync,
                notes,
                failed,
                error: None,
                local: request.local,
                host: request.host.clone(),
                agents: paths.agents.clone(),
                config_error: paths.config_error.clone(),
            }
        });
    }

    /// Rebuilds the numbers from the cache, without reading the agent files.
    ///
    /// The numbers of a machine are put together from every record in the cache,
    /// which takes a moment on a big cache, so it happens in the background and the
    /// window stays responsive. The numbers of a machine that was shown already are
    /// kept, so switching back and forth is instant.
    fn refresh_report(&mut self) {
        let key = self.filter_key();
        if let Some(cached) = self
            .reports
            .iter()
            .find(|cached| cached.key == key && cached.epoch == self.epoch)
            .cloned()
        {
            self.report = cached.report;
            // The sidebar shows the tokens of every agent, so they belong to
            // this machine as well.
            self.agent_totals = cached.agent_totals;
            self.status = "Ready".to_string();
            // The numbers of this machine are there.
            self.report_host = self.host.clone();
            return;
        }
        let filter = filter_for(&self.agents, self.days, self.host.clone());
        let paths = self.paths.clone();
        let epoch = self.epoch;
        self.status = "Loading...".to_string();
        self.refresh.request((filter, epoch), move |(filter, epoch)| Refresh {
            report: ai_usage_core::report_from_cache(&paths, &filter).unwrap_or_default(),
            agent_totals: ai_usage_core::cached_agent_totals(&paths, &filter).unwrap_or_default(),
            host: filter.hosts.as_ref().and_then(|hosts| hosts.first().cloned()),
            epoch,
        });
    }

    /// The name of the filter the numbers are shown for.
    fn filter_key(&self) -> String {
        filter_key(&self.agents, self.days, self.host.as_deref())
    }

    /// Keeps the numbers of what is shown, so it can be shown again without work.
    fn remember_report(&mut self) {
        let key = self.filter_key();
        let epoch = self.epoch;
        self.reports.retain(|cached| cached.epoch == epoch);
        self.reports.push(Cached {
            key,
            epoch,
            report: self.report.clone(),
            agent_totals: self.agent_totals.clone(),
        });
        // Only the numbers of a few filters are kept, so the memory stays small.
        if self.reports.len() > 8 {
            self.reports.remove(0);
        }
    }

    fn apply(&mut self, outcome: Outcome) {
        self.scanning = false;
        self.hosts = outcome.hosts;
        self.synced = outcome.notes;
        // A machine that could not be pulled is tried again the next time it is
        // opened.
        self.pulled.retain(|name| !outcome.failed.contains(name));
        if outcome.local {
            self.local_scanned = true;
        }
        // The agent configuration was read again, so what it says is what is done.
        self.paths.agents = outcome.agents.clone();
        self.paths.config_error = outcome.config_error.clone();
        // An agent that is not read anymore is not shown either, and one that was
        // switched on in the file shows up. What the user switched off stays off.
        let enabled = self.paths.agents.enabled_agents();
        self.excluded.retain(|agent| enabled.contains(agent));
        self.agents = enabled
            .into_iter()
            .filter(|agent| !self.excluded.contains(agent))
            .collect();
        // Only the numbers of the machine that is shown are taken.
        if outcome.host == self.host {
            self.report = outcome.report;
            // The numbers of this machine are there.
            self.report_host = outcome.host;
        }
        // The cache moved on, so the numbers that were built before this are older.
        self.epoch += 1;
        self.reports.clear();
        // The numbers of everything that is cached, so the view of all machines
        // holds every machine and not only the one that was scanned.
        self.refresh_report();
        match &outcome.error {
            Some(e) => self.status = format!("Scan failed: {e}"),
            None => {
                let scanned: usize = outcome.sync.per_agent.iter().map(|a| a.units_scanned).sum();
                let errors: usize = outcome.sync.per_agent.iter().map(|a| a.errors.len()).sum();
                let remotes = self.synced.len();
                self.status = if errors > 0 {
                    format!("Scanned {scanned} units, {errors} problem(s)")
                } else {
                    format!("Scanned {scanned} units")
                };
                if remotes > 0 {
                    self.status = format!("{} · {remotes} remote(s)", self.status);
                }
            }
        }
    }

    /// Whether an agent is read, according to the configuration file.
    ///
    /// An agent that is switched off there is not read and not listed, though
    /// what it wrote before is still in the cache.
    fn agent_is_read(&self, agent: Agent) -> bool {
        match self.paths.agents.entry(agent.as_str()) {
            Some(entry) => entry.enabled,
            None => false,
        }
    }

    fn toggle_agent(&mut self, agent: Agent) {
        if let Some(index) = self.agents.iter().position(|a| *a == agent) {
            self.agents.remove(index);
            // The choice is kept, so the agent stays off when the file is read again.
            if !self.excluded.contains(&agent) {
                self.excluded.push(agent);
            }
        } else {
            self.excluded.retain(|a| *a != agent);
            if !self.agents.contains(&agent) {
                self.agents.push(agent);
                self.agents.sort();
            }
        }
        self.refresh_report();
    }

    fn set_days(&mut self, days: Option<i64>) {
        self.days = days;
        self.refresh_report();
    }

    /// Shows one machine, or all of them when the host is None.
    ///
    /// Switching only changes what is shown. A remote machine is pulled the first
    /// time it is opened in this run, after that its numbers come from the cache.
    fn set_host(&mut self, host: Option<String>) {
        if self.host == host {
            return;
        }
        self.host = host;
        // The numbers of this machine are on the way, so the button says so.
        if let Some(scan) = scan_for_host(self.host.as_deref(), &self.remotes, &self.pulled) {
            self.start_scan(scan);
            return;
        }
        self.refresh_report();
    }

    /// Opens the form for a new remote machine, or for one we know.
    fn open_form(&mut self, machine: Option<&RemoteMachine>) {
        self.form = Some(match machine {
            Some(machine) => RemoteForm::of(machine),
            None => RemoteForm::new(),
        });
    }

    /// Saves the form, either adding the machine or replacing the one it edits.
    fn save_remote(&mut self) {
        let Some(form) = &self.form else { return };
        if let Some(error) = &self.remotes_error {
            self.form_error(&format!(
                "The machine list could not be read, so it is not written over: {error}"
            ));
            return;
        }
        let machine = form.machine();
        let editing = form.editing.clone();
        let name = machine.name.clone();
        if machine.name.is_empty() {
            self.form_error("Give the machine a name");
            return;
        }
        if remote::is_reserved_name(&machine.name) {
            self.form_error("That name belongs to this machine; give the machine a name of its own");
            return;
        }
        if machine.target.is_empty() {
            self.form_error("Give the ssh target, as user@host");
            return;
        }
        if machine.remote_home.is_empty() {
            self.form_error("Give the remote home directory");
            return;
        }
        if let Some(error) = form.port_error() {
            self.form_error(&error);
            return;
        }
        if self
            .remotes
            .iter()
            .any(|m| m.name == machine.name && Some(&m.name) != editing.as_ref())
        {
            self.form_error("A machine with that name already exists");
            return;
        }
        match &editing {
            Some(old) => {
                if let Some(slot) = self.remotes.iter_mut().find(|m| &m.name == old) {
                    *slot = machine;
                }
            }
            None => self.remotes.push(machine),
        }
        let config = remote::RemoteConfig { machines: self.remotes.clone() };
        if let Err(e) = config.save(&remote::config_path(&self.paths.data_dir)) {
            self.form_error(&format!("Could not save the machine list: {e}"));
            return;
        }
        self.form = None;
        // Pull the machine that was just saved, so the numbers are there.
        self.start_scan(Scan::Remote(name));
    }

    /// Drops a remote machine from the list, and its rows from the cache.
    fn remove_remote(&mut self, name: &str) {
        self.remotes.retain(|m| m.name != name);
        self.pulled.retain(|n| n != name);
        self.hosts.retain(|h| h != name);
        // A machine list that could not be read is left alone: it is not
        // written over with a smaller one.
        if let Some(error) = &self.remotes_error {
            self.status = format!(
                "Removed {name} from the list, but the machine list could not be written: {error}"
            );
            self.form = None;
            self.refresh_report();
            return;
        }
        let config = remote::RemoteConfig { machines: self.remotes.clone() };
        let _ = config.save(&remote::config_path(&self.paths.data_dir));
        // The rows of a machine that is gone are dropped too, so it leaves
        // nothing behind in the totals.
        match ai_usage_core::delete_host(&self.paths, name) {
            Ok(rows) => self.status = format!("Removed {name} and {rows} rows"),
            Err(e) => self.status = format!("Removed {name}, but its rows stayed: {e}"),
        }
        self.form = None;
        self.refresh_report();
    }

    /// Asks the machine over ssh whether it answers.
    fn test_remote(&mut self) {
        let Some(form) = &self.form else { return };
        let machine = form.machine();
        if machine.target.is_empty() {
            self.form_error("Give the ssh target, as user@host");
            return;
        }
        self.probe.request(machine, move |machine| match remote::probe(&machine) {
            Ok(home) => {
                let message = if home.is_empty() {
                    "connected".to_string()
                } else {
                    format!("connected, the remote home is {home}")
                };
                ProbeOutcome {
                    ok: true,
                    message,
                    home: Some(home).filter(|h| !h.is_empty()),
                }
            }
            Err(e) => ProbeOutcome {
                ok: false,
                message: e,
                home: None,
            },
        });
    }

    /// Puts a message on the form.
    fn form_error(&mut self, message: &str) {
        if let Some(form) = &mut self.form {
            form.error = Some(message.to_string());
            form.note = None;
        }
    }

    /// Opens the folder that holds the agent configuration file.
    fn open_agents_folder(&mut self) {
        let path = AgentConfig::config_path(&self.paths.data_dir);
        let Some(folder) = path.parent().map(|p| p.to_path_buf()) else {
            self.status = "The agent configuration file has no folder".to_string();
            return;
        };
        if !folder.is_dir() {
            self.status = format!("There is no folder {} yet", folder.display());
            return;
        }
        match open_folder(&folder) {
            Ok(()) => self.status = format!("Opened {}", folder.display()),
            Err(e) => self.status = format!("Could not open {}: {e}", folder.display()),
        }
    }

    fn export(&mut self, format: ExportFormat) {
        let dir = self.paths.data_dir.join("ai-usage-stat");
        let _ = std::fs::create_dir_all(&dir);
        let (path, body) = match format {
            ExportFormat::Json => {
                let path = dir.join("report.json");
                (path.clone(), ai_usage_core::report_json(&self.report))
            }
            ExportFormat::Csv => {
                let path = dir.join("report.csv");
                (path.clone(), ai_usage_core::report_csv(&self.report))
            }
        };
        match std::fs::write(&path, body) {
            Ok(()) => self.status = format!("Wrote {}", path.display()),
            Err(e) => self.status = format!("Export failed: {e}"),
        }
    }
}

#[derive(Clone, Copy)]
enum ExportFormat {
    Json,
    Csv,
}

fn setup(s: &mut State, waker: rune::Waker) {
    s.scan.set_waker(waker.clone());
    s.refresh.set_waker(waker.clone());
    s.probe.set_waker(waker);
    // The numbers we already know, and the fresh ones, both come in the background.
    s.refresh_report();
    s.start_scan(Scan::Local);
}

fn poll(s: &mut State, _time: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    if let Some(outcome) = s.probe.take() {
        changed = true;
        if let Some(form) = &mut s.form {
            form.note = Some(outcome.message);
            if !outcome.ok {
                form.error = None;
            }
            // The machine tells us where it lives, so an empty field takes that path.
            if let Some(home) = outcome.home {
                if form.remote_home.text.trim().is_empty() {
                    form.remote_home.text = home;
                }
            }
        }
    }
    if let Some(refresh) = s.refresh.take() {
        changed = true;
        // A scan that landed while the numbers were built has the newer ones, and
        // only the numbers of the machine that is shown are taken.
        if refresh.epoch == s.epoch && refresh.host == s.host {
            s.report = refresh.report;
            s.agent_totals = refresh.agent_totals;
            // The numbers of this machine are there.
            s.report_host = refresh.host;
            if s.status == "Loading..." {
                s.status = "Ready".to_string();
            }
            s.remember_report();
        }
        tx.instant();
    }
    let Some(outcome) = s.scan.take() else { return changed };
    s.apply(outcome);
    tx.instant();
    true
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = cx.system_dark();
    let kit = Kit::neutral(dark);

    let header = row()
        .key("header")
        .w_full()
        .h(HEADER_HEIGHT)
        .px(20.0)
        .gap(12.0)
        .center_y()
        .fill(kit.c.bg_base)
        .window_drag()
        .child(text("AI agent usage").font(kit.ty.ui_medium).color(kit.c.text_base))
        .child(
            text(s.status.clone())
                .font(kit.ty.small)
                .color(kit.c.text_muted)
                .grow(1.0)
                .truncate(),
        )
        .child(
            row()
                .key("window")
                .gap(6.0)
                .child(window_button(s, &kit, "All", None))
                .child(window_button(s, &kit, "7d", Some(7)))
                .child(window_button(s, &kit, "30d", Some(30))),
        )
        .child(
            Button::new(if s.scanning { "Scanning..." } else { "Rescan" })
                .variant(if s.scanning { ButtonVariant::Neutral } else { ButtonVariant::Contrast })
                .on_press(|s: &mut State| s.start_scan(Scan::All))
                .build(&kit)
                .key("rescan"),
        )
        .child(
            Button::new("Export JSON")
                .on_press(|s: &mut State| s.export(ExportFormat::Json))
                .build(&kit)
                .key("export-json"),
        )
        .child(
            Button::new("Export CSV")
                .on_press(|s: &mut State| s.export(ExportFormat::Csv))
                .build(&kit)
                .key("export-csv"),
        )
        .child(window_controls(&kit, cx.is_maximized()));

    let sidebar = sidebar(s, &kit);
    let body = if s.form.is_some() {
        remote_form(s, &kit)
    } else {
        col()
            .key("body")
            .grow(1.0)
            .shrink()
            .min_h(0.0)
            .gap(16.0)
            .padding(20.0)
            .child(kpis(s, &kit))
            .child(charts(s, &kit))
            .child(sessions(s, &kit))
    };

    let frame = col()
        .key("frame")
        .w_full()
        .h_full()
        .fill(kit.c.page)
        .child(header)
        .child(
            row()
                .key("main")
                .w_full()
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .child(sidebar)
                .child(body),
        );

    rune_kit::root(frame, Vec::new())
}

fn sidebar(s: &State, kit: &Kit) -> El {
    let c = &kit.c;
    let mut list = col().key("agents").gap(2.0).w_full();
    // Only the agents that have something on the machine that is shown are listed,
    // so a machine that never ran one agent does not show it as a zero. When the
    // numbers are not there yet, the agents that are switched on are listed, so
    // the list can be worked with right away.
    let mut listed: Vec<(Agent, i64)> = if s.agent_totals.is_empty() {
        s.agents.iter().map(|agent| (*agent, 0)).collect()
    } else {
        s.agent_totals.clone()
    };
    // The agents that are switched off in the configuration file are not listed,
    // though what they wrote is still in the cache.
    listed.retain(|(agent, _)| s.agent_is_read(*agent));
    // The busiest agent comes first. The sort keeps the order the agents are known
    // in, so agents with the same usage do not jump around.
    listed.sort_by_key(|(agent, _)| {
        Agent::ALL
            .iter()
            .position(|known| known == agent)
            .unwrap_or(usize::MAX)
    });
    listed.sort_by(|(_, first), (_, second)| second.cmp(first));
    for (agent, tokens) in listed {
        let on = s.agents.contains(&agent);
        let label = format!(
            "{}  {}",
            if on { "[x]" } else { "[ ]" },
            s.paths.agents.label_of(agent)
        );
        let row = row()
            .key(format!("agent-{agent:?}"))
            .w_full()
            .h(28.0)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .radius(kit.radius.sm)
            .fill(if on { c.bg_accent } else { c.bg_base })
            .child(
                text(label)
                    .font(kit.ty.ui)
                    .color(if on { c.text_base } else { c.text_muted })
                    .grow(1.0)
                    .truncate(),
            )
            .child(text(fmt_tokens(tokens)).font(kit.ty.mono).color(c.text_muted));
        list = list.child(row.on_press(move |s: &mut State| s.toggle_agent(agent)));
    }

    col()
        .key("sidebar")
        .w(230.0)
        .shrink()
        .h_full()
        .fill(c.bg_base)
        .child(
            col()
                .key("sidebar-scroll")
                .grow(1.0)
                .min_h(0.0)
                .scroll(rune::ScrollSpec::default())
                .gap(12.0)
                .padding(14.0)
                .child(text("Machines").font(kit.ty.small_medium).color(c.text_muted))
                .child(host_list(s, kit))
                .child(text("Agents").font(kit.ty.small_medium).color(c.text_muted))
                .child(list)
                .child(agent_config_note(s, kit))
                .child(text("Remotes").font(kit.ty.small_medium).color(c.text_muted))
                .child(remote_list(s, kit))
                .child(
                    Button::new("+ Add remote")
                        .variant(ButtonVariant::Neutral)
                        .on_press(|s: &mut State| s.open_form(None))
                        .build(kit)
                        .key("add-remote"),
                ),
        )
}

/// Opens a folder in the file manager of the system.
///
/// The file manager gets no console window of its own, so the window of the
/// program stays the only one on the screen.
fn open_folder(folder: &Path) -> Result<(), String> {
    #[cfg(windows)]
    let mut command = {
        let mut command = std::process::Command::new("explorer");
        command.arg(folder);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(folder);
        command
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(folder);
        command
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: the child runs without a console of its own.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// What to say about the agent configuration file, and the button that opens
/// the folder it is in.
fn agent_config_note(s: &State, kit: &Kit) -> El {
    let c = &kit.c;
    let mut note = col().key("agent-config").gap(6.0).w_full();
    if let Some(error) = &s.paths.config_error {
        note = note.child(text(error.clone()).font(kit.ty.small).color(c.danger.fg));
    }
    let unknown = s.paths.agents.unknown_ids();
    if !unknown.is_empty() {
        note = note.child(
            text(format!("Not known: {}", unknown.join(", ")))
                .font(kit.ty.small)
                .color(c.danger.fg),
        );
    }
    let path = AgentConfig::config_path(&s.paths.data_dir);
    note = note.child(
        Button::new("Open agents.json")
            .variant(ButtonVariant::Neutral)
            .on_press(|s: &mut State| s.open_agents_folder())
            .build(kit)
            .key("open-agents-json"),
    );
    note = note.child(
        text(path.display().to_string())
            .font(kit.ty.small)
            .color(c.text_muted)
            .truncate(),
    );
    note
}

/// The remote machines we pull files from, with what the last sync did.
fn remote_list(s: &State, kit: &Kit) -> El {
    let c = &kit.c;
    let mut list = col().key("remotes").gap(6.0).w_full();
    if s.remotes.is_empty() {
        return list.child(
            text("No remote machines yet").font(kit.ty.small).color(c.text_muted),
        );
    }
    for machine in &s.remotes {
        let name = machine.name.clone();
        let note = s
            .synced
            .iter()
            .find(|(other, _)| other == &name)
            .map(|(_, note)| note.clone())
            .unwrap_or_default();
        let entry = col()
            .key(format!("remote-{name}"))
            .w_full()
            .px(8.0)
            .py(6.0)
            .gap(2.0)
            .radius(kit.radius.sm)
            .fill(c.bg_base)
            .child(text(name.clone()).font(kit.ty.ui).color(c.text_base).truncate())
            .child(
                text(format!("{} · {}", machine.target, machine.remote_home))
                    .font(kit.ty.small)
                    .color(c.text_muted)
                    .truncate(),
            );
        let entry = if note.is_empty() {
            entry
        } else {
            // A machine that could not be pulled says so in red.
            let color = if note.starts_with("failed") {
                c.danger.fg
            } else {
                c.text_faint
            };
            entry.child(text(note).font(kit.ty.small).color(color).truncate())
        };
        list = list.child(entry.on_press(move |s: &mut State| {
            if let Some(machine) = s.remotes.iter().find(|m| m.name == name).cloned() {
                s.open_form(Some(&machine));
            }
        }));
    }
    list
}

/// The machines the cache knows about, with the one on show ticked.
fn host_list(s: &State, kit: &Kit) -> El {
    let c = &kit.c;
    let mut list = col().key("hosts").gap(2.0).w_full();

    let all_on = s.host.is_none();
    // The machine that is being read says so, so a slow machine does not look
    // like a stuck one.
    let all_busy = button_is_busy(s.host.as_deref(), s.report_host.as_deref(), None);
    let entry = row()
        .key("host-all")
        .w_full()
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(kit.radius.sm)
        .fill(if all_on { c.bg_accent } else { c.bg_base })
        .child(
            text(format!("{}  All machines", if all_on { "[x]" } else { "[ ]" }))
                .font(kit.ty.ui)
                .color(if all_on { c.text_base } else { c.text_muted })
                .grow(1.0)
                .truncate(),
        );
    let entry = if all_busy {
        entry.child(spinner(kit))
    } else {
        entry
    };
    list = list.child(entry.on_press(move |s: &mut State| s.set_host(None)));

    // The remote machines are machines too, even before they hold any rows.
    let mut names = s.hosts.clone();
    for machine in &s.remotes {
        if !names.contains(&machine.name) {
            names.push(machine.name.clone());
        }
    }
    for host in &names {
        let on = s.host.as_deref() == Some(host.as_str());
        let busy = button_is_busy(s.host.as_deref(), s.report_host.as_deref(), Some(host.as_str()));
        let name = host.clone();
        let entry = row()
            .key(format!("host-{host}"))
            .w_full()
            .h(28.0)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .radius(kit.radius.sm)
            .fill(if on { c.bg_accent } else { c.bg_base })
            .child(
                text(format!("{}  {name}", if on { "[x]" } else { "[ ]" }))
                    .font(kit.ty.ui)
                    .color(if on { c.text_base } else { c.text_muted })
                    .grow(1.0)
                    .truncate(),
            );
        let entry = if busy {
            entry.child(spinner(kit))
        } else {
            entry
        };
        list = list.child(entry.on_press(move |s: &mut State| s.set_host(Some(name.clone()))));
    }
    list
}

/// The little spinner that says the numbers of a machine are on the way.
fn spinner(kit: &Kit) -> El {
    rune_kit::Spinner::new()
        .size(13.0)
        .color(kit.c.text_muted)
        .build(kit)
}

/// Whether the button of a machine says that its numbers are on the way.
///
/// That is the case when the machine is the one that is picked, but the numbers
/// on screen are still the ones of another machine.
fn button_is_busy(selected: Option<&str>, shown: Option<&str>, button: Option<&str>) -> bool {
    selected == button && shown != button
}

/// The form that adds a remote machine, or edits one we know.
fn remote_form(s: &State, kit: &Kit) -> El {
    let Some(form) = &s.form else { return col().key("remote-form").grow(1.0) };
    let c = &kit.c;
    let title = match &form.editing {
        Some(name) => format!("Edit remote machine: {name}"),
        None => "Add a remote machine".to_string(),
    };

    let field = |label: &str, input: El| Field::new().label(label).control(input).build(kit);

    let name = TextInput::new(&form.name)
        .placeholder("server-1")
        .width(None)
        .on_edit(|s: &mut State| -> &mut TextEdit { &mut s.form.as_mut().expect("form").name })
        .build(kit);
    let target = TextInput::new(&form.target)
        .placeholder("user@host")
        .width(None)
        .on_edit(|s: &mut State| -> &mut TextEdit { &mut s.form.as_mut().expect("form").target })
        .build(kit);
    let port = TextInput::new(&form.port)
        .placeholder("22")
        .width(None)
        .on_edit(|s: &mut State| -> &mut TextEdit { &mut s.form.as_mut().expect("form").port })
        .build(kit);
    let identity = TextInput::new(&form.identity)
        .placeholder("C:/Users/me/.ssh/id_ed25519")
        .width(None)
        .on_edit(|s: &mut State| -> &mut TextEdit { &mut s.form.as_mut().expect("form").identity })
        .build(kit);
    let remote_home = TextInput::new(&form.remote_home)
        .placeholder("/Users/you or /home/you")
        .width(None)
        .on_edit(|s: &mut State| -> &mut TextEdit {
            &mut s.form.as_mut().expect("form").remote_home
        })
        .build(kit);
    let mirror = TextInput::new(&form.mirror)
        .placeholder("C:/Users/me/AppData/Local/ai-usage-stat/server-1")
        .width(None)
        .on_edit(|s: &mut State| -> &mut TextEdit { &mut s.form.as_mut().expect("form").mirror })
        .build(kit);
    let extra = TextInput::new(&form.extra)
        .placeholder(".local/share/opencode, .config/foo")
        .width(None)
        .on_edit(|s: &mut State| -> &mut TextEdit { &mut s.form.as_mut().expect("form").extra })
        .build(kit);

    let mut actions = row()
        .key("remote-actions")
        .gap(8.0)
        .child(
            Button::new("Test connection")
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut State| s.test_remote())
                .build(kit)
                .key("remote-test"),
        )
        .child(
            Button::new("Save")
                .variant(ButtonVariant::Contrast)
                .on_press(|s: &mut State| s.save_remote())
                .build(kit)
                .key("remote-save"),
        )
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut State| s.form = None)
                .build(kit)
                .key("remote-cancel"),
        );
    if let Some(name) = form.editing.clone() {
        actions = actions.child(
            Button::new("Remove")
                .variant(ButtonVariant::Neutral)
                .on_press(move |s: &mut State| s.remove_remote(&name))
                .build(kit)
                .key("remote-remove"),
        );
    }

    let mut messages = col().key("remote-messages").gap(4.0);
    if let Some(error) = &form.error {
        messages = messages
            .child(text(error.clone()).font(kit.ty.small).color(c.danger.fg));
    }
    if let Some(note) = &form.note {
        messages = messages
            .child(text(note.clone()).font(kit.ty.small).color(c.text_muted));
    }

    col()
        .key("remote-form")
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .gap(16.0)
        .padding(20.0)
        .child(
            col()
                .key("remote-title")
                .gap(4.0)
                .child(text(title.clone()).font(kit.ty.ui_medium).color(c.text_base))
                .child(
                    text(
                        "The agent files are pulled into the mirror folder with rsync, or with a \
                         tar pipe over ssh when rsync is not installed. Every rescan syncs again, \
                         so only the changed files travel.",
                    )
                    .font(kit.ty.small)
                    .color(c.text_muted),
                ),
        )
        .child(
            col()
                .key("remote-fields")
                .w(560.0)
                .gap(12.0)
                .child(field("Name", name))
                .child(field("SSH target (user@host)", target))
                .child(field("Port", port))
                .child(field("Identity file (optional)", identity))
                .child(field("Remote home", remote_home))
                .child(field("Local mirror folder", mirror))
                .child(field("Extra paths (comma separated)", extra)),
        )
        .child(messages)
        .child(actions)
}

fn window_button(s: &State, kit: &Kit, label: &'static str, days: Option<i64>) -> El {
    let on = s.days == days;
    Button::new(label)
        .variant(if on { ButtonVariant::Contrast } else { ButtonVariant::Neutral })
        .on_press(move |s: &mut State| s.set_days(days))
        .build(kit)
        .key(format!("window-{label}"))
}

/// The window's own buttons: minimize, maximize (or restore) and close.
fn window_controls(kit: &Kit, maximized: bool) -> El {
    row()
        .key("window-controls")
        .gap(2.0)
        .child(
            IconButton::new(&MINIMIZE_ICON)
                .variant(IconButtonVariant::Ghost)
                .label("Minimize")
                .on_press(|_: &mut State, tx: &mut Tx| tx.minimize())
                .build(kit)
                .key("minimize"),
        )
        .child(
            IconButton::new(if maximized { &RESTORE_ICON } else { &MAXIMIZE_ICON })
                .variant(IconButtonVariant::Ghost)
                .label(if maximized { "Restore" } else { "Maximize" })
                .on_press(|_: &mut State, tx: &mut Tx| tx.toggle_maximized())
                .build(kit)
                .key("maximize"),
        )
        .child(
            IconButton::new(&CLOSE_ICON)
                .variant(IconButtonVariant::GhostDanger)
                .label("Close")
                .on_press(|_: &mut State, tx: &mut Tx| tx.close_window())
                .build(kit)
                .key("close"),
        )
}

fn kpis(s: &State, kit: &Kit) -> El {
    let t = &s.report.totals;
    let cards = [
        ("Total tokens", fmt_tokens(t.total_tokens()), format!("{} records", t.records)),
        ("Sessions", fmt_tokens(t.sessions as i64), format!("{} models", s.report.by_model.len())),
        (
            "Estimated cost",
            fmt_cost(t.estimated_cost_usd),
            format!("approx {} by model", fmt_cost(t.approx_cost_usd)),
        ),
        (
            "Cache reads",
            fmt_tokens(t.cache_read),
            format!("{} in a plan", t.included_records),
        ),
    ];
    let mut kpi_row = row().key("kpis").w_full().gap(12.0);
    for (title, value, hint) in cards {
        kpi_row = kpi_row.child(
            Card::new()
                .title(title, None)
                .child(text(value).font(kit.ty.ui_medium).color(kit.c.text_base))
                .child(text(hint).font(kit.ty.small).color(kit.c.text_muted))
                .build(kit)
                .grow(1.0),
        );
    }
    kpi_row
}

fn charts(s: &State, kit: &Kit) -> El {
    let days = &s.report.by_day;
    let labels: Vec<String> = days.iter().map(|d| d.key.clone()).collect();
    let values: Vec<f32> = days
        .iter()
        .map(|d| d.totals.total_tokens() as f32)
        .collect();
    let line = LineChart::new("daily-tokens")
        .label("Tokens per day")
        .labels(labels)
        .series("Tokens", values)
        .height(150.0)
        .format(|v| fmt_tokens(v as i64))
        .hovered(s.hover_day)
        .on_hover(|s: &mut State, i: Option<usize>| s.hover_day = i)
        .build(kit)
        .grow(1.0);

    let mut models = s.report.by_model.clone();
    models.sort_by(|a, b| b.totals.total_tokens().cmp(&a.totals.total_tokens()));
    let bars: Vec<(String, f32)> = models
        .iter()
        .take(8)
        .map(|b| (b.key.clone(), b.totals.total_tokens() as f32))
        .collect();
    let bar = BarChart::new("models")
        .label("Tokens by model")
        .bars(bars)
        .horizontal()
        .format(|v| fmt_tokens(v as i64))
        .hovered(s.hover_model)
        .on_hover(|s: &mut State, i: Option<usize>| s.hover_model = i)
        .build(kit)
        .grow(1.0);

    row().key("charts").w_full().gap(16.0).child(line).child(bar)
}

fn sessions(s: &State, kit: &Kit) -> El {
    let rows = s.report.sessions.len();
    let table = Table::new(
        |s: &State| &s.table,
        |s: &mut State| &mut s.table,
        |s: &State| s.report.sessions.len(),
        |_: &State, i| Cow::Owned(format!("session-{i}")),
    )
    .name("Sessions")
    .column(TableColumn::new("host", "Machine").width(90.0))
    .column(TableColumn::new("agent", "Agent").width(120.0))
    .column(TableColumn::new("project", "Project").flex(1.5).min(160.0))
    .column(TableColumn::new("model", "Model").flex(1.2).min(140.0))
    .column(TableColumn::new("when", "Last used").width(150.0))
    .column(TableColumn::new("tokens", "Tokens").width(100.0).align(rune::Align::End))
    .column(TableColumn::new("cost", "Est. cost").width(90.0).align(rune::Align::End))
    .cell(|s: &State, i, col| {
        let Some(row) = s.report.sessions.get(i) else { return Cell::text("") };
        match col {
            "host" => Cell::text(row.host.clone()),
            "agent" => Cell::text(row.agent.label()),
            "project" => Cell::text(short_path(&row.project)),
            "model" => Cell::text(row.model.clone()),
            "when" => Cell::text(format_time(row.ts)).mono(),
            "tokens" => Cell::text(fmt_tokens(row.totals.total_tokens())).mono(),
            "cost" => Cell::text(fmt_cost(
                row.totals.estimated_cost_usd + row.totals.approx_cost_usd,
            ))
            .mono(),
            _ => Cell::text(""),
        }
    })
    .zebra(true)
    .build(s, kit)
    .grow(1.0)
    .min_h(0.0);

    col()
        .key("sessions")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .gap(6.0)
        .child(
            row()
                .key("sessions-title")
                .w_full()
                .gap(8.0)
                .center_y()
                .child(text("Sessions").font(kit.ty.ui_medium).color(kit.c.text_base))
                .child(text(format!("{rows}")).font(kit.ty.small).color(kit.c.text_muted)),
        )
        .child(
            el()
                .key("sessions-frame")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .radius(kit.radius.md)
                .fill(kit.c.bg_base)
                .border(1.0, kit.c.border_weak)
                .clip_rounded(kit.radius.md)
                .child(table),
        )
}

fn short_path(path: &str) -> String {
    if path.is_empty() {
        return "(unknown)".to_string();
    }
    let parts: Vec<&str> = path.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
    if parts.len() <= 2 {
        return path.to_string();
    }
    format!("{}/{}", parts[parts.len() - 2], parts[parts.len() - 1])
}

fn format_time(ts: i64) -> String {
    if ts == 0 {
        return "-".to_string();
    }
    chrono::DateTime::from_timestamp_millis(ts)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "-".to_string())
}

fn main() {
    // The icon is set before the window opens, so it is on the window from the
    // start. A window that cannot show it keeps the default one.
    let _ = rune::set_app_icon(APP_ICON);
    App::new(AppSpec::<State> {
        scenes: &[("default", |_| {})],
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new("AI agent usage", (1280.0, 820.0), State::init, view)
    })
    // The window has no frame of its own: the header is the titlebar, and the
    // window's buttons are drawn in it.
    .titlebar(Titlebar::new(HEADER_HEIGHT).controls(false))
    .run();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(name: &str) -> RemoteMachine {
        RemoteMachine {
            name: name.to_string(),
            target: "user@host".to_string(),
            port: 22,
            identity: None,
            remote_home: "/home/user".to_string(),
            mirror: std::path::PathBuf::from("C:/tmp/mirror"),
            extra_paths: Vec::new(),
            enabled: true,
        }
    }

    /// A remote machine is pulled the first time it is opened, and not after that.
    #[test]
    fn a_remote_is_pulled_only_the_first_time() {
        let remotes = vec![machine("mac13")];
        assert_eq!(
            scan_for_host(Some("mac13"), &remotes, &[]),
            Some(Scan::Remote("mac13".to_string()))
        );
        let pulled = vec!["mac13".to_string()];
        assert_eq!(scan_for_host(Some("mac13"), &remotes, &pulled), None);
    }

    /// The local machine is never pulled, and neither is "all machines".
    #[test]
    fn the_local_machine_is_never_pulled() {
        let remotes = vec![machine("mac13")];
        assert_eq!(scan_for_host(Some("local"), &remotes, &[]), None);
        assert_eq!(scan_for_host(None, &remotes, &[]), None);
    }

    /// A machine button says that its numbers are on the way while they are not
    /// on screen yet.
    #[test]
    fn a_machine_button_says_it_is_loading() {
        // mac13 is picked, but the numbers on screen are still the local ones.
        assert!(button_is_busy(Some("mac13"), Some("local"), Some("mac13")));
        // The numbers of mac13 are there.
        assert!(!button_is_busy(Some("mac13"), Some("mac13"), Some("mac13")));
        // Another machine is not the one that was picked.
        assert!(!button_is_busy(Some("mac13"), Some("local"), Some("other")));
        // "All machines" says so while the numbers of a machine are on screen.
        assert!(button_is_busy(None, Some("mac13"), None));
        assert!(!button_is_busy(None, None, None));
    }
}
