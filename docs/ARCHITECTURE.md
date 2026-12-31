# Architecture

Quarry has three crates. The rule that keeps them apart: **database behavior lives in
`quarry-core`**, and both the UI and the AI layer call it. Nothing that touches a
database is written in UI code, so anything a person can do in the app, an agent can do
through `quarry-ai`.

```
            ┌──────────────┐        ┌──────────────┐
            │  quarry-app  │        │  quarry-ai   │── quarry-mcp (stdio MCP server)
            │ (GPUI views) │        │ (JSON tools) │
            └──────┬───────┘        └──────┬───────┘
                   │  Arc<Session>          │
                   ▼                        ▼
            ┌─────────────────────────────────────┐
            │ quarry-core                         │
            │  Session ── Driver (trait) ── PG / MySQL / SQL Server / SQLite / ClickHouse / Redis / MongoDB
            │  sql: dialect, filters, splitting, auto-limit, format
            │  commands, mongo_shell: Redis and mongosh command languages
            │  changes: staged row edits → INSERT/UPDATE/DELETE
            │  alter: structure edits → ALTER/CREATE/DROP INDEX
            │  import / export, ssh tunnel, store (files + keychain)
            └─────────────────────────────────────┘
```

## quarry-core

- `driver::Driver` is one async trait per engine: list databases, schemas and items,
  read a table's structure, produce DDL, run one statement, run a batch atomically, and
  list a schema's columns. `driver::connect` picks the implementation.
  - PostgreSQL uses `tokio-postgres`. User SQL goes through the simple (text) protocol, so
    every value comes back exactly as the server prints it. A `prepare` beforehand
    supplies the column types. Batches go out as one multi-statement query, which
    PostgreSQL runs as a single implicit transaction.
  - MySQL and MariaDB use `mysql_async` on one connection behind a mutex. Batches run
    inside `START TRANSACTION … COMMIT`. Columns with the binary charset come back as
    bytes.
  - CockroachDB and YugabyteDB use the PostgreSQL driver, and TiDB the MySQL one. Each
    `DriverKind` has a `base()` engine whose dialect it shares; the drivers branch on the
    kind only where the servers differ (CockroachDB's hex session ids and own system
    schemas, TiDB's missing read-only sessions and binary default collation).
    `DriverKind::transactional_ddl` says whether a failed batch of schema changes is
    undone; where it is not, `Session::apply_structure` runs the changes one by one and
    reports which ones were made.
  - SQLite uses `rusqlite` (bundled) on `spawn_blocking`.
  - ClickHouse is spoken to over HTTP (`reqwest`), a request per statement with a session id.
    It has no transactions and no keys that name one row, so `Session::can_edit` is false and
    `DriverKind::is_relational` leaves out the tools that need them.
  - Redis uses `redis` (one multiplexed connection). Keys are items whose `ItemKind`
    is their type; a key's value is browsed as rows, filtered, sorted and paged in memory
    (`query::filter_sort_page`). Grid edits become commands applied in `MULTI`/`EXEC`.
    `commands` parses and quotes redis-cli lines and knows which commands only read.
  - MongoDB uses the official `mongodb` driver. Collections are items; documents are
    rows whose columns are sampled top-level fields with their BSON types, which type
    edited cells. The filter bar becomes a query document. `mongo_shell` parses the
    editor's mongosh subset (`db.c.find(…).sort(…)`, shell helpers, extended JSON),
    prints values back in the same syntax, splits scripts and classifies reads.
  - Engines that do not speak SQL answer `Driver::browse`, `count`, `browse_text` and
    `changes_text` themselves; the defaults return `None` and leave them to `Dialect`.
    They also answer `documents`, `document_save` and `document_delete`, which feed the
    app's JSON view (`document_view.rs`): MongoDB documents and Redis values as
    pretty-printed text, saved back through statements the user sees first.
  - SQL Server uses `tiberius` on one connection behind a mutex. Batches run inside
    `BEGIN TRANSACTION … COMMIT` with `XACT_ABORT` on. Plans come from `SHOWPLAN_TEXT`
    (or `STATISTICS PROFILE` for analyze) through `Driver::explain`, because they are
    session settings rather than an `EXPLAIN` prefix. macOS builds use rustls for TLS
    (SQL Server's self-generated certificates fail Apple's TLS stack even when trusted);
    the other platforms use their native TLS.
- `Session` is an open connection plus its current database, schema and safe mode. It is
  the API both clients use: `browse` (one page, ordered by primary key by default),
  `count`, `execute`, `run_script`, `apply_changes`, `apply_structure`, `import_csv`,
  `search`, `overview`, `all_columns`, `processes` and `kill`, `switch_database`,
  `use_schema`, `reconnect`. `SessionManager` shares open sessions by connection id.
  `use_schema` calls `Driver::use_schema` (PostgreSQL sets `search_path`), and reconnects
  re-run the bootstrap commands and re-apply the schema.
- `sql::Dialect` handles quoting, literals, filter-to-WHERE translation and the SELECT and
  COUNT queries of the data view (`LIMIT … OFFSET`, or `OFFSET … FETCH` on SQL Server).
  `sql::split_for` splits scripts per engine: SQL Server scripts are cut at `GO` lines,
  and `BEGIN … END` blocks and procedure bodies are kept whole. The statement splitter understands quotes, comments
  and `$$` bodies, and it backs "run current statement", automatic LIMIT and read-only
  detection, which safe mode uses.
- `changes` and `alter` are pure SQL generators. Previews show exactly what will run.
- `store` keeps connections, saved queries and history as JSON. Secrets go to the OS
  keychain (`keyring`): the database password, the SSH password and the SSH key
  passphrase.
- `ssh` opens a `russh` session and forwards a local port, through jump servers or a proxy
  command if there are any, and opens it again when it was lost. `RemoteFile` copies a SQLite
  file from the server instead. `ssh_config` reads
  `~/.ssh/config`. It accepts host keys found in
  `~/.ssh/known_hosts`, remembers new keys in Quarry's own `known_hosts`, and refuses a
  key that changed.
- `undo` keeps the rows of each save as they were, in memory, and puts them back in one
  transaction after checking that nobody changed them since.
- `versions` is change history. It writes triggers that keep each row as it was before a
  change, in the database itself, so changes of other programs are kept too. A version after
  a change is the next change's row before, or the row as it is now. A restore checks that
  nobody changed the row since, runs in one transaction and is itself kept.
- `transaction` holds a transaction open while a connection commits by hand, gives every
  save in it a savepoint, and stops running statements.
- `plan` turns each engine's plan into one tree of steps with their share of the work, and
  says what stands out.
- `users` lists users with their rights in one database, and writes the SQL that changes them.
  Its test signs in as the users it makes and tries what they may do.
- `triggers` lists, writes and drops triggers, and renames tables. `newtable` works out a
  table from a file, `address` a connection from a URL, `tabs` keeps open tabs, and `looks` how each table was left.
- `clip`, `choices` and `hint` serve the grid: blocks of cells as text, what a cell can be
  set to, and what a value may mean.
- `origin` finds out which table and row each cell of a query's result comes from, so that it
  can be changed there; when it is not sure, it says why and nothing can be edited. `links`
  reads the foreign keys of a schema at once. `profile` sums up a column.
- `workbench` puts results, tables and files into a SQLite file of Quarry's own. `everywhere`
  runs one reading query on several databases and puts the answers together. `madeup` fills a
  table with made-up rows that keep its keys, unique indexes and plain checks. `sqlfiles` lists
  and writes `.sql` files.
- `testing` makes the "Just for testing" databases with the `docker` command, and a file for
  SQLite. `RECIPES` says how each image is run; ports are published on 127.0.0.1 only. Labels
  tell which Quarry made a container, and `ps` is asked for them before one is stopped or
  removed. A container is renamed when it is filled, so an interrupted one is never taken for
  whole. `testing/data.rs` has the rows, and questions with a query that answers each.
  Its live tests run with `QUARRY_TEST_DOCKER=postgres,mysql`.
- `types` translates column types between engines through a common form. `copy` plans and
  runs a copy of tables, `compare` finds differences in structure and rows, and `dump`
  writes a database as an SQL script. `testcopy` builds on `copy`: it picks some rows and
  every row they point to, and replaces values with stand-ins from a keyed hash.
- `backup` runs the vendor's tools, through a tunnel when the connection has one, or
  `dump`. `Schedule` decides when an automatic backup is due; the app's timer asks it.
- `risk` parses a statement (`sqlparser`) and reads table sizes and open transactions.
  Its tests compare what it says with what real servers do. `doctor` examines a database.
- `chart` turns a result into labels and series, and keeps `dashboards.json`. It draws
  nothing.
- `clone` makes a second table like the first with statements that run on the server.
- `diagram` places a schema's tables and links, without drawing them on the screen, and
  writes the SVG.
- `transfer` writes and reads the locked file of connections (`age`, scrypt passphrase).
- `runtime()` is a shared Tokio runtime for hosts that are not built on Tokio, such as
  GPUI.

## quarry-app

GPUI with `gpui-kit` components: inputs, the SQL editor, the virtual data table, menus
and dialogs. The window chrome is drawn with plain GPUI elements: the capsule title bar,
segmented footers, pill tabs and driver badges.

| File | What it does |
| --- | --- |
| `welcome.rs` | Welcome window and the saved connections |
| `connection_form.rs` | Driver picker and the connection form |
| `workspace.rs` | Workspace window: title bar, workspace strip, tabs, row detail and console |
| `sidebar.rs` | Items, saved queries and history |
| `data_view.rs` + `grid.rs` | Table data with staged edits, and the structure view |
| `document_view.rs` | JSON view of MongoDB collections and Redis keys |
| `query_editor.rs`, `completion.rs` | SQL editor, result tabs and autocomplete |
| `result_edits.rs` | Changing the rows of a query's result |
| `workbench.rs`, `everywhere.rs`, `fill.rs`, `summary.rs` | Their dialogs: the workbench, several databases, made-up rows, a column's summary |
| `row_detail.rs` | Every field of the selected row |
| `picker.rs` | Open Anything and the database switcher |
| `plan_view.rs` | How a query is run, as steps |
| `viewer.rs`, `find_value.rs`, `new_table.rs` | The whole value of a cell, a value in every table, and new tables |
| `processes.rs` | Running server sessions, and which one holds up others |
| `guard.rs` | Safe-mode confirmation |
| `preferences.rs`, `shortcuts.rs` | Preferences and keyboard shortcuts |
| `backup.rs` | Backup and restore |
| `saved_changes.rs` | What was saved, with undo |
| `change_history.rs` | Change history of a table and of a row, and its demo |
| `risk.rs` | The question before a risky change |
| `charts.rs`, `dashboards.rs` | The chart view and its menus, and the Dashboards window |
| `tools/` | The Tools window: a file per page, and `endpoint.rs`, the "which database?" picker |
| `theme.rs`, `theme/` | [Theme registry and per-theme constants](THEMES.md), light and dark palettes, artwork and contrast tests |
| `actions.rs` | Keyboard actions and their default shortcuts |
| `assistant.rs` | AI assistant pane and change approvals |
| `update.rs` | Self-update from GitHub releases |

Database calls run on the core runtime and come back into GPUI through `state::db`:

```rust
cx.spawn_in(window, async move |this, cx| {
    let result = db(async move { session.browse(&req).await }).await;
    this.update_in(cx, |view, window, cx| { /* apply result */ }).ok();
}).detach();
```

Two GPUI rules the code depends on:

- Never update an entity from inside its own update. Work that may run synchronously,
  such as `guard::guarded` with safe mode off, is deferred with `window.defer`.
- Title-bar buttons stop mouse-down propagation (see `widgets::capsule`). Otherwise the
  title bar starts a window drag and the click is lost.

## quarry-ai

- `Toolbox` turns `Session` methods into JSON tools. Every change passes a `WriteGate`:
  `ApprovalGate`, whose requests the app shows as dialogs (`assistant::ask_approval`), or
  `UnattendedGate` (`quarry-mcp` while the app is closed), which refuses them all but on
  the connections named with `--allow-writes`.
- `quarry-mcp` looks for the app before each call, so it moves to the app when that opens
  and back to reading by itself when it closes.
- `bridge` serves the app's `Toolbox` on localhost (port and token in `bridge.json`), so
  `quarry-mcp` started by any MCP client works on the app's open sessions.
- `assistant::Chat` is the agent loop behind the assistant pane. The Anthropic and OpenAI
  backends (`assistant/api.rs`) stream over HTTP and call the toolbox in-process. The
  Claude Code and Codex backends (`assistant/cli.rs`) run the CLI per turn, resuming its
  session, with `quarry-mcp --attach` as its only tools.

The app owns one `Toolbox` and `ApprovalGate` in `AppState`, starts the bridge at launch,
and runs each chat turn on the core runtime, streaming `ChatEvent`s back to the pane.

## Adding a driver

1. Add a `DriverKind` variant (label, badge, default port and user). A database that
   speaks another one's protocol only needs a `base()` engine and the branches where it
   differs. A hosted flavor with nothing to change is a `Preset` instead.
2. Implement `Driver` in `crates/quarry-core/src/driver/<name>.rs` and route it in
   `driver::connect`. A non-SQL engine also implements `browse`, `count` and
   `changes_text`, and returns `false` from `DriverKind::is_sql`.
3. If its SQL differs, adjust `Dialect`: quoting, literals, `LIMIT`, structure SQL.
4. Add a case to `tests/live.rs` gated by an environment variable.
5. Give it a badge color in `theme.rs`. The UI and the AI tools need no other change.
