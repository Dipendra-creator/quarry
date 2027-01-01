# What Quarry can do

Everything in detail. For a first look, see the [README](../README.md).

## Work with your data

<img src="assets/screenshots/data-grid.png" alt="The orders table in Quarry's data grid, with column types in the header, NULLs highlighted, and the selected row's fields in the right-hand pane." width="100%">

- **Data grid** with sorting, paging, a row count, and a filter bar with all 22 operators,
  plus "Any column" and "Raw SQL". A table keeps its order and column widths for next time.
- **Inline editing:** add, duplicate and delete rows, set NULL, and follow foreign keys.
  Changes are staged and colored yellow, green or red until you commit (<kbd>Ctrl</kbd>+<kbd>S</kbd>)
  or discard them, and you can preview their SQL first. A double click on a yes-or-no
  value, an enum or a foreign key offers a list to pick from.
- **Blocks of cells:** drag over cells, or hold <kbd>Shift</kbd>, to select a block. Copy it
  as tab-separated text, CSV, JSON, a Markdown table, `INSERT` or `UPDATE` statements or a
  list for `IN (…)`, paste a block from a spreadsheet, and see the sum, average, least and
  greatest of what is selected.
- **Columns:** pin the ones you compare with, hide the ones you do not need, and ask for a
  summary of one: how many values, how many different ones, the least, the greatest and the
  most common. Right-click a column's header.
- **The whole value** of a cell in a window of its own, with JSON laid out and what it may
  mean: the moment behind a Unix time, the text behind base64, what a token says.
- **Row detail pane** showing every field of the selected row, editable for tables, and
  under it the rows of other tables that point to this one, with a count and a click to see them.
- **Structure:** columns, indexes and foreign keys. Adding, editing and dropping columns and
  indexes are staged as `ALTER` statements. Plus a DDL view. Triggers are in the sidebar,
  under the table they belong to, and tables and views can be renamed there.
- **New tables** from a form, or from a CSV, Excel, OpenDocument or JSON file: Quarry works
  out a type for each column from every value, you change what you like, and it creates the
  table and fills it. Dropping a file on the window does the same.
- **Find a value** (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F</kbd>) looks for a text or number in
  every column of every table.
- **Made-up rows:** fill a table with up to 100,000 of them to try something out. Foreign keys
  point to rows that are there, unique columns stay unique, simple checks are kept, and
  a column that has rows gets values like those. You see what each column gets first.
- **Clone a table** with its indexes and links, with or without its rows, from its menu in
  the sidebar. Triggers and permissions stay behind.
- **Import and export:** export to CSV, Excel, JSON, Markdown or SQL, and import CSV or JSON
  (a list of objects, or an object per line).

## Redis and MongoDB

The two most used non-SQL databases open in a **JSON view**: documents and values as
pretty-printed, colored JSON, edited as JSON. A **Table** toggle shows the same data in
the grid, with its filters and inline editing, when you want rows and columns.

- **MongoDB** (and Atlas, DocumentDB): collections and views in the sidebar. Opening one
  shows its documents as JSON cards, `ObjectId(…)` and `ISODate(…)` included, 20 per page,
  with a filter (`{age: {$gt: 30}}`) and a sort (`{name: 1}`). Edit a document as JSON
  (shell syntax works), add one, or delete one: Quarry writes the `replaceOne`,
  `insertOne` or `deleteOne`, shows it first, and keeps each field's type, so an ObjectId
  stays an ObjectId and a date stays a date. The editor runs mongosh-style calls
  (`db.users.find({age: {$gt: 30}}).sort({name: 1})`, `aggregate`, `updateMany`,
  `createIndex`, `db.runCommand`, `show collections`) with `ObjectId()`, `ISODate()` and
  the other shell helpers. The Structure tab shows the fields sampled from the
  collection, with their types, and the indexes. Paste a `mongodb+srv://` connection
  string into Host to connect to Atlas.
- **Redis** (and Valkey, KeyDB, Dragonfly): the sidebar lists keys by type (strings,
  hashes, lists, sets, sorted sets, streams). Opening a key shows its value as key-value
  JSON (a hash as an object, a list or set as an array, a sorted set as member → score, a
  stream as its entries, a JSON string pretty-printed) with its type, size, encoding and
  time to live. Edit the whole value as JSON: Quarry rewrites the key in one
  `MULTI`/`EXEC` and keeps its time to live. In the Table view, each field, item or member
  is a row, and edits become `HSET`, `LSET`, `ZADD` and the like. The editor runs
  redis-cli style commands, one per line, with results shaped as grids (`HGETALL` as
  fields and values, `INFO` by section), and autocompletes commands and key names.

## Write SQL

<img src="assets/screenshots/ask-ai.png" alt="The SQL editor with a highlighted query, its 64 result rows below, and the Ask AI menu open with Explain, Optimize and Fix." width="100%">

- Syntax highlighting and autocomplete for keywords, tables, columns and `alias.column`. After
  `JOIN` it offers the tables that a foreign key links, with the `ON` written out.
- **Edit the rows of a result.** Where Quarry can tell which row of which table a cell comes
  from, also through joins, a double click changes it, with the same staging and preview as
  in a table. Where it cannot, it says why. <kbd>Ctrl</kbd>+<kbd>F</kbd> finds a text in the result.
- **Run on several databases:** one query that reads, on the databases of a server, the
  schemas of a PostgreSQL database or several connections. The rows come back as one
  result that says where each is from.
- Run the statement under the cursor or the selection (<kbd>Ctrl</kbd>+<kbd>Enter</kbd>), or
  everything (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Enter</kbd>), with an automatic `LIMIT`.
- **Stop** a running query. PostgreSQL, MySQL, MariaDB, SQLite and ClickHouse end the
  statement and keep the connection; elsewhere Quarry opens it again.
- **Commit by hand:** turn it on for a connection, and changes wait in one open transaction
  until you press Commit or Roll back. For PostgreSQL, MySQL, MariaDB, SQL Server and SQLite.
- A result tab per statement, with messages and errors, and what the server says on the way
  (`RAISE NOTICE`, warnings) on PostgreSQL, MySQL and MariaDB. A long script gets a summary
  of all its statements. Export results, or keep one to compare it with the next run.
- **Show plan** (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>X</kbd>): how the server would run a query,
  as steps in plain words with the share of the work each one has, and what stands out, such
  as a whole table read for a few rows. **Run and measure** adds real times. For every SQL
  database here.

  <img src="assets/screenshots/plan.png" alt="How PostgreSQL ran a query, as nine steps from sort to table scan. Most of the time went into reading all of page_views, and a line says that it read 400,000 rows to keep 4,002 and that an index would save most of this." width="100%">

- Write `:name` in a query, and Quarry asks for its value when you run it. What you typed
  last is there the next time.
- **A folder of `.sql` files** in the sidebar, such as one that your team shares with git.
  <kbd>Ctrl</kbd>+<kbd>S</kbd> writes the open file, and asks first if someone else changed it since.
- Beautify and uglify, and save to the Queries list or to a `.sql` file.
- **Ask AI** explains, optimizes or fixes the current query in one click.

## Charts and dashboards

<img src="assets/screenshots/dashboard.png" alt="A Quarry dashboard: revenue by month as a line per category, orders and revenue of the year as numbers, orders by city as bars, and orders by status as a pie." width="100%">

- Every result has a **Chart** tab: columns, bars, lines, areas, a pie or one big number,
  with a series per value of a column if you like. Quarry picks a first chart, and you
  change it from menus.
- A chart always says what it leaves out: rows beyond the limit, small slices put together,
  values that are not numbers. A missing value is a gap in the line, not a zero.
- **Add to dashboard** keeps the query, never its results. Dashboards refresh when you ask,
  or every few minutes while their window is open. Only queries that just read can be on
  one, on connections of their own that are read-only.

## The workbench: join anything with anything

Put a query's result, a table or a CSV, Excel, OpenDocument or JSON file into the
**workbench**, and join them there with SQL: orders from PostgreSQL with customers from MySQL and a
price list from Excel. It is a SQLite database on your computer. The rows are copies, up to
500,000 at a time, and adding the same one again takes its newest rows. Choose **Add to the
workbench…** in an Export menu, or **Open data files…** in the connections window. When a
connection has limits for AI, AI tools do not see the workbench that holds its rows.

<img src="assets/screenshots/workbench.png" alt="The workbench with the tables orders, customers and sales_targets. One query joins all three and shows, for every city, its manager, what was sold and how much of the target that is." width="100%">

## Undo, and a look before you leap

<img src="assets/screenshots/risk.png" alt="Quarry stops a CREATE INDEX: the table of 400,000 rows could not be written until it is done. It offers the same index built CONCURRENTLY." width="100%">

- **Undo saved changes** (<kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Z</kbd>): rows you edited, added
  or deleted in the grid can be put back after they were saved. If someone else changed
  them since, Quarry refuses instead of overwriting. It covers the last 50 saves since you
  connected, on SQL tables with a primary key. SQL statements, imports, structure changes,
  truncates and drops cannot be undone, and the list says so.
- **Risk check:** before an SQL statement or a structure change runs, Quarry looks at how
  many rows it touches, whether it keeps others out of the table and for how long, and who
  is using the table now. Only something risky stops to ask, and often it shows a safer
  way. It knows the rules of PostgreSQL, MySQL, MariaDB, SQL Server and SQLite; for others
  it says that it does not know. **Check what it would do**, in the Run menu, looks without
  running. Turn the check off in Preferences.

## Change history: earlier versions of every row

<img src="assets/screenshots/change-history.png" alt="The demo of change history. On the left, a small shop changes prices as another program. On the right, Quarry lists each change with the old and the new price, and a button puts all rows of one wrong statement back." width="100%">

Turn it on for a table (right-click it, then **Change history…**), and the database keeps
what a row held before each change, **whichever program makes it, even with Quarry closed**.
Then see a row's versions side by side with how it is now, restore one of them, bring a
deleted row back, or put back every row that one wrong `UPDATE` changed. For PostgreSQL and
SQLite.

- **See how it works** opens a demo on a small shop of its own. Your database is not touched.
- **You choose how much is kept:** the last 10, 50 or 100 versions of each row, any other
  number, or all of them. Columns can be left out, such as passwords.
- **Who made it:** on PostgreSQL the database user, the program and its address. Your app's
  own users all look the same to a database, so an app that wants its user in there runs
  `SET quarry.app_user = 'priya'` first. SQLite knows none of this.
- **What it adds:** triggers on the table, and a place of its own in the same database
  (`quarry_history` on PostgreSQL, tables starting with `_quarry_history_` on SQLite). The SQL
  is shown before you turn it on. Turning it off takes the triggers away, and you can delete
  what was kept, for one row too.
- **What it costs:** in our tests, less than a tenth of a millisecond more for one changed row,
  about 2 seconds instead of a quarter of a second for a statement that changes 100,000 rows
  on PostgreSQL, and a few hundred bytes for each version.
- **What it is not:** an audit log for an auditor. Someone who may change the database can
  change its history too. It starts when you turn it on and needs a primary key. Rows emptied
  with `TRUNCATE` or replaced with SQLite's `INSERT OR REPLACE` cannot be brought back. If a
  version cannot be written, PostgreSQL lets the change itself through.

## Tools for whole databases

Open **Tools…** from the connections window or the menu. These work with PostgreSQL, MySQL,
MariaDB, SQL Server and SQLite.

| Tool | What it does | What to know |
| --- | --- | --- |
| **Diagram** | Draws a schema's tables with a line for every foreign key. Click a table to see only its links, and save the drawing as SVG | One schema at a time |
| **Compare databases** | Finds what differs in structure and, if you want, in rows, and writes the SQL that brings the second in line | Quarry never runs that SQL. Statements that can lose data are comments until you turn them on. Triggers, permissions, comments and check constraints are not compared |
| **Copy tables** | Copies tables between any two of the engines, such as MySQL to PostgreSQL, with types, keys, indexes and links | Shows a plan with everything it has to change first. A copy cannot be undone |
| **Move a database** | Copies every table, then compares every row with the original. Views and functions move too between two servers of the same engine | The original stays as it is. Triggers, users and permissions are not moved, and what needs your hand is listed |
| **Safe test copy** | A small copy with made-up names, emails, phone numbers and the like. The same real value gets the same stand-in everywhere, so rows still match | It lists which columns were masked and which were not. This is **not** full anonymity: what stays, and how rows relate, can still point to a person |
| **Database doctor** | Finds missing and doubled indexes, tables full of dead rows, row numbers that run out, transactions left open and the slowest queries, with SQL that solves what can be solved | It only reads. Slow queries need `pg_stat_statements` on PostgreSQL and the performance schema on MariaDB |
| **Users and permissions** | Shows who can sign in and what each may do in a database. Add a user who can read, read and write, or everything, change it, set a new password, or delete them | Not for SQLite. It shows the SQL first. A user who still owns tables on PostgreSQL is not deleted |
| **Automatic backups** | Backs up connections every few hours, days or weeks, and keeps the newest | Only while Quarry is open; a missed one runs when you open it again. The files are not encrypted. The connection's password must be stored |
| **Move connections** | Your connections in one file for another computer, locked with a passphrase ([`age`](https://age-encryption.org)) | You choose whether passwords go in. Without the passphrase the file cannot be opened, by anyone |

<img src="assets/screenshots/diagram.png" alt="A diagram of six tables. Lines with a fork at the many side go from orders to customers, from order_items to orders and products, and from products to categories." width="100%">

## Connect anywhere, safely

<p align="center">
  <img src="assets/screenshots/welcome.png" alt="Quarry's welcome window with buttons for dashboards, tools, backup and restore, and three connections: SQLite tagged development, PostgreSQL tagged production, and MySQL." width="560">
</p>

- **Connections:** saved connections and groups, search, duplicate, delete, a status
  color, an environment tag, SSL modes and bootstrap commands. Paste a connection URL, a
  JDBC address or a line from an `.env` file and the form fills itself. Passwords are kept in
  the OS keychain or asked for each time.
- **Schemas:** switch schema from the bottom of the sidebar (searchable). On PostgreSQL,
  SQL you run then resolves unqualified names in that schema (`search_path`), also after
  a reconnect. SQL Server has no per-session default schema, so there the editor says
  which schema unqualified names use and autocomplete inserts schema-qualified names.
- **Over SSH**, with a password, a key, your SSH agent or a code that the server asks for.
  Names from `~/.ssh/config` work, with their jump servers and proxy commands. Host keys are
  checked, and a tunnel that was cut, by sleep for example, comes back by itself. A SQLite
  file on a server opens as a copy to read, and Reconnect takes a new one.
- **Read only / Full access:** a toggle in the title bar of every connection, which
  starts in **Read only**. Then nothing can change the database: no cell edits, no
  structure edits, no INSERT/UPDATE/DELETE/DDL in the SQL editor, no imports, truncates,
  drops or killed processes, and no changes by the AI assistant or MCP agents. PostgreSQL,
  CockroachDB, YugabyteDB, MySQL/MariaDB and SQLite connections are also put in the
  server's own read-only mode. TiDB, Redis and MongoDB have no such mode, so there
  Quarry's own check refuses every command that is not a read.
  Connections tagged production ask before switching to Full access.
- **Limits for AI:** hide a connection from AI tools altogether, or name private columns
  whose values they never get. [docs/AI.md](AI.md#limits-what-ai-tools-can-see) says
  what this cannot stop.
- **Five safe-mode levels.** Silent sends queries directly. Alert asks
  before sending. Safe requires typing the connection name. The "except read" variants
  skip the prompt for `SELECT`/`SHOW`/`EXPLAIN`. They are about your own queries, and give
  AI tools no rights.
- **Workspace:** several connections in one window, preview tabs, tabs that come back with
  their connection, unsaved SQL included, an Items / Queries / History sidebar, a console log, a database switcher (<kbd>Ctrl</kbd>+<kbd>K</kbd>),
  Open Anything (<kbd>Ctrl</kbd>+<kbd>P</kbd>) and a process list (<kbd>Ctrl</kbd>+<kbd>.</kbd>) that says which session
  holds up the others (PostgreSQL, MySQL, MariaDB and SQL Server).
- **Tab groups** keep related queries and tables together. Right-click or double-click
  a tab (or double-tap on a trackpad) and choose **New group**. On another tab, choose
  **Move to group** and pick the name. Click a group label to rename, ungroup or close
  the group. Groups return with the connection when tab restore is enabled.
- **Tab actions** let you duplicate a tab, close the other tabs, close tabs to either
  side or close them all. Use <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>T</kbd>
  (<kbd>Cmd</kbd>+<kbd>Shift</kbd>+<kbd>T</kbd> on macOS) to reopen the last set
  together. Discarded row edits cannot be recovered by reopening tabs.
- **Themes** include Quarry, Classic and Crayon. Choose **Preferences → General → Theme → Crayon**
  for the website’s paper texture, hand-drawn controls, animated pencil strokes and lettering.
  All three themes support System, Light and Dark. Table and SQL text grows and shrinks with <kbd>Ctrl</kbd>+<kbd>=</kbd> and
  <kbd>Ctrl</kbd>+<kbd>-</kbd>.
- **Backup and restore** with `pg_dump`, `ysql_dump`, `mysqldump`, `psql`, `mysql`, `sqlcmd`,
  `redis-cli --rdb`, `mongodump` and `mongorestore` from your PATH, also over SSH. SQLite
  is built in, and without the tools Quarry writes PostgreSQL, MySQL and MariaDB backups
  as an SQL script itself, as it does for SQL Server and CockroachDB, whose own backups
  land on the server's disk.
