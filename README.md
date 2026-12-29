<div align="center">

<img src="docs/assets/banner.svg" alt="Quarry: the open-source, AI-native database client" width="100%">

<p>
  <a href="https://github.com/Dipendra-creator/quarry/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/Dipendra-creator/quarry?style=flat-square&color=0B7A6E&label=release"></a>
  <a href="https://github.com/Dipendra-creator/quarry/actions/workflows/release.yml"><img alt="Build status" src="https://img.shields.io/github/actions/workflow/status/Dipendra-creator/quarry/release.yml?branch=main&style=flat-square&label=build"></a>
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-22C55E?style=flat-square"></a>
  <img alt="Windows, macOS and Linux" src="https://img.shields.io/badge/platforms-Windows%20%7C%20macOS%20%7C%20Linux-6366F1?style=flat-square">
  <img alt="Written in Rust with GPUI" src="https://img.shields.io/badge/Rust-GPUI-F74C00?style=flat-square&logo=rust&logoColor=white">
  <img alt="MCP server included" src="https://img.shields.io/badge/MCP-server%20included-A855F7?style=flat-square">
  <a href="https://x.com/DipendraBhardwa"><img alt="Follow @DipendraBhardwa on X" src="https://img.shields.io/badge/Follow-%40DipendraBhardwa-000000?style=flat-square&logo=x&logoColor=white"></a>
</p>

<h3>
  <a href="https://github.com/Dipendra-creator/quarry/releases/latest">Download</a>
  <span> · </span>
  <a href="#features">Features</a>
  <span> · </span>
  <a href="#the-ai-assistant">AI assistant</a>
  <span> · </span>
  <a href="#use-quarry-from-any-ai-agent">MCP</a>
  <span> · </span>
  <a href="docs/ARCHITECTURE.md">Architecture</a>
  <span> · </span>
  <a href="#contributing">Contributing</a>
</h3>

<p><b>English</b> · <a href="README.zh-CN.md">简体中文</a></p>

</div>

**Quarry** is a free, open-source database client for Windows, macOS and Linux. One native
app opens PostgreSQL, MySQL, MariaDB, SQL Server, SQLite, CockroachDB, YugabyteDB, TiDB,
ClickHouse, Redis and MongoDB, and has ready-made connections for Supabase, Neon,
TimescaleDB, Amazon RDS/Aurora and PlanetScale. There is no account, no license key and no
paid version.

- **Every connection starts read-only.** You switch it to full access yourself, and one
  tagged production asks first.
- **Edits wait for you.** What you change in a table is staged, with its SQL to look at, until
  you commit it. Before a statement that would lock a table or touch many rows, Quarry warns.
- **AI is there if you want it, within limits you set.** It reads your schema, explains query
  plans and, unless you turn that off, asks before it changes anything. A connection can be
  hidden from AI tools, and the included MCP server can be held to the connections you name.

<img src="docs/assets/demo.webp" alt="A demo in 67 seconds. Quarry joins orders from PostgreSQL, customers from MySQL and targets from an Excel file, and shows the result as a chart. Then a price is changed in the result of a join, saved and undone, a risky index is stopped, and a change that an AI agent asks for is denied." width="100%">

<p align="center"><sub>Quarry 0.6.0 in 67 seconds, on made-up data.</sub></p>

**Install it** on macOS or Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/Dipendra-creator/quarry/main/install.sh | sh
```

or on Windows, in PowerShell:

```powershell
irm https://raw.githubusercontent.com/Dipendra-creator/quarry/main/install.ps1 | iex
```

Both take the latest release, check it against its published SHA-256 checksum and install it
without administrator rights. You can read [install.sh](install.sh) and [install.ps1](install.ps1)
first, or [download a package](#download) yourself.

> [!NOTE]
> **Why does my system warn me about Quarry?** The Windows packages aren't signed, and the macOS app isn't notarized by Apple. Both need a paid developer certificate, and Quarry is a free project that doesn't earn anything yet. Signing is one of the first things we'll pay for once it does.
>
> Until then, you can check what you're installing. All the code is in this repository, GitHub Actions builds every package from it, and `SHA256SUMS.txt` in each release lets you verify your download. The [Download section](#download) below shows how to open Quarry on macOS.

> [!TIP]
> Quarry is new and looking for its first regular users. If you try it, please
> [say how it went](https://github.com/Dipendra-creator/quarry/issues/new?template=first-try.yml),
> also when something did not work.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/screenshots/hero-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/screenshots/hero-light.png">
  <img alt="Quarry with a query that adds up revenue by month and category, and its result as a line chart with a line per category. Tables, views and functions are in the sidebar." src="docs/assets/screenshots/hero-dark.png" width="100%">
</picture>

<p align="center"><sub>A query and its chart, on made-up data. The theme follows your system.</sub></p>

## Why Quarry exists

Many developers keep a database client open all day. The best ones are fast and pleasant
to use, but they are usually closed source, tied to an account and limited until you buy
a license. AI models, meanwhile, have become good at SQL. But a chat window does not know
your schema, and an agent holding a raw connection string runs whatever it writes.

Quarry brings both together in one open-source app: a fast client for your daily work, and
an assistant that works through the same engine as the UI.
Anything you can do in the app, an AI can do through a tool, under your rules.

<table>
  <tr>
    <td align="center" width="25%" valign="top">
      <img src="docs/assets/icon-free.svg" width="56" alt=""><br>
      <b>Free and open</b><br>
      <sub>No accounts, license keys or paywalls. MIT licensed.</sub>
    </td>
    <td align="center" width="25%" valign="top">
      <img src="docs/assets/icon-ai.svg" width="56" alt=""><br>
      <b>Knows your database</b><br>
      <sub>The assistant reads tables, views, functions and query plans before it answers.</sub>
    </td>
    <td align="center" width="25%" valign="top">
      <img src="docs/assets/icon-approve.svg" width="56" alt=""><br>
      <b>You approve every change</b><br>
      <sub>Reads run freely. A change shows its exact SQL and waits for you.</sub>
    </td>
    <td align="center" width="25%" valign="top">
      <img src="docs/assets/icon-native.svg" width="56" alt=""><br>
      <b>Native</b><br>
      <sub>Rust and GPUI, the GPU-accelerated UI framework from Zed. No Electron.</sub>
    </td>
  </tr>
</table>

## Download

The install commands at the top are the quickest way. To do it by hand, get the package for
your system from the [latest release](https://github.com/Dipendra-creator/quarry/releases/latest). Every package
includes the desktop app and the MCP server, and `SHA256SUMS.txt` covers them all.

| Platform | CPU | Packages | Build baseline |
| --- | --- | --- | --- |
| Windows | x64 (Intel/AMD) | Installer EXE, portable ZIP | Windows 10 1809+ |
| Windows | ARM64 | Installer EXE, portable ZIP | Windows 11 |
| macOS | Intel x64 | DMG, zipped Quarry.app | macOS 12+ deployment target; tested on macOS 15 |
| macOS | Apple silicon ARM64 | DMG, zipped Quarry.app | macOS 12+ deployment target; tested on macOS 15 |
| Linux | x64 | DEB, tar.gz | Ubuntu 22.04 / glibc 2.35 |
| Linux | ARM64 | DEB, tar.gz | Ubuntu 22.04 / glibc 2.35 |

> [!NOTE]
> Windows packages are unsigned. macOS builds are ad hoc signed, **not Developer ID signed
> or Apple notarized**, so macOS asks you to confirm the first launch (see below).

<details>
<summary><b>Windows</b></summary>

Run `QuarrySetup-<version>-<arch>.exe`. It installs for the current user without admin
rights, or for all users if you select that. It adds Start menu and optional desktop
shortcuts and an uninstaller. For portable use, extract the ZIP and run `quarry.exe`.
Uninstalling keeps saved connections and passwords.

</details>

<details>
<summary><b>macOS</b></summary>

Open the matching DMG and drag Quarry to Applications, or extract the app ZIP. If macOS
blocks a download you trust, use System Settings → Privacy & Security → Open Anyway
([Apple's instructions](https://support.apple.com/en-us/102445)). The MCP executable is
`/Applications/Quarry.app/Contents/MacOS/quarry-mcp`.

</details>

<details>
<summary><b>Linux</b></summary>

On Ubuntu/Debian-compatible systems, install the matching DEB with apt:

```sh
sudo apt install ./Quarry-<version>-linux-x64.deb
```

Or extract the tarball and run its `quarry` executable. Portable builds use the host's
graphics and TLS libraries; on Ubuntu 22.04, install `libfontconfig1 libfreetype6
libssl3 libvulkan1 libwayland-client0 libx11-xcb1 libxkbcommon-x11-0` if needed. The DEB
declares its shared-library dependencies automatically. A working X11 or Wayland session
and a Vulkan-capable graphics driver are required.

</details>

<details>
<summary><b>Removing Quarry</b></summary>

On Windows, use the installed apps in Settings. On macOS, move `Quarry.app` to the Trash. After
`install.sh` on Linux, delete `~/.local/opt/quarry`, the links `quarry` and `quarry-mcp` in
`~/.local/bin`, and `~/.local/share/applications/io.github.dipendra-creator.quarry.desktop`. Your
settings stay, see *Where your data lives* below.

</details>

<details>
<summary><b>Updates</b></summary>

From version 0.2.0, Quarry keeps itself up to date from these releases. At launch (at most
every 12 hours) it asks GitHub for the latest release; when there is a newer one, an
**Update to x.y.z** button appears in the title bar. Quarry then downloads the package for
your system, checks it against the release's `SHA256SUMS.txt`, installs it and restarts:

- **macOS:** the new `Quarry.app` replaces the current one, wherever it is installed.
- **Windows:** the new installer upgrades the installation silently; a portable copy has
  its files replaced in place.
- **Linux:** a tarball copy has its files replaced in place. A DEB install downloads the
  new package and opens it in your software installer, because `/usr/bin` needs root.

Check by hand with **Check for updates…** in the menu (or the Quarry menu on macOS), and
turn the automatic check off in Preferences → General. Versions before 0.2.0 cannot
update themselves: install 0.2.0 once by hand.

</details>

<details>
<summary><b>Where your data lives</b></summary>

Settings live in `%APPDATA%\Quarry` on Windows, `~/Library/Application Support/Quarry` on
macOS and `~/.config/Quarry` on Linux: `connections.json`, `queries.json`,
`history.jsonl`, `settings.json`, `keymap.json` (your keyboard shortcuts), `backups.json`,
`dashboards.json`, `known_hosts`, `tabs` (the tabs to open again), `tables` (how each table was left)
and `workbench.db` (the rows you put in the workbench). Set `QUARRY_CONFIG_DIR` to use another
folder. Passwords and API keys never go into these files. They are stored in Windows
Credential Manager, the macOS Keychain or the Linux kernel keyring, under the service name
`quarry`.

</details>

## Try it in two minutes

**With Docker on your computer,** Quarry makes a database for you to try:

1. Open Quarry and click **Pick a database…** under *Just for testing?* Later, find it under
   **Create connection…** → **Just for testing…**
2. Choose an engine. Quarry shows how big the download is, starts the server and fills a small,
   made-up shop: customers, products and orders, linked to each other.
3. It opens with a few queries to run, and with questions to ask the AI assistant.

It works on this computer only: the server listens on `127.0.0.1`, where the user name and
password are both `root`. If its port is taken, Quarry finds a free one and asks before it uses
that. Stop or remove the database in the same window. Quarry only ever touches the containers
it made. SQL Server needs you to accept Microsoft's terms first.

**Without Docker,** [`examples/demo.sql`](examples/demo.sql) creates a small, fictional shop in SQLite, so no
database server is needed.

1. Open Quarry, click **Create connection…**, choose **SQLite** and type a path for a new
   file, such as `demo.db`. SQLite creates the file when you connect.
2. Press <kbd>Ctrl</kbd>+<kbd>E</kbd>, paste the contents of `examples/demo.sql`, and run
   it all with <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Enter</kbd>. Refresh the sidebar with
   <kbd>Ctrl</kbd>+<kbd>R</kbd>.
3. Press <kbd>Ctrl</kbd>+<kbd>L</kbd> and ask: *"Which customers haven't ordered in the
   last 60 days?"* The answer is Robin, and Jordan, who has never ordered.
4. Ask it to mark those customers inactive. Quarry shows the `UPDATE` it wants to run and
   waits for you to allow or deny it.

The assistant uses the Claude Code CLI by default. To use Codex, the Anthropic API or the
OpenAI API instead, open Preferences → AI (<kbd>Ctrl</kbd>+<kbd>,</kbd>).

## Features

<img src="docs/assets/screenshots/data-grid.png" alt="The orders table in Quarry's data grid, with column types in the header, NULLs highlighted, and the selected row's fields in the right-hand pane." width="100%">

The short version. [Everything in detail is here](https://github.com/Dipendra-creator/quarry/blob/main/docs/FEATURES.md).

- **Data grid** with filters, inline editing, foreign keys to follow, blocks of cells to copy
  as CSV, JSON, Markdown or SQL, and changes that wait until you commit them.
- **SQL editor** with autocomplete, one query on several databases, editable results,
  parameters, a folder of `.sql` files, and query plans in plain words.
- **The workbench** joins anything with anything: a PostgreSQL result, a MySQL table and an
  Excel or CSV file in one SQL query, on your computer.
- **Undo and a risk check:** put back rows after you saved them, and see before a statement
  runs how many rows it touches and whether it locks the table.
- **Change history** for PostgreSQL and SQLite: earlier versions of every row, whichever
  program changed it.
- **Charts and dashboards** from any result.
- **Tools for whole databases:** diagrams, comparing and copying between engines, masked test
  copies, a database doctor, users and permissions, automatic backups.
- **Redis and MongoDB** as readable JSON, or in the same grid.
- **Connections** over SSH, from a pasted URL or your `~/.ssh/config`, with passwords in the
  OS keychain. Read-only until you say otherwise.

<img src="docs/assets/screenshots/workbench.png" alt="The workbench with the tables orders, customers and sales_targets. One query joins all three and shows, for every city, its manager, what was sold and how much of the target that is." width="100%">

<p align="center"><sub>Orders from PostgreSQL, customers from MySQL and targets from Excel, in one query.</sub></p>

<img src="docs/assets/screenshots/risk.png" alt="Quarry stops a CREATE INDEX: the table of 400,000 rows could not be written until it is done. It offers the same index built CONCURRENTLY." width="100%">

<p align="center"><sub>An index that would have blocked writes on 400,000 rows, stopped, with a safer one offered.</sub></p>

### Supported databases

| Database | Driver | Status |
| --- | --- | --- |
| PostgreSQL | [`tokio-postgres`](https://crates.io/crates/tokio-postgres) | Passes live tests against a real server |
| MySQL | [`mysql_async`](https://crates.io/crates/mysql_async) | Passes live tests against a real server |
| MariaDB | [`mysql_async`](https://crates.io/crates/mysql_async) | Shares the MySQL driver |
| SQL Server (2012+, Azure SQL) | [`tiberius`](https://crates.io/crates/tiberius) | Passes live tests against SQL Server 2022 |
| SQLite | [`rusqlite`](https://crates.io/crates/rusqlite), bundled | Passes end-to-end tests |
| CockroachDB | [`tokio-postgres`](https://crates.io/crates/tokio-postgres) | Passes live tests against CockroachDB 26 |
| YugabyteDB (YSQL) | [`tokio-postgres`](https://crates.io/crates/tokio-postgres) | Passes the PostgreSQL live tests |
| TiDB | [`mysql_async`](https://crates.io/crates/mysql_async) | Passes live tests against TiDB 7.5 |
| ClickHouse, ClickHouse Cloud | HTTP, with [`reqwest`](https://crates.io/crates/reqwest) | Passes live tests against a real server. New, and rows are read-only in the grid |
| Redis, Valkey | [`redis`](https://crates.io/crates/redis) | Passes live tests against Redis 7 |
| MongoDB | [`mongodb`](https://crates.io/crates/mongodb) | Passes live tests against MongoDB 8 |

Cloud services that are one of these underneath have their own tile in **Create
connection**, with the port, user, database and SSL mode they need filled in: Supabase,
Neon, TimescaleDB and Amazon RDS / Aurora (PostgreSQL), PlanetScale (MySQL) and ClickHouse Cloud.

SQL Server connections use SQL Server authentication (user and password). Scripts may use
`GO` batch separators, and procedure, function and trigger bodies run as one statement.
The editor's row limit becomes `SELECT TOP (n)`.

MySQL, MariaDB, TiDB, CockroachDB and YugabyteDB keep the schema changes that ran before an
error in a batch, so Quarry applies structure edits one at a time there and says which ones
were made. MongoDB without a replica set has no multi-document transactions, so grid edits
run one at a time and an error says how many were made. Redis connections are single-node
(no Redis Cluster yet). The sidebar lists the first 10,000 keys, and looks among all of them on
the server when you ask it to.

ClickHouse is made to add and read rows, not to change single ones, so its rows cannot be
edited in the grid. SQL, imports, plans and new tables from a form or a file work, and columns
are changed with `ALTER TABLE` in the editor. The tools for whole databases, undo and
committing by hand are not there for it.

More are on the [roadmap](#roadmap).

## The AI assistant

Press <kbd>Ctrl</kbd>+<kbd>L</kbd> or click the sparkles button in the title bar. Each
connection gets its own chat, and the assistant works through Quarry's tools. It is told
never to guess table or column names, and to look them up first.

<img src="docs/assets/screenshots/optimize.png" alt="Ask AI → Optimize on a query. The assistant called explain_query, describe_table on both tables, explain_query again and run_sql, then explained the plan: a full scan of customers because city has no index." width="100%">

<p align="center"><sub>A real session on sample data, in the colors of version 0.3.</sub></p>

What you can ask it:

- **Questions about your data.** It finds the tables, writes the queries, runs them and
  answers.
- **Complex SQL from a description,** including joins, CTEs, aggregates and window
  functions.
- **Explaining a query** you paste, and pointing out its mistakes.
- **Optimizing a query.** It reads the execution plan (`EXPLAIN`, or `EXPLAIN ANALYZE` for
  read-only queries) and the indexes, then proposes a rewrite or indexes and says why they
  help.
- **Changing data or structure,** if you allow it.

Every SQL block in a reply has buttons to open it in a new editor tab, open and run it, or
copy it.

### Choose your AI

| Backend | How it runs | What you need |
| --- | --- | --- |
| **Claude Code** (default) | The `claude` CLI in headless mode, resuming the chat's session | Claude Code installed and signed in |
| **Codex** | The `codex` CLI in headless mode, resuming the chat's thread | Codex installed and signed in |
| **Anthropic API** | The Messages API, streamed, with tool use | An API key; the default model is `claude-opus-5-5` |
| **OpenAI API** | Chat Completions, streamed, with tool calls | An API key; the endpoint can be any OpenAI-compatible server |

The CLIs get Quarry's tools and nothing else: no shell and no file access. Quarry finds
`claude` and `codex` on your login shell's PATH (and in the usual npm, Homebrew and
installer folders), also when it was opened from the Dock or Finder; set the full path in
Preferences → AI if yours lives elsewhere. API keys are
stored in the OS keychain, and Quarry falls back to `ANTHROPIC_API_KEY` or `OPENAI_API_KEY`
if no key is saved.

<p align="center">
  <img src="docs/assets/screenshots/settings-ai.png" alt="Preferences, AI tab: the assistant backend (Claude Code, Codex, Anthropic API, OpenAI API), the CLI's executable and model, a Test button, and AI changes set to Ask first." width="560">
</p>

> [!IMPORTANT]
> The assistant sends your messages, plus what its tools return (schema details and query
> results), to the AI backend you choose. Use a backend you are allowed to share that data
> with.

### You approve every change

Reading is free. Anything that would modify a database (SQL that writes, row edits,
structure edits and imports) passes a gate first. With the default setting, **Ask first**,
Quarry shows the exact statement, what it would do to your data if that is risky, and waits:

<img src="docs/assets/screenshots/approval.png" alt="The approval dialog: 'Allow the AI assistant to change Shop live?' showing an ALTER TABLE, and under it 'Risky: nobody can read or write the table until that is done, which takes a while: it has about 400,000 rows', with a safer way and Deny and Allow buttons." width="100%">

Deny it, or close the dialog, and nothing runs; the model is told the change was refused.
Preferences → AI → **AI changes** offers two other settings:

- **Allow:** changes run without asking, except on connections in an Alert or Safe mode,
  which still ask.
- **Read only:** every change is refused.

`EXPLAIN ANALYZE` of a write statement counts as a write, because it runs the statement.

## Use Quarry from any AI agent

`quarry-mcp`, installed next to the app, is a [Model Context Protocol](https://modelcontextprotocol.io)
server. It gives Claude Code, Codex, Cursor or any other MCP client the same tools the
assistant uses.

```sh
claude mcp add quarry -- "C:\Program Files\Quarry\quarry-mcp.exe"     # Windows install
claude mcp add quarry -- /Applications/Quarry.app/Contents/MacOS/quarry-mcp   # macOS
```

Preferences → AI shows the exact command for your install.

<img src="docs/assets/ai-flow.svg" alt="Diagram of how Quarry's AI works. Inside Quarry, you ask, the assistant calls Quarry's 24 tools, reads go straight to your database and changes wait for your approval. From any MCP client, agents reach the same tools through quarry-mcp and a localhost bridge. When Quarry is closed, quarry-mcp opens saved connections itself and agents can only read." width="100%">

- **While Quarry is open,** `quarry-mcp` attaches to the app through a token-protected
  localhost bridge. Agents work on the connections you have open, and their changes wait
  for your approval in the app. Tools that would close or switch a connection under your
  open tabs are not offered.
- **When Quarry is closed,** it opens your saved connections itself. Nobody is there to
  approve, so agents can only read, whatever a connection's safe mode. Open Quarry, and the
  same agent can ask you.
- **For scripts and tests,** `--allow-writes "Test shop"` lets one connection be changed
  without asking. See [Write policy](docs/AI.md#write-policy).

<details>
<summary><b>The 24 tools</b></summary>

| Tool | Purpose |
| --- | --- |
| `list_connections` | Saved and open connections, with driver, tag, safe mode and connected state |
| `connect` / `disconnect` | Open or close a connection |
| `save_connection` | Save a new connection; the password goes to the keychain |
| `list_databases` / `switch_database` | Databases on the server |
| `list_schemas` | Schemas (PostgreSQL) |
| `list_tables` | Tables, views, materialized views, functions, procedures and sequences |
| `describe_table` | Columns, indexes and foreign keys |
| `get_ddl` | The CREATE statement of any item, including views, functions and procedures |
| `schema_overview` | Every table and view with its columns; the best first call |
| `select_rows` | Rows with filters (all data-view operators), sorting and paging |
| `count_rows` | Row count, optionally filtered |
| `search_data` | Find a text in any column of every table |
| `explain_query` | The execution plan; `analyze` adds real timings for read-only queries |
| `run_sql` | Run one or more statements (adds a `LIMIT` to SELECTs that have none) |
| `insert_row` / `update_row` / `delete_rows` | Row edits by primary key, with `dry_run` |
| `alter_table` | Add, drop or modify columns and indexes, with `dry_run` |
| `import_csv` | Insert CSV rows (text or file) in one transaction |
| `query_history` | Recent statements |
| `list_saved_queries` / `save_query` | The Queries tab |

</details>

[docs/AI.md](docs/AI.md) covers the backends, the bridge protocol and the write policy in
detail.

## Architecture

<img src="docs/assets/architecture.svg" alt="Quarry's crates. quarry-app, the GPUI desktop app, and quarry-mcp, the MCP server, sit on quarry-ai, which turns the engine into 24 tools behind a write gate and runs the chat loop. Everything sits on quarry-core: the Session API, SQL dialects, staged edits, structure edits, import and export, SSH tunnels and the store, with drivers for PostgreSQL (and CockroachDB and YugabyteDB), MySQL (MariaDB, TiDB), SQL Server, SQLite, Redis and MongoDB." width="100%">

```
crates/quarry-core   UI-free engine: drivers, sessions, SQL generation, Redis and mongosh
                     command languages, staged edits, structure edits, import/export,
                     SSH tunnels, storage
crates/quarry-ai     Tools (JSON schemas), write gate, assistant backends, bridge, quarry-mcp
crates/quarry-app    The GPUI desktop app
docs/                Architecture, AI and release notes
examples/            Sample data for trying Quarry
```

[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) explains how the pieces fit together and how
to add a database driver.

## Build from source

You need a stable Rust toolchain (edition 2024; tested with 1.98). On Windows, you also
need the MSVC build tools. On Linux, install the libraries GPUI needs: X11/Wayland,
xkbcommon, fontconfig and Vulkan.

```sh
cargo run -p quarry-app --release          # the desktop app
cargo build -p quarry-ai --release         # target/release/quarry-mcp(.exe), the MCP server
cargo test                                 # unit and SQLite end-to-end tests
```

The first build compiles GPUI and takes several minutes.

To build the Windows installer yourself, install [Inno Setup 6](https://jrsoftware.org/isinfo.php)
(`winget install JRSoftware.InnoSetup`) and run:

```powershell
packaging\windows\build-installer.ps1   # → target\dist\installer\QuarrySetup-<version>-x64.exe
```

The installer build links the C runtime statically, so target machines need no Visual
C++ Redistributable. It requires Windows 10 1809 or later.

<details>
<summary><b>Keyboard shortcuts</b></summary>

Press <kbd>F1</kbd> (or <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>K</kbd>) anywhere for the
Keyboard Shortcuts guide. It lists every shortcut and lets you change them: click a key to
record a new one, **+** to add another, **×** to remove one. If a key already belongs to
another command in the same place, it moves to the one you are editing. Your keys are saved
in `keymap.json` in the settings folder and apply at once. **Reset all** returns to these
defaults. On macOS every Ctrl shortcut also works with Cmd, except Ctrl+Tab and Ctrl+Space.

| Keys | Action |
| --- | --- |
| <kbd>Ctrl</kbd>+<kbd>N</kbd> | Connection list |
| <kbd>Ctrl</kbd>+<kbd>P</kbd> | Open anything (tables, views, functions, saved queries) |
| <kbd>Ctrl</kbd>+<kbd>K</kbd> | Switch database |
| <kbd>Ctrl</kbd>+<kbd>E</kbd> / <kbd>Ctrl</kbd>+<kbd>T</kbd> | New SQL editor tab |
| <kbd>Ctrl</kbd>+<kbd>Enter</kbd> / <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Enter</kbd> | Run current statement or selection / run all |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>X</kbd> | Show how the server would run the statement |
| <kbd>Ctrl</kbd>+<kbd>S</kbd> | Commit staged changes (in an SQL tab: save to Queries) |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>P</kbd> | Preview the SQL of staged changes |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Delete</kbd> | Discard staged changes |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Z</kbd> | Saved changes, with undo |
| <kbd>Ctrl</kbd>+<kbd>I</kbd> / <kbd>Ctrl</kbd>+<kbd>D</kbd> / <kbd>Delete</kbd> | Insert row / duplicate row / delete selected row |
| <kbd>Ctrl</kbd>+<kbd>F</kbd> | Filter bar |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F</kbd> | Find a value in every table |
| <kbd>Ctrl</kbd>+<kbd>R</kbd> / <kbd>F5</kbd> | Reload |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>R</kbd> | Reconnect |
| <kbd>Shift</kbd>+<kbd>F5</kbd> | Disconnect |
| <kbd>Ctrl</kbd>+<kbd>W</kbd>, <kbd>Ctrl</kbd>+<kbd>Tab</kbd>, <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Tab</kbd> | Close, next and previous tab |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>T</kbd> | Open the last closed tab again |
| <kbd>Ctrl</kbd>+<kbd>=</kbd> / <kbd>Ctrl</kbd>+<kbd>-</kbd> | Larger / smaller text of tables and SQL |
| <kbd>Ctrl</kbd>+<kbd>Space</kbd> | Toggle the row detail pane |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>C</kbd> | Toggle the console log |
| <kbd>Ctrl</kbd>+<kbd>0</kbd> | Toggle the sidebar |
| <kbd>Ctrl</kbd>+<kbd>.</kbd> | Processes (cancel/kill) |
| <kbd>Ctrl</kbd>+<kbd>L</kbd> | AI assistant |
| <kbd>Ctrl</kbd>+<kbd>O</kbd> / <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>S</kbd> | Open a `.sql` file / save the editor to a file |
| <kbd>Ctrl</kbd>+<kbd>,</kbd> | Preferences |
| <kbd>F1</kbd> / <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>K</kbd> | Keyboard shortcuts guide |

</details>

<details>
<summary><b>Tests</b></summary>

`cargo test` runs the unit tests, the SQLite end-to-end tests, and the AI layer's tests,
including both API backends against a local mock server. The live tests for the server
drivers run only when you point them at real servers:

```sh
docker run -d --rm --name quarry-test-pg -e POSTGRES_PASSWORD=quarry -p 127.0.0.1:55432:5432 postgres:17
docker run -d --rm --name quarry-test-mysql -e MYSQL_ROOT_PASSWORD=quarry -e MYSQL_DATABASE=shop -p 127.0.0.1:53306:3306 mysql:8.4
docker run -d --rm --name quarry-test-mssql -e ACCEPT_EULA=Y -e MSSQL_SA_PASSWORD=Quarry_Test_123 -p 127.0.0.1:51433:1433 mcr.microsoft.com/mssql/server:2022-latest
docker run -d --rm --name quarry-test-crdb -p 127.0.0.1:26257:26257 cockroachdb/cockroach start-single-node --insecure
docker run -d --rm --name quarry-test-yb -p 127.0.0.1:5433:5433 yugabytedb/yugabyte bin/yugabyted start --background=false
docker run -d --rm --name quarry-test-tidb -p 127.0.0.1:4000:4000 pingcap/tidb
docker run -d --rm --name quarry-test-redis -p 127.0.0.1:56379:6379 redis:7-alpine
docker run -d --rm --name quarry-test-mongo -p 127.0.0.1:57017:27017 mongo:8
QUARRY_TEST_PG=127.0.0.1:55432:postgres:quarry \
QUARRY_TEST_MYSQL=127.0.0.1:53306:root:quarry \
QUARRY_TEST_MSSQL=127.0.0.1:51433:sa:Quarry_Test_123 \
QUARRY_TEST_COCKROACH=127.0.0.1:26257:root: \
QUARRY_TEST_YUGABYTE=127.0.0.1:5433:yugabyte: \
QUARRY_TEST_TIDB=127.0.0.1:4000:root: \
QUARRY_TEST_REDIS=127.0.0.1:56379:: \
QUARRY_TEST_MONGO=127.0.0.1:57017:: \
cargo test -p quarry-core --test live -- --test-threads=1
```

`QUARRY_TEST_SSH` and `QUARRY_TEST_PG_VIA_SSH` add the SSH tunnel test (see
`crates/quarry-core/tests/live.rs`). The live assistant test runs real model turns, which
can incur provider charges, so it runs only when you name a backend, for example
`QUARRY_TEST_AI=claude_code cargo test -p quarry-ai --test live_assistant` (see
[docs/AI.md](docs/AI.md#tests)).

</details>

<details>
<summary><b>Releasing</b></summary>

The [Release workflow](.github/workflows/release.yml) builds and tests all six desktop
targets on pushes to main. It publishes all packages together when a version tag is pushed.
Update the workspace version in `Cargo.toml`, run `cargo check` to refresh `Cargo.lock`,
and commit the changes before tagging. For example, after updating the version to
`0.1.3`:

```sh
git tag -a v0.1.3 -m "Quarry v0.1.3"
git push origin main
git push origin v0.1.3
```

The workflow checks the tag against the workspace version, runs the unit and SQLite
tests, verifies native executables and MCP startup, and publishes the 12 packages with
SHA-256 checksums only after all six targets pass. A branch run builds without
publishing; a tag run publishes. No extra secrets are required for these unsigned or ad
hoc signed packages. See [docs/RELEASING.md](docs/RELEASING.md) for the native packaging
commands and the signing status.

</details>

## Roadmap

Not there yet:

- [ ] Drivers: DuckDB, Oracle, Redshift, Greenplum, Vertica, Cassandra,
      Snowflake, BigQuery, libSQL/Turso, Cloudflare D1, DynamoDB, Elasticsearch
- [ ] Change history for MySQL, MariaDB and SQL Server
- [ ] Redis Cluster and Sentinel
- [ ] Map view
- [ ] Plugins, more UI languages

## Contributing

Quarry is young, and trying it is the most useful contribution right now.

- **Tried it?** [Say how it went](https://github.com/Dipendra-creator/quarry/issues/new?template=first-try.yml),
  good or bad.
- **Found a problem?** [Report it](https://github.com/Dipendra-creator/quarry/issues/new?template=bug.yml)
  with your OS, CPU, Quarry version, database and the steps to reproduce it.
- **Want to send code?** Keep database behavior in `quarry-core`, so the UI and the AI
  share it, and run `cargo test` before opening a pull request. To add a database, follow
  [Adding a driver](docs/ARCHITECTURE.md#adding-a-driver).

## License and acknowledgements

Quarry is released under the [MIT License](LICENSE). It is not affiliated with TablePlus;
it uses its own name and icons, and none of TablePlus's artwork.

Built on [GPUI](https://gpui.rs) by Zed Industries; [GPUI Kit](https://gpui-kit.com) and
GPUI Component by Longbridge; [Lucide](https://lucide.dev) icons; and the
[`tokio-postgres`](https://crates.io/crates/tokio-postgres),
[`mysql_async`](https://crates.io/crates/mysql_async),
[`rusqlite`](https://crates.io/crates/rusqlite) and [`russh`](https://crates.io/crates/russh)
crates.
