# ai-usage-stat

Local statistics for the AI coding agents that run on this machine: **OpenCode**,
**DeepSeek Harness (dsh)**, **minimax Code (mcode)**, **Pi**, **Hermes**,
**Claude Code**, **OpenClaude**, **Qwen Code**, **QClaw**, **CodeWhale**,
**Marvis**, **Kun**, **Roo Code**, **Coworker**, **Qoder**, **OMP**, **deveco**,
**EasyClaw** and **Freehand**.

The agents keep their own usage logs in their own formats. This project reads those
logs, normalises them into one record shape, caches them in a local SQLite database,
and reports them two ways: a **Rune GUI dashboard** and a **CLI** that can print or
export the same numbers.

Nothing leaves the machine. No network calls, no telemetry. The one exception is
a remote machine you add yourself: its files are then pulled over ssh, on your
say-so, into a folder you pick.

![The dashboard](screenshots/Screenshot-ai-agent-stat.jpg)

## Layout

| Crate | What it is |
| --- | --- |
| `crates/ai-usage-core` | The collectors, the SQLite cache, the price book, the report and the exports. Also holds the `ai-usage-cli` binary. Never links Rune. |
| `crates/ai-usage-stat` | The Rune GUI dashboard (`ai-usage-stat`). |

Rune is pinned to `anomalyco/rune` at `96fcdb7d448d062abaf2825534aedecfb01f1db0`.

Inside the core crate the modules sit in layers, and a layer only knows the ones
below it:

| Layer | Modules |
| --- | --- |
| the data | `model`, `fmt`, `zstd` |
| the contract of a collector | `source` |
| the configuration and the prices | `agents`, `pricing` |
| where every file is | `paths` |
| the adapters that read and pull | `sources`, `remote` |
| the cache | `store` |
| the numbers | `report` |
| the report as text and as files | `export` |
| the facade that puts it all together | `lib` |

Two rules keep the layers apart: the cache knows what a unit of work is and how
to read it (`source`), but not which agent it belongs to — that is what the
collectors in `sources` are for. And the front ends (the command line and the
window) only use the facade, so a layer below can be changed without touching
them.

## Building

```sh
cargo build --release          # both crates
cargo test -p ai-usage-core    # unit tests for pricing and aggregation
```

`.cargo/config.toml` sets `git-fetch-with-cli = true`; libgit2 cannot fetch the Rune
repository over this network.

## The CLI

```sh
ai-usage-cli                      # scan the agents and print a summary
ai-usage-cli --agent dsh --agent pi
ai-usage-cli --days 7
ai-usage-cli --no-scan            # report the cache without re-reading the agents
ai-usage-cli --quiet --json out.json --csv out.csv --records records.csv
```

The summary lists records, sessions, models, the token split and the cost split,
then a breakdown per agent, model, project and day.

![The command line](screenshots/Screenshot-ai-usage-cli.jpg)

### Other machines

The agents on a remote machine can be counted too, as long as their home
directory is mirrored to a local folder. The scan reads the mirror, writes the
rows into the same cache under a host name, and the report can then show one
machine at a time or all of them together.

```sh
# Mirror the home directory of the remote machine, keeping its layout.
scp -r mac13:~/.claude mac13:~/.pi mac13:~/.qwen mac13:~/.codewhale C:/mirrors/mac13/

# Read the mirror and label the rows with the name of the machine.
ai-usage-cli --home C:/mirrors/mac13 --host mac13

# One machine, or all of them (no --hosts means every host in the cache).
ai-usage-cli --no-scan --hosts mac13
ai-usage-cli --no-scan
```

* `--home <path>` reads a mirrored home directory instead of this machine's home.
  The Windows-only stores (Roo Code, Coworker, Qoder, Hermes) are looked for under
  `<path>/.appdata-mirror` and `<path>/.localappdata-mirror`, so a mirrored Windows
  machine keeps them apart from the ones on this machine.
* `--host <name>` labels the rows of that scan. Use the same name every time for
  a machine, otherwise its rows end up under two hosts. The name `local` belongs
  to this machine: a mirrored home needs a name of its own, or the two would
  write over each other's rows.
* `--hosts <a,b>` shows only those hosts from the cache. It can be repeated.
* `--remote <name>` pulls a machine of the machine list over ssh and counts it.
  It can be repeated.
* `--remote-all` pulls every machine of the machine list.

The cache keeps the rows of every machine apart, so the same file read for two
hosts stays two sets of rows, and the totals add up to the sum of the machines.

```sh
# Pull a machine of the machine list and count it.
ai-usage-cli --remote mac13

# Pull every machine of the list.
ai-usage-cli --remote-all
```

The machine list is the one the GUI keeps (`remotes.json` under the data
directory), so a machine added in the window can be pulled from the command line
too.

The files travel with rsync, so only the changed files travel. The rsync of
this side is the one installed here, or the one of **WSL**: the paths are handed
to it in its own terms (`R:\temp` is `/mnt/r/temp` there), and it reaches the
machine with the ssh of WSL and the key the machine is configured with. That
key is copied into WSL while the pull lasts, because the ssh of WSL refuses a
key that the Windows drive shows as readable by everyone.

Every path travels on its own, and the paths that do not write to the same
place travel at the same time, so the machine works on several of them at
once. A machine without an rsync is pulled with a tar pipe over ssh instead
(`ssh+tar`).

The rsync of the machine is looked for in the places it is usually installed
and not only on the path, as the session of a machine often does not have the
whole path: a rsync installed by a package manager is often the newer one, and
the one of the system the older, so the newer one is the one that is used. On
macOS that is `/usr/local/bin/rsync` (or `/opt/homebrew/bin/rsync` on an
Apple Silicon), which `brew install rsync` puts there.

### Cost: three different numbers

Most of these agents run on a subscription, so they report `cost = 0` for every
turn. A price book turns that into a number, but not always a number worth
trusting, so the report keeps them apart:

* **reported** — the cost the agent itself reported. Usually 0 for plan users.
* **estimated** — priced from the provider's own entry in the price book.
* **approx** — the model was recognised but the provider was not (for example
  `custom_provider:oneapi/...`), so the model's canonical price was used instead.

Claude Code, OpenClaude, Qwen Code and Marvis do not record which provider served
the request, so their records land in **approx**.

Records that no price book knows, and records that belong to a plan with an
all-zero price, are counted separately rather than priced at zero. The four counts
(`priced`, `model-only`, `in-plan`, `unpriced`) always add up to the record count.

## The GUI

```sh
cargo run --release -p ai-usage-stat
```

The window shows a header with the scan status, the time window (All / 7d / 30d,
the last seven days to begin with) and the export buttons, a sidebar with the
list of machines, the agent toggles and the remote machines, four KPI cards, a
daily token chart, a top-model chart, and a sortable table of sessions with the
machine each session ran on.

The window has no frame of its own: the header is the titlebar, and it carries
the window's own buttons — minimize, maximize and close — at its right end.
Dragging the header moves the window.

The sidebar lists every machine the cache knows about. "All machines" shows the
totals of all of them, picking one shows only that machine. The agent list
follows the machine that is shown: only the agents that have something in the
cache for it are listed, busiest first, so a machine that never ran one agent
does not show it as a zero. Under the agents there is a button that opens the
folder the agent configuration file is in.

While the numbers of a machine are still on their way, its button turns a
spinner, so a machine that takes a while does not look like a stuck one.

Under the agent list is the name of the file that says which agents are read and
where their files are, so it can be edited. See
[the agent configuration](#the-agent-configuration).

The time window says what is shown, not what is read: a 7-day window only adds up
the records of the last seven days, so it is quicker and the table is shorter.
The files themselves are read when they changed, which the cache knows from the
size and the time of the file, so a machine that did not change is not read
again.

On startup it reads the cache in the background and re-scans the local machine,
so the window comes up right away and the numbers follow when they are there.

### Adding a remote machine

The **Remotes** part of the sidebar holds the machines whose files are pulled
here over ssh. **+ Add remote** opens the form:

| Field | What it is |
| --- | --- |
| Name | The name the rows carry in the report. |
| SSH target | `user@host` to ssh into. |
| Port | The ssh port, 22 by default. |
| Identity file | The private key to authenticate with, when the default one does not fit. |
| Remote home | The home directory on the remote that holds the agent files. |
| Local mirror folder | Where the files land here. Defaults to a folder under the local app data folder. |
| Extra paths | More paths under the remote home, comma separated. |

**Test connection** asks the machine over ssh whether it answers and reports the
home directory it lives in, which is worth pasting into the remote home field, as
that is where the agent files have to be. **Save** keeps the machine in the list
(in `remotes.json` under the data directory), and pressing a machine in the list
opens its form again, where it can also be removed.

The name of a machine cannot be `local`: that name belongs to this machine, and
two machines with one name would write over each other's rows. Removing a
machine takes its rows out of the cache as well, so it leaves nothing behind in
the totals. A `remotes.json` that cannot be read is left alone — the program
says so in the status line rather than writing an empty list over it.

Every **Rescan** pulls the remote files first, so the numbers are the ones of
the remote machine as of that moment:

* **rsync** when it is installed: only the changed files travel, so a rescan of
  a machine with a lot of history stays quick.
* **ssh + tar** otherwise: the files are streamed through a tar pipe. It copies
  everything each time, so it is slower than rsync on a large mirror.

A machine that could not be pulled says so in red in the sidebar, with the
error the machine gave.

### When things are read

Reading the agent files is left to the user, so nothing happens behind their
back:

* At startup the local machine is read once.
* Pressing a machine in the sidebar only changes what is shown. The numbers
  come from the cache, which makes switching between machines instant.
* A remote machine is pulled the first time it is opened in a run, and only
  then. Opening it again shows the cache.
* **Rescan** reads the local machine and pulls every remote machine again.

The files land in the mirror folder, keeping the layout of the remote home, and
the mirror is then read like a home directory: the rows go into the same cache
under the name of the machine, and the report shows them next to the local
ones.

A database is pulled by its own name and not with the folder around it, as that
folder can hold gigabytes that are of no use here: the folder of Hermes on
macOS is several gigabytes, while its database is a few hundred megabytes. The
files that sit beside a database — the log of the writes that are not in it yet
— come with it, so it can be read.

### Why switching is quick

The numbers of a machine are put together from every record the cache holds for
it, which is a lot of work on a machine with a long history. It happens in a
background thread, so the window stays responsive while it runs, and the numbers
of a machine that was shown already are kept, so going back to it is instant.

A release build is a windowed app: no console window pops up behind it, and
pulling a remote machine opens none either. Debug builds keep the console, where
Rune's diagnostics are worth reading.

> **Headless snapshots need a debug build.** `ai-usage-stat --snap out.png` and
> `--tree out.txt` hang in a release build — this reproduces with a two-line Rune
> app, so it is a bug in Rune's release-mode headless capture, not in this project.
> Use `cargo run -p ai-usage-stat -- --snap out.png` (debug) for headless captures.

## Counting a turn

One assistant turn is one API request, but the agents do not all write it the same
way. Claude Code and OpenClaude write **one line per content block**, and every one
of those lines repeats the same usage — the input and the cache numbers belong to
the request, and only the last block knows how many tokens came out. Summing the
lines would count the same request several times, so the collector folds the blocks
of a message into one record and keeps the last line.

OpenClaude writes a compacted copy of some sessions next to the original. The copies
carry the same session id, so the record key is the same and they are counted once.

Two of the agents do not report enough to be priced well:

* **QClaw** routes the models itself, so the model is always `modelroute` and no
  price book knows it. The tokens are exact, the price is not.
* **CodeWhale** only writes a token total per session, without a split and without
  per-turn usage. The total is counted as **input**, so the token count is exact
  while the price of those tokens is an estimate.

**Qoder** picks the model itself too and only writes the routing name (`auto`,
`efficient`), so its records can at best be priced by that name.

A few of them write the tokens in a way that has to be taken apart again:

* **Marvis** and **Kun** count the cached tokens as part of the input, so the cache
  read is taken out of the input. Marvis also counts the thinking tokens as part of
  the output, so they are taken out of it.
* **Qoder** counts the cached tokens as part of the prompt as well, so the same is
  done there.
* **Kun** writes its cost in yuan, so the cost is left out and the tokens are priced
  from the price book instead.
* **Roo Code** writes the usage of a request as a JSON string inside the message
  line. The extension does not record which model served the request, only which
  API profile it used, so the model stays unknown and the records are not priced.
* **Hermes** writes one row per session and model, with a row for the chat itself
  and a row for each side job such as a title or a compression. Every profile
  under `hermes/profiles/` keeps its own database, and those sessions are its own.
* **OMP** writes the side jobs of a session, such as the title of the session,
  as separate entries next to the messages. Those are real requests, so they are
  counted as well.
* **Freehand** writes one `model_call` line per request in the journal of the
  session, with the tokens it used. The input of a call includes the cached
  tokens, so the cache read is taken out of the input, and the thinking tokens
  sit inside the output, so they are taken out of it as well. The provider of a
  session is the channel it talks to (`openai-chat` here), which no price book
  knows, so the model is priced on its own and the cost is an estimate.

## What is not collected

WorkBuddy stores the size of the context window rather than the tokens it used,
and the remaining agents on this machine (Codex CLI, Gemini CLI, Cline, Copilot
CLI, Lingma, Trae) have no usage data in their logs at all. They are left
out rather than guessed at. The cron log of QClaw is left out for the same
reason: it holds the size of the context of a scheduled run, not the tokens
the run used.

## Sources

| Agent | Where its logs live |
| --- | --- |
| OpenCode | `~/.local/share/opencode/opencode.db` |
| DeepSeek Harness | `~/.dsh/sessions/<project>/<session>/session.v*.jsonl.zstd` |
| minimax Code | `~/.minimax/v2/sqlite/runtime-state.sqlite` and `~/.minimax/sqlite.db` |
| Pi | `~/.pi/agent/sessions/<project>/<ts>_<uuid>.jsonl` |
| Hermes | `%LOCALAPPDATA%\hermes/state.db` and `%LOCALAPPDATA%\hermes\profiles\<profile>\state.db` (on macOS `~/.hermes/state.db` and `~/.hermes/profiles`) |
| Claude Code | `~/.claude/projects/<project>/<session>.jsonl` |
| OpenClaude | `~/.openclaude/projects/<project>/<session>.jsonl` |
| Qwen Code | `~/.qwen/projects/<project>/chats/<session>.jsonl` |
| QClaw | `~/.qclaw/agents/<agent>/sessions/<session>.jsonl` |
| CodeWhale | `~/.codewhale/sessions/<session>.json` |
| Marvis | `~/.marvis/database/data.db` |
| Kun | `~/.kun/data/index.sqlite3` |
| Roo Code | `%APPDATA%\Code\User\globalStorage\rooveterinaryinc.roo-cline\tasks\<task>\ui_messages.json` (and the same under `%APPDATA%\Void\...` for Void) |
| Coworker | `%APPDATA%\coworker\coworker.db` |
| Qoder | `%APPDATA%\Qoder\SharedClientCache\cache\db\local.db` |
| OMP | `~/.omp/agent/sessions/<project>/<ts>_<uuid>.jsonl` |
| deveco | `~/.local/share/deveco/deveco.db` |
| EasyClaw | `~/.easyclaw/agents/main/sessions/<session>.jsonl` |
| Freehand | `~/.freehand/sessions/<session>/log/journal.jsonl` |

The price books live at `~/.dsh/storages/dsh-context/price-book.v1.json` and
`%LOCALAPPDATA%\hermes/models_dev_cache.json`.

### Adding another agent

The sources are compiled in, so there is no "add source" dialog: a new agent is a
collector, not a setting. To add one:

1. Add a variant to `Agent` in `crates/ai-usage-core/src/model.rs`, with its
   `as_str` (the name in the cache and the CLI) and its `label` (the name in the UI),
   and list it in `Agent::ALL`.
2. Write `crates/ai-usage-core/src/sources/<name>.rs`: a `Collector` that lists the
   agent's files as `SourceUnit`s and turns one file into `UsageRecord`s. The pi
   collector is the shortest example.
3. Give the agent its place in the configuration file
   (`agents.rs`, `default_paths`) and register the collector in `sources::all`.

The window and the CLI need no change: the sidebar toggles are built from
`Agent::ALL`, and `--agent <name>` reads the same list. Bump `SCHEMA_VERSION` in
`store.rs` when a collector starts reading a file differently, so the cached rows
are dropped instead of mixed with rows that mean something else.

The dsh sessions are zstd-compressed and use multi-frame streams, so they are
decoded with `zstd` (libzstd) rather than a pure-Rust decoder, which rejects
their block sizes.

## The agent configuration

The agents that are read, and the place their files live, are in
`%LOCALAPPDATA%\ai-usage-stat\agents.json`. The file is written with the
defaults the first time the program runs, and can be edited by hand:

```json
{
  "agents": [
    {
      "id": "claude",
      "label": "Claude Code",
      "enabled": true,
      "paths": ["~/.claude/projects", "D:/work/.claude/projects"]
    },
    {
      "id": "hermes",
      "label": "Hermes",
      "enabled": false,
      "paths": ["%DATA%/hermes/state.db", "%DATA%/hermes/profiles"]
    }
  ]
}
```

* `id` is the name the program knows the agent by (`Agent::as_str`). An id it does
  not know is ignored and named in the sidebar.
* `label` is the name that is shown. It falls back to the built-in one.
* `enabled` says whether the agent is read at all. An agent that is switched off
  is not listed and holds no numbers, though what it wrote before stays in the
  cache and comes back when it is switched on again.
* `paths` is where its files are. An agent may have more than one path; each one
  is read. For minimax Code the first path is the database of the newer runtime
  and the second the one of the older runtime; for Hermes the first path is the
  database and the second the folder that holds the profiles. The places the
  agent has by default are always read and the entry adds the other ones, so the
  same entry finds the files on this machine and on a mirrored one.

An agent the file does not mention is read with the places it has by default, so
an agent that is added in a later version works without the file being changed.

A path is written as it is, or with `~` for the home folder, `%DATA%` for the data
folder of the machine (`%LOCALAPPDATA%` on Windows, `~/.local/share` on a mirrored
home) and `%APPDATA%` for the roaming folder. That is what makes the same entry
find the files on this machine and on a mirrored one.

A remote machine is asked for the same places: the paths under its home are
pulled from it, so a path that is moved is followed there as well. A path that
is not under the home of the remote machine (a folder of another disk) is not
there, so it is not asked for; add it to the `extra_paths` of the machine in
`remotes.json` instead.

The file is read again at every scan, so a change takes effect when **Rescan** is
pressed, and at the next start of the program.

## The cache

The cache lives at `%LOCALAPPDATA%\ai-usage-stat\cache.db`. Each source file is
tracked by path, size and modification time, so a scan only re-reads what changed.
A source file is tracked per host, so the rows of one machine are replaced only
when that machine's copy of the file changes. Deleting the file forces a full
re-scan.

Every row carries the machine it belongs to, and the key of a row carries it
too: two machines that hold the same message keep two rows instead of writing
over each other. The name `local` belongs to this machine, so a remote machine
cannot take it.

The version of the schema is in the database itself. When it does not match the
one the program expects, the cache is emptied and filled again, so a change in
the shape of the rows does not mix with the old ones.
