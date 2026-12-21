//! The dashboard: a native Rune window over the usage cache.
//!
//! The heavy work (reading the agents, caching and aggregating) runs on Rune's task pool
//! through `Latest`, so the window stays responsive while a scan is running.

// A release build is a windowed app, so no console pops up behind it. Debug builds
// keep the console, where the runtime's diagnostics are worth reading.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::borrow::Cow;

use ai_usage_core::fmt::{fmt_cost, fmt_tokens};
use ai_usage_core::model::Agent;
use ai_usage_core::paths::Paths;
use ai_usage_core::report::Report;
use ai_usage_core::store::{Filter, SyncReport};
use rune::{AppSpec, Cx, El, Latest, Tx, col, el, row, text};
use rune_kit::{BarChart, Button, ButtonVariant, Card, Cell, Kit, LineChart, Table, TableColumn};

struct Outcome {
    report: Report,
    sync: SyncReport,
    error: Option<String>,
}

#[derive(Clone, PartialEq)]
struct ScanRequest {
    agents: Vec<Agent>,
    days: Option<i64>,
}

struct State {
    scan: Latest<Outcome>,
    paths: Paths,
    report: Report,
    table: rune_kit::TableState,
    agents: Vec<Agent>,
    days: Option<i64>,
    status: String,
    scanning: bool,
    hover_day: Option<usize>,
    hover_model: Option<usize>,
}

impl State {
    fn init() -> State {
        let paths = Paths::detect();
        let agents = ai_usage_core::available_agents(&paths);
        // Show the numbers we already know while the fresh scan runs in the background.
        let report = ai_usage_core::report_from_cache(&paths, &Filter::default()).unwrap_or_default();
        State {
            scan: Latest::default(),
            paths,
            report,
            table: rune_kit::TableState::new().key("sessions"),
            agents,
            days: None,
            status: "Ready".to_string(),
            scanning: false,
            hover_day: None,
            hover_model: None,
        }
    }

    fn request(&self) -> ScanRequest {
        ScanRequest { agents: self.agents.clone(), days: self.days }
    }

    /// Kicks off a scan in the background.
    fn start_scan(&mut self) {
        let paths = self.paths.clone();
        let request = self.request();
        self.scanning = true;
        self.status = "Scanning...".to_string();
        self.scan.request(request, move |request| {
            let filter = Filter {
                agents: (!request.agents.is_empty()).then_some(request.agents.clone()),
                since: request.days.map(|d| {
                    ai_usage_core::store::now_millis() - d * 24 * 60 * 60 * 1000
                }),
                until: None,
            };
            match ai_usage_core::collect_and_report(&paths, &filter) {
                Ok((report, sync)) => Outcome { report, sync, error: None },
                Err(e) => Outcome {
                    report: Report::default(),
                    sync: SyncReport::default(),
                    error: Some(e),
                },
            }
        });
    }

    fn apply(&mut self, outcome: Outcome) {
        self.scanning = false;
        self.report = outcome.report;
        match &outcome.error {
            Some(e) => self.status = format!("Scan failed: {e}"),
            None => {
                let scanned: usize = outcome.sync.per_agent.iter().map(|a| a.units_scanned).sum();
                let errors: usize = outcome.sync.per_agent.iter().map(|a| a.errors.len()).sum();
                self.status = if errors > 0 {
                    format!("Scanned {scanned} units, {errors} problem(s)")
                } else {
                    format!("Scanned {scanned} units")
                };
            }
        }
    }

    fn toggle_agent(&mut self, agent: Agent) {
        if let Some(index) = self.agents.iter().position(|a| *a == agent) {
            self.agents.remove(index);
        } else {
            self.agents.push(agent);
            self.agents.sort();
        }
        self.start_scan();
    }

    fn set_days(&mut self, days: Option<i64>) {
        self.days = days;
        self.start_scan();
    }

    fn export(&mut self, format: ExportFormat) {
        let dir = self.paths.data_dir.join("ai-usage-stat");
        let _ = std::fs::create_dir_all(&dir);
        let (path, body) = match format {
            ExportFormat::Json => {
                let path = dir.join("report.json");
                (path.clone(), ai_usage_core::export::report_json(&self.report))
            }
            ExportFormat::Csv => {
                let path = dir.join("report.csv");
                (path.clone(), ai_usage_core::export::report_csv(&self.report))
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
    s.scan.set_waker(waker);
    s.start_scan();
}

fn poll(s: &mut State, _time: f64, tx: &mut Tx) -> bool {
    let Some(outcome) = s.scan.take() else { return false };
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
        .h(56.0)
        .px(20.0)
        .gap(12.0)
        .center_y()
        .fill(kit.c.bg_base)
        .child(text("AI agent usage").font(kit.ty.ui_medium).color(kit.c.text_base))
        .child(
            text(s.status.clone())
                .font(kit.ty.small)
                .color(kit.c.text_muted)
                .grow(1.0)
                .truncate(),
        )
        .child(
            Button::new(if s.scanning { "Scanning..." } else { "Rescan" })
                .variant(if s.scanning { ButtonVariant::Neutral } else { ButtonVariant::Contrast })
                .on_press(|s: &mut State| s.start_scan())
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
        );

    let sidebar = sidebar(s, &kit);
    let body = col()
        .key("body")
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .gap(16.0)
        .padding(20.0)
        .child(kpis(s, &kit))
        .child(charts(s, &kit))
        .child(sessions(s, &kit));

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
    for agent in Agent::ALL {
        let on = s.agents.contains(&agent);
        let tokens = s
            .report
            .by_agent
            .iter()
            .find(|b| b.key == agent.as_str())
            .map(|b| b.totals.total_tokens())
            .unwrap_or(0);
        let label = format!(
            "{}  {}",
            if on { "[x]" } else { "[ ]" },
            agent.label()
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

    let window = row()
        .key("window")
        .w_full()
        .gap(6.0)
        .child(window_button(s, kit, "All", None))
        .child(window_button(s, kit, "7d", Some(7)))
        .child(window_button(s, kit, "30d", Some(30)));

    col()
        .key("sidebar")
        .w(230.0)
        .shrink()
        .h_full()
        .gap(14.0)
        .padding(14.0)
        .fill(c.bg_base)
        .child(text("Agents").font(kit.ty.small_medium).color(c.text_muted))
        .child(list)
        .child(text("Window").font(kit.ty.small_medium).color(c.text_muted))
        .child(window)
}

fn window_button(s: &State, kit: &Kit, label: &'static str, days: Option<i64>) -> El {
    let on = s.days == days;
    Button::new(label)
        .variant(if on { ButtonVariant::Contrast } else { ButtonVariant::Neutral })
        .on_press(move |s: &mut State| s.set_days(days))
        .build(kit)
        .key(format!("window-{label}"))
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
    .column(TableColumn::new("agent", "Agent").width(120.0))
    .column(TableColumn::new("project", "Project").flex(1.5).min(160.0))
    .column(TableColumn::new("model", "Model").flex(1.2).min(140.0))
    .column(TableColumn::new("when", "Last used").width(150.0))
    .column(TableColumn::new("tokens", "Tokens").width(100.0).align(rune::Align::End))
    .column(TableColumn::new("cost", "Est. cost").width(90.0).align(rune::Align::End))
    .cell(|s: &State, i, col| {
        let Some(row) = s.report.sessions.get(i) else { return Cell::text("") };
        match col {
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
    rune::run(AppSpec::<State> {
        scenes: &[("default", |_| {})],
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new("AI agent usage", (1280.0, 820.0), State::init, view)
    });
}
