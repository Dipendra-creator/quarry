Native database client, SQL editor and AI assistant for PostgreSQL, MySQL, MariaDB, Microsoft SQL Server, SQLite, CockroachDB, YugabyteDB, TiDB, ClickHouse, Redis and MongoDB. MIT licensed.

## What's new in 0.9.1

**Group related queries and tables in any theme.** Right-click or double-click a workspace tab, or double-tap it on a trackpad. Choose **New group** on the first tab, then **Move to group** on another. Groups return with the connection when tab restore is enabled.

- Click a group name to open a new tab in it, rename it, ungroup its tabs, close the whole group or close everything outside it.
- Duplicate a tab, close the tabs on either side, or choose **Close other tabs** to keep just the tab you clicked. Closing a background tab keeps the current tab selected.
- Reopen the last set of closed tabs together with **Ctrl+Shift+T** (**⌘⇧T** on Mac). After closing everything, you can also click **Reopen closed tabs**.
- Quarry asks once before closing tabs with unsaved SQL file edits, uncommitted row changes or running queries. Reopening tabs cannot recover discarded row changes.

## What's new in 0.9.0

**Crayon brings the drawings from the Quarry website into the desktop app.** Choose **Preferences → General → Theme → Crayon** for textured paper, pencil outlines, hand lettering and animated strokes.

- Use Crayon in light or dark mode, or let it follow your system. The animations respect Reduce Motion.
- Switch themes with a query open or edits pending in the grid. Quarry remembers your choice the next time you open it.
- Your current theme stays selected when you update. You can switch back to Quarry or Classic at any time.

For contributors, each theme now has its own settings file. The [theme guide](https://github.com/Dipendra-creator/quarry/blob/v0.9.0/docs/THEMES.md) explains how to add one.

## What's new in 0.8.1

**A teal app icon,** in the same colour as the app itself. Nothing else in the app has changed since 0.8.0.

## What's new in 0.8.0

**Just for testing.** With Docker on your computer, Quarry can make a small database for you to try it with, so you need not point a new program at your own data. The first start offers it. Later, it is under Create connection.

- Pick PostgreSQL, MySQL, MariaDB, SQL Server, ClickHouse, CockroachDB, YugabyteDB, TiDB, Redis or MongoDB. SQLite is there too, and needs no Docker.
- It holds a made-up shop: customers, products and orders that belong together. It opens with queries to run and questions to ask the AI assistant.
- It works on your computer only, on `127.0.0.1`. User name and password are both `root`.
- When its usual port is taken, Quarry finds a free one and asks before it uses that.
- You see how big a download is before it starts, and can stop it half-way. SQL Server starts only after you accept Microsoft's license terms.
- Stop or remove the database in the same window. Quarry only touches the containers it made.

Checked by running each of them with Docker on Linux.

## What's new in 0.7.1

**Typing in tables, fixed.** Four mistakes could cut off or lose what you typed, and two more could change data you did not mean to change. **Please update if you edit rows in Quarry.**

- A space is typed into the cell. Before, it cut the text off and opened the value window, which still showed the old value.
- The row pane at the right keeps every edit as you type it. Before, a click on another row dropped it.
- Enter in the row pane ends the edit. Before, it added a line break that was hard to see. Shift+Enter adds one now, and Tab goes to the next field.
- Double-clicking a value with line breaks opens it in the value window. Before, Enter joined its lines.
- After you sort a query's result, an edit in the row pane can no longer land in another row.
- Discard also takes the text out of the row pane.

## What's new in 0.7.0

**Change history, for PostgreSQL and SQLite.** Turn it on for a table, and the database keeps what every row held before each change, whichever program makes it, even with Quarry closed. Right-click a table and choose Change history. The other databases do not have it yet.

- **See** every change of a table, or the versions of one row beside how it is now. PostgreSQL also says which database user and program made it.
- **Put back** one version, a deleted row, or all rows that one wrong statement changed. What was there becomes a version too, so a restore can be taken back.
- **You choose** how many versions of each row are kept: 10, 50, 100, any other number, or all. Columns can be left out.
- **See how it works** opens a demo on a small shop of its own, without touching your database.

Good to know before you turn it on:

- It adds triggers to that table and keeps the old versions in the same database. The SQL is shown first, and Delete history takes all of it out again.
- Writing gets slower. In our tests one changed row took less than a tenth of a millisecond more. A statement on 100,000 rows took about 2 seconds instead of a quarter of a second on PostgreSQL, and about half a second instead of a twentieth on SQLite.
- **Rows emptied with TRUNCATE cannot be brought back**, nor rows replaced with SQLite's INSERT OR REPLACE. History starts when you turn it on, and the table needs a primary key.
- It is not an audit log for an auditor: who may change the database can change its history too.
- AI tools cannot read the history on a connection that has private columns.

## What's new in 0.6.1

**AI tools can only read while Quarry is closed.** Until now, `quarry-mcp` changed data without asking when the app was closed and the connection's safe mode was the default, Silent. Now it refuses every change then, whatever the safe mode, and the agent is told to ask you to open Quarry. Once it is open and the connection has Full access, the same agent can try again, and Quarry asks you. **Please update if you use Quarry's MCP server.**

- **Scripts that write while Quarry is closed need a new option:** name the connection with `quarry-mcp --allow-writes "Test shop"`. Changes on it then run without asking. [More about it](https://github.com/Dipendra-creator/quarry/blob/main/docs/AI.md#write-policy).
- Read-only mode could be got around by AI tools: with a second statement inside a filter or a query to explain, and on PostgreSQL by switching its read-only setting off. Both are closed.
- AI tools can save new connections, but no longer change saved ones, their safe mode included.
- `quarry-mcp` stops at an option it does not know, and has `--help`.
- Checked by running it on SQLite, PostgreSQL and MariaDB. It was not run on SQL Server or on MySQL itself, which shares its driver with MariaDB.

**Also fixed:**

- After you undo a saved change, open query results show the rows as they are again, without running the query a second time. The same after you roll back a transaction.
- On Linux with X11 and a screen scaled above 100%, a file can be dropped anywhere on the window. Before, only the top left part took it.

## What's new in 0.6.0

**The workbench.** Put query results, tables and CSV, Excel, OpenDocument or JSON files side by side and join them with SQL, whatever database each came from. It is a SQLite database on your computer. Choose Add to the workbench in an Export menu, or Open data files in the connections window.

**Edit the rows of a query's result.** Double-click a cell, also in a join. Quarry works out which row of which table it is, stages the change and shows the SQL first, as in a table. Where it cannot be sure, it says why and changes nothing.

**One query on several databases.** Run on Several Databases, in the Run menu, asks the databases of a server, the schemas of a PostgreSQL database or several connections, and shows one result that says where each row is from. Only queries that read.

**A folder of SQL files** in the Queries list, such as one your team shares with git. Ctrl+S writes the open file, and asks first if someone else changed it since.

**Made-up rows.** Fill a table to try something out. Foreign keys, unique columns and simple checks are kept.

**Joins written for you.** After JOIN, autocomplete offers the tables that a foreign key links, with the ON part.

**Rows that point here.** Beside a row, see how many rows of other tables belong to it, and open them.

**Who holds up whom.** The process list says which session others wait for. PostgreSQL, MySQL, MariaDB and SQL Server.

**Columns.** Right-click a header to pin or hide a column, or to see a summary of its values.

**Also new:** find a text in a result (Ctrl+F), keep a result to compare it with the next run, refresh a materialized view from the sidebar, and look for a Redis key among all keys on the server, beyond the first 10,000.

## What's new in 0.5.0

**ClickHouse.** Connect to ClickHouse or ClickHouse Cloud, browse, query, chart, see plans, import files and make tables from them. Rows are read-only in the grid, because ClickHouse is not made for changing single rows.

**Stop a query.** A running query has a Stop button. PostgreSQL, MySQL, MariaDB, SQLite and ClickHouse end the statement and keep the connection; elsewhere Quarry opens the connection again.

**Commit by hand.** Turn it on for a connection, and what you change waits in one open transaction until you press Commit or Roll back. For PostgreSQL, MySQL, MariaDB, SQL Server and SQLite.

**See how a query is run.** Show Plan (Ctrl+Shift+X) lists the steps in plain words, with the share of the work each one has and what stands out. Run and Measure adds real times.

**Things stay as you left them.** Open a connection and the tabs you had are there, unsaved SQL included. Ctrl+Shift+T opens a closed tab again. Tables remember their order and column widths.

**Work with blocks of cells.** Select cells across rows and columns, copy them as CSV, JSON, Markdown, INSERT or UPDATE statements and more, paste a block from a spreadsheet, and see the sum and average of what is selected.

**Look at a whole value** in a window of its own, with what it may mean: a date behind a number, text behind base64, what a token says. Pick yes or no, enum labels and foreign keys from a list.

**New tables from a form or a file.** CSV, Excel, OpenDocument and JSON files become tables, with a type worked out for each column. Drop a file on the window to start. Results can be exported to Excel and Markdown.

**Find a value** in every table (Ctrl+Shift+F).

**Users and permissions**, in Tools: see who can sign in to PostgreSQL, MySQL, MariaDB and SQL Server and what they may do in a database, add someone who can only read, change it, or delete them. The SQL is shown first.

**SSH as in your terminal.** Names from ~/.ssh/config, jump servers, proxy commands, your SSH agent and codes that the server asks for. A tunnel comes back after your computer slept. SQLite files on a server open as a copy to read.

**Paste a connection URL** and the form fills itself. JDBC addresses and lines from .env files work too.

**Also new:** triggers in the sidebar, renaming tables and views, messages from the server beside results, a summary for scripts with many statements, and a text size for tables and SQL (Ctrl+= and Ctrl+-).

## What's new in 0.4.0

**Charts and dashboards.** Every result has a Chart tab with columns, bars, lines, areas, a pie or one big number. Add charts to a dashboard that reads its queries again when you ask, or every few minutes.

**Undo for saved changes.** Ctrl+Alt+Z lists what this connection saved. Rows that you edited, added or deleted in the grid can be put back, unless someone changed them since. SQL statements, imports and structure changes cannot be undone, and the list says so.

**A risk check before a change.** Quarry looks at how many rows a statement touches and whether it would keep others out of the table, and asks before something risky, often with a safer way. Turn it off in Preferences. When an AI asks to change something, the same warnings show beside its statement.

**Tools for whole databases**, for PostgreSQL, MySQL, MariaDB, SQL Server and SQLite: compare two databases and get the SQL that brings one in line (Quarry never runs it), copy tables between engines, move a whole database and compare every row afterwards, make a safe test copy with made-up names, emails and phones, and examine a database with the doctor.

**A diagram of your tables**, with a line for every foreign key, to look at or save as SVG.

**Values in queries.** Write :name in a query and Quarry asks for its value when you run it.

**Clone a table** from its menu, with or without its rows.

**Import JSON** into a table, beside CSV: a list of objects, or an object per line.

**Automatic backups** every few hours, days or weeks while Quarry is open. Backups now also work over SSH, for SQL Server and CockroachDB, and without the database's own tools for PostgreSQL, MySQL and MariaDB: Quarry then writes an SQL script itself.

**Move connections** to another computer in one file, locked with a passphrase. You choose whether passwords go in.

**Limits for AI.** Hide a connection from AI tools, or name private columns whose values they never get. docs/AI.md lists what this cannot stop.

**New look.** A new default theme, Quarry, and a second one, Classic, each light and dark, or following your system. Choose in Preferences.

**Fixes**

- A second connection opens beside the first in the same window, as it was meant to, instead of in a window of its own.
- Windows have titles, so they can be told apart in the taskbar and window switcher.
- Main buttons use the theme's color, and gray text is easier to read.
- Sorting a table by a column goes up, down and back to its own order. Before, it only ever went from Z to A. Query results can be sorted too.
- Sorting, paging, filtering or reloading a table asks first when it has edits that you did not save. Before, they were dropped without a word. Column widths outlast a reload.
- Ctrl+W closes the tab, not the window, and shortcuts work after the last tab is closed.
- Scripts are read the way each server reads them, so a second statement hidden behind an odd quote or comment can no longer pass as one that only reads.
- Quarry starts when one of its settings files is damaged. It puts the file aside and says so.

## What's new in 0.3.0

**Redis.** Connect to Redis, Valkey, KeyDB or Dragonfly. The sidebar lists keys by type (strings, hashes, lists, sets, sorted sets, streams), and opening a key shows its value as key-value JSON (a hash as an object, a list as an array, a sorted set as member → score, a stream as its entries) with its type, size and time to live. Edit the value as JSON and Quarry rewrites the key in one `MULTI`/`EXEC`, keeping its time to live. A Table toggle shows each field or member as a row, editable like a table. The editor runs redis-cli style commands with autocomplete for commands and key names, and shows results as grids (`HGETALL` as fields and values, `INFO` by section). Back up with `redis-cli --rdb`.

**MongoDB.** Connect to MongoDB or Atlas (paste a `mongodb+srv://` string into Host). Collections and views are in the sidebar, and documents open as pretty-printed, colored JSON, 20 per page, with a filter and a sort. Edit, add and delete documents as JSON; Quarry shows the `replaceOne`, `insertOne` or `deleteOne` first, and keeps each field's type (an ObjectId stays an ObjectId, a date a date). A Table toggle shows documents as rows with typed columns. The editor runs mongosh-style calls: `find` with `sort`, `limit` and `skip`, `aggregate`, `countDocuments`, `distinct`, `insertMany`, `updateMany`, `createIndex`, `db.runCommand`, `show collections`, with `ObjectId()`, `ISODate()` and the other shell helpers. Back up and restore with `mongodump` and `mongorestore`.

**CockroachDB, YugabyteDB and TiDB.** Each has its own connection type with the right port, user and database, and everything works: browsing, editing, structure changes, processes, backups. Where a server keeps the schema changes that ran before an error (CockroachDB, YugabyteDB, MySQL, MariaDB, TiDB), Quarry now applies structure edits one at a time and tells you which ones were made, instead of implying they were all undone.

**Cloud services.** Create connection has tiles for Supabase, Neon, TimescaleDB, Amazon RDS / Aurora and PlanetScale, with their ports, users, databases and SSL settings filled in.

The AI assistant and MCP agents work on all of these, in each database's own language.

**Fixes**

- Restoring a SQLite database from a `.sql` script works again (it was refused as a write in read-only mode).
- On TiDB, "case insensitive" filters and search ignore case, as they do elsewhere.

## What's new in 0.2.4

**Keyboard shortcuts guide, and your own shortcuts.** Press **F1** (or Ctrl+Alt+K, ⌥⌘K on a Mac) anywhere in Quarry to see every keyboard shortcut, grouped and searchable. It also opens from the keyboard icon in the connections window, the workspace menu, Preferences → General, and Help → Keyboard Shortcuts on macOS.

Every shortcut can be changed there: click a key and press the new one, click **+** to add another key, or **×** to remove one. If the key already belongs to another command in the same place, it moves to the one you are editing, and Quarry tells you. Changes apply at once, and tooltips, menus and hints show your keys. They are saved in `keymap.json` in Quarry's settings folder; **Reset all** brings back the defaults.

## What's new in 0.2.3

**Fixes a crash when switching a connection to Full access.** In 0.2.2, clicking **Full access** in the title bar closed Quarry (connections tagged production, which ask first, were not affected). Switching between Read only and Full access now works both ways.

## What's new in 0.2.2

**Read only / Full access toggle.** Every connection now has a toggle in the title bar, and **starts in Read only**. In read-only mode nothing can change the database: the data grid and structure view cannot be edited, the SQL editor refuses statements that are not reads (UPDATE, DELETE, DROP, CREATE, …), sidebar Import / Truncate / Delete are hidden, processes cannot be killed, and the AI assistant and MCP agents are refused too. On PostgreSQL, MySQL, MariaDB and SQLite the connection itself is also switched to read-only, so even a write hidden inside a function call is refused by the database. Switch to **Full access** to make changes; connections tagged *production* ask first.

**Fixes**

- Keyboard shortcuts work in the connections window as soon as it opens, without clicking it first.
- Running a query with Ctrl+Enter closes the autocomplete list.

## What's new in 0.2.1

**The Claude Code and Codex assistants work when Quarry is opened from the Dock or Finder.** Apps opened that way on macOS (and from Linux desktop launchers) only get the system's basic PATH, so Quarry could not find a `claude` or `codex` installed with npm, Homebrew or their installers, and the assistant would not connect. Quarry now looks up programs on your login shell's PATH and in the usual install folders, the way your terminal does. The same fix lets backup and restore find `pg_dump`, `mysqldump` and `sqlcmd` from Homebrew.

If you have 0.2.0, click **Update to 0.2.1** in the title bar, or use Check for Updates.

## What's new in 0.2.0

**Microsoft SQL Server.** SQL Server (2012 and later) and Azure SQL are now in Create connection. Browse schemas, tables, views, procedures, functions and sequences; edit rows and structure; run scripts with `GO` batches; see query plans; and use the AI assistant and MCP tools, like the other databases.

**Schema switching that works.** Pick a schema from the bottom of the sidebar (now searchable). On PostgreSQL, SQL you run then resolves unqualified names in that schema, and it stays that way after a reconnect. Before, only the sidebar changed and queries kept using `public`.

**Automatic updates.** Quarry now checks this page for new versions at launch and shows an **Update** button when one is available. It downloads the right package for your system, verifies it against `SHA256SUMS.txt`, installs it and restarts. Turn the check off in Preferences → General. Earlier versions cannot update themselves, so install 0.2.0 by hand once.

**Interface fixes**

- The row detail pane shows long values, line breaks and JSON in full, and can be dragged wider.
- On macOS, the window buttons no longer cover the toolbar, keyboard shortcuts work with ⌘ (and ⌘Q quits), monospace text uses a real monospace font, and there is a menu bar.
- The Structure tab sizes its tables to their contents instead of fixed boxes.
- Pressing Enter in the database, schema and Open Anything lists picks the highlighted entry.
- The driver search finds SQL Server as "mssql" or "microsoft", and Create always opens the driver you see.

## Downloads

| Platform | Architectures | Downloads |
| --- | --- | --- |
| Windows | x64, ARM64 | Installer EXE and portable ZIP |
| macOS | Intel x64, Apple silicon ARM64 | DMG and ZIP containing Quarry.app |
| Linux | x64, ARM64 | Debian package and portable tar.gz |

SHA256SUMS.txt covers all 12 downloads.

**Installing**

- Windows x64: Windows 10 1809 or later; Windows ARM64: Windows 11. Run the matching installer.
- macOS: macOS 12 or later. Open the DMG and drag Quarry to Applications. The app is **ad hoc signed, not Apple notarized**. If macOS blocks a trusted download, use System Settings → Privacy & Security → Open Anyway.
- Linux: built on Ubuntu 22.04 (glibc 2.35 baseline). Install the matching DEB with apt, or extract the tarball on a compatible system with the required graphics libraries. See the README for dependencies.

The MCP server is included in every package. On macOS it is inside Quarry.app/Contents/MacOS; the app's Preferences shows the exact registration command. AI backends use your CLI login or API credentials; provider charges may apply. Restoring a server backup needs the database's own tools on PATH, and so do backups of Redis and MongoDB.
