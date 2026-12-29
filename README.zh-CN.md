<div align="center">

<img src="docs/assets/banner.svg" alt="Quarry" width="100%">

<p><a href="README.md">English</a> · <b>简体中文</b></p>

</div>

**Quarry** 是一款免费、开源（MIT）的数据库客户端，支持 Windows、macOS 和 Linux。用 Rust 和
GPUI 编写，是原生应用，不是 Electron。无需注册账号，没有许可证密钥，也没有付费版。

一个应用即可打开 PostgreSQL、MySQL、MariaDB、SQL Server、SQLite、CockroachDB、YugabyteDB、
TiDB、ClickHouse、Redis 和 MongoDB。

- **每个连接默认只读。** 需要写入时由你手动切换为完全访问；标记为生产环境的连接切换前会再次确认。
- **修改先暂存，再提交。** 在表格里的改动会先列出对应的 SQL，由你确认后才提交。遇到会锁表或影响大量行的语句，
  Quarry 会先提醒。
- **AI 可用可不用，权限由你决定。** 可以让某个连接对 AI 工具完全不可见，也可以把自带的 MCP 服务器限制在你指定的连接上。

<img src="docs/assets/demo.webp" alt="67 秒演示：把 PostgreSQL、MySQL 和 Excel 的数据关联查询并画成图表，编辑并撤销一处修改，拦下一个有风险的索引，拒绝 AI 代理请求的修改。" width="100%">

<p align="center"><sub>67 秒了解 Quarry 0.6.0，数据均为虚构。</sub></p>

## 安装

macOS 或 Linux：

```sh
curl -fsSL https://raw.githubusercontent.com/Dipendra-creator/quarry/main/install.sh | sh
```

Windows（PowerShell）：

```powershell
irm https://raw.githubusercontent.com/Dipendra-creator/quarry/main/install.ps1 | iex
```

脚本会下载最新版本，用发布页公布的 SHA-256 校验和核对，并在不需要管理员权限的情况下完成安装。你可以先阅读
[install.sh](install.sh) 和 [install.ps1](install.ps1)，也可以从
[发布页](https://github.com/Dipendra-creator/quarry/releases/latest)自行下载安装包。

> [!NOTE]
> 安装包目前没有 Windows 代码签名，macOS 版本也没有经过 Apple 公证，因此手动下载安装时，系统第一次打开会给出警告。

## 主要功能

- **数据表格：** 筛选、行内编辑、跟随外键跳转、整块复制为 CSV、JSON、Markdown 或 SQL。
- **SQL 编辑器：** 自动补全、一条查询在多个数据库上运行、直接编辑查询结果、用通俗文字解释执行计划。
- **工作台（workbench）：** 用一条 SQL 关联不同来源的数据，例如 PostgreSQL 的结果、MySQL 的表和一个 Excel 或 CSV 文件，
  全部在本机完成。
- **撤销与风险检查：** 保存后的行修改可以撤销；语句执行前可以看到会影响多少行、是否锁表。
- **修改历史（PostgreSQL 和 SQLite）：** 保留每一行的旧版本，无论是哪个程序改的。
- **整库工具：** 关系图、结构对比、跨引擎复制表、脱敏测试副本、数据库体检、用户与权限、自动备份。
- **图表和仪表盘：** 任何查询结果都可以画成图。
- **Redis 和 MongoDB：** 以易读的 JSON 或表格方式查看和编辑。

完整说明（英文）见 [docs/FEATURES.md](docs/FEATURES.md)，AI 相关的限制见 [docs/AI.md](docs/AI.md)。

<img src="docs/assets/screenshots/workbench.png" alt="在工作台中用一条查询关联 orders、customers 和 sales_targets 三张表。" width="100%">

## 目前还没有的

- 应用界面目前只有英文。
- 暂不支持 Oracle、DuckDB、达梦等数据库，见[路线图](README.md#roadmap)。
- ClickHouse 的行在表格中只能查看，不能直接编辑。

## 反馈

Quarry 还很新，正在寻找第一批长期使用者。用过之后，欢迎[告诉我们感受](https://github.com/Dipendra-creator/quarry/issues/new?template=first-try.yml)，
不好用的地方也请直说。可以用中文写。

<sub>本页由 AI 协助从英文翻译，如有不通顺或错误之处，欢迎指正。以[英文版](README.md)为准。</sub>
