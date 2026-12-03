# Agent 使用说明

`cam` 有两条入口，按**谁在调用**选：

| 角色 | 怎么用 | 原因 |
| --- | --- | --- |
| **主 Agent**（Cursor / Claude Code / Codex / Windsurf / Copilot 会话） | MCP 工具 `cam_*` | 宿主会注入工具，结果是结构化 JSON |
| **Subagent**（Task / explore / 后台 / 被委派的 CLI agent） | 在项目目录跑 `cam --json …` | 大多数宿主**不会**把 MCP 挂到 subagent |

先接线： [docs/mcp.zh.md](mcp.zh.md)（English: [docs/mcp.md](mcp.md)）。

---

## 共用流程

两条入口顺序一样：

1. **先 recall。** 默认会把命中的旧修订扩展到最新版，并隐藏已被取代的旧版。命中且 `latest`、不是 `needs_update` 才直接复用；只有查询历史或版本对比时才传 `include_superseded` / `--include-superseded`。
2. **读代码前先确保已建图。** 若 `ls` / `read` / `ref` 提示未建图，对该项目跑一次 `cam_index` / `cam index`。首次调用会索引全部文件，之后只做增量更新（`force` / `--force` 才全量重建）。
3. **未命中 / stale / needs_update**，走代码图：`ls` → `read`（符号路径）→ `ref`。
4. **确认后写入。** 一条记忆只存一个事实、一项用户习惯或偏好、一个常用流程，或一个问题的解决路径（现象、原因、改法、如何验证）。用户明确表达偏好或反复采用某种做法时，记下做法和适用场景。常用流程的触发条件和有序步骤放在同一条里。两段内容能分别被问到，或者会分别过时，就分成两条。同一任务得到的多条放进一次 `cam_add` 的 `memories`，用 `#0`、`#1` 在 `links` 里互指（召回会从直接命中扩展一跳 links 作为补充上下文）。CLI 的 `cam add` 一次写一条，用 `--link` 连接。`parent` 只表示结构层级；新记忆取代旧修订时使用 `supersedes`。

虚拟路径：`src/main.rs` 是文件；`src/main.rs/main` 是该文件里的符号。

项目根：`--project` / 工具参数 `path` / 环境变量 `CAM_PROJECT` / 向上找 `.cam` 或 `.git`。

---

## 主 Agent（MCP）

宿主加载 `cam` MCP 之后，**直接调工具**。不要再开 shell 跑 `cam`，除非工具不存在或调用失败。

| 工具 | 何时用 |
| --- | --- |
| `cam_recall` | 探索前先查。把问题翻译成一句英语。 |
| `cam_ls` | 列目录、文件，或文件里的符号 |
| `cam_read` | 文件大纲，或符号源码。优先 `src/foo.rs/bar`，少用 `full=true` |
| `cam_ref` | 一跳 callers（`dir=in`）或 callees（`dir=out`）。返回 `status: ambiguous` 时，用候选 `id` 重查，或加 `file` / `kind` / `scope` |
| `cam_find` | 按名字子串找符号（不区分大小写）。完全同名在前，其次前缀；每条带虚拟 `path` 和 `id`，可交给 cam_read / cam_ref |
| `cam_grep` | 在已索引源码中按字面量搜索，返回文件、行号、上下文；若命中位于符号中，还会返回符号虚拟路径和 ID |
| `cam_add` | 写入一个事实、一项用户习惯或偏好、一个常用流程，或一个问题的解决路径。`summary` 用英语。一次调用可以用 `memories`，并用 `#0`、`#1` 互指。`links` 连接相关记忆，`parent` 表示结构层级，`supersedes` 替代旧修订 |
| `cam_mem_tree` / `cam_mem_show` | 浏览解法树 |
| `cam_index` | 每个仓库做一次（或代码大挪移之后）。`.cam/` 会在首次调用时自动创建。 |

工具返回 JSON 文本。`cam_recall` 在成功命中（`needs_update = false`）时会刷新保留率。默认每条都带完整正文。设 `snippets` / `--snippets` 后，第一条以外的长正文只带片段并标 `body_truncated: true`；要依赖细节前先 `cam_mem_show`。图为空时 `cam_ls` / `cam_find` / `cam_grep` / `cam_read` / `cam_ref` 会以 `not_indexed` 失败；先 `cam_index` 一次再重试。

### 贴进主 Agent 的规则 / AGENTS.md

```text
本仓库使用 cam（代码图 + 解法记忆）。

主 Agent：调用 MCP 工具 cam_recall / cam_find / cam_grep / cam_ls / cam_read / cam_ref / cam_add / cam_mem_tree / cam_mem_show。MCP 可用时不要跑 cam CLI。

流程：先把问题翻译成英语，再 cam_recall。读代码前若 cam_ls / cam_read / cam_ref 提示未建图，对该项目 cam_index 一次。未命中或 needs_update 时，用 cam_find 搜名字、cam_grep 搜源码正文，或用 cam_ls 定位，再 cam_read（符号路径）→ cam_ref 走代码图。用 cam_add 写入已确认的信息，一条记忆只存一个事实、一项用户习惯或偏好、一个常用流程，或一个问题的解决路径（summary 用英语，正文支持非拉丁字符）。同一任务得到的多条放进 memories，用 #0、#1 在 links 里互指。parent 表示结构层级，supersedes 表示替代旧修订。

Subagent 通常没有 MCP。委派时让它们在项目目录执行 `cam --json`（见 docs/agents.zh.md）。
```

---

## Subagent（CLI）

Task / explore / `claude -p` / Codex exec / Copilot CLI 脚本里的 subagent **通常看不到 MCP**，必须调二进制。

优先 `--json`。工作目录可能不是仓库时，一律带 `--project`。

```bash
cam --json --project <project> recall "how does hybrid recall fuse BM25 and vectors"
cam --json --project <project> ls src/
cam --json --project <project> read src/memory/recall/fuse.rs/fuse_rrf
cam --json --project <project> ref fuse_rrf --dir in
cam --json --project <project> add --summary "..." --file notes.md
cam --json --project <project> add --summary "..." --link <related-id> --file notes.md
cam --json --project <project> add --summary "..." --supersedes <old-id> --file notes.md
# 或：printf '%s' "$BODY" | cam --json --project <project> add --summary "..."
cam --json --project <project> mem tree
cam --json --project <project> mem show <id>
```

不加 `--json` 时是给人看的短文本，不适合程序解析。

### 贴进 subagent 提示词

```text
你没有 cam 的 MCP 工具。请在项目目录用 cam CLI。

cam --json --project <PROJECT> recall "<一句话>"
cam --json --project <PROJECT> ls [virt_path]
cam --json --project <PROJECT> read <virt_path> [--full]
cam --json --project <PROJECT> ref <symbol> --dir in|out
cam --json --project <PROJECT> add --summary "<单条事实摘要>" [--link <id>] --file <path>
cam --json --project <PROJECT> mem tree
cam --json --project <PROJECT> mem show <id>

先把问题翻译成英语再 recall。读代码前若提示未建图，先 `cam index` 一次。未命中再 ls → read 符号路径 → ref。每条记忆只存一个事实、一项用户习惯或偏好、一个常用流程，或一个问题的解决路径，用英语写 summary（正文支持非拉丁字符）后 add，相关记忆用 `--link` 连接。虚拟路径：文件是 src/main.rs，符号是 src/main.rs/main。
```

### 对照表

| MCP（主 Agent） | CLI（Subagent） |
| --- | --- |
| `cam_index` | `cam index` |
| `cam_ls` | `cam ls [virt_path]` |
| `cam_read` | `cam read <virt_path> [--full]` |
| `cam_ref` | `cam ref <symbol> --dir in\|out [--file SUBSTR] [--kind KIND] [--scope DIR]` |
| `cam_find` | `cam find <query> [--kind KIND] [--file SUBSTR] [--scope DIR] [--limit N]` |
| `cam_grep` | `cam grep <query> [--scope DIR] [--limit N]` |
| `cam_recall` | `cam recall "<query>" [--limit N] [--no-expand] [--include-superseded] [--snippets]` |
| `cam_add` | `cam add --summary "..." [--parent ID] [--supersedes ID] [--link ID]... [--body TEXT \| --file PATH]` |
| `cam_mem_tree` | `cam mem tree` |
| `cam_mem_show` | `cam mem show <id>` |

仅 CLI（无 MCP 工具）：`cam sync`、`cam watch`、`cam status`、`cam config get|set stale_days N|set embedding_model <model>`。

`cam mcp` 会为它自己的项目启动增量监听，并持有 `.cam/incremental.lock`。子项目如果已经有自己的 MCP，父项目不再更新它；否则父项目把增量写进该子项目的 `.cam/cam.db`。`cam watch` 使用同一把锁，锁被占用时会等待。`cam index` / `cam sync` 也使用这把锁，发现已有 watcher 持有时会直接报错退出（先停掉那个 watcher，或改用它的 `cam_index` 工具）。增量同步只重新解析变更文件，并只为变更文件以及引用了相关定义的文件重建边。

`--json` 下失败会在 stdout 输出 `{"error":{"code":…,"message":…}}` 并返回非零退出码；`--pretty` 输出缩进 JSON。

---

## 主 Agent 委派时

主 Agent 要把 **CLI 速查、项目路径、以及当前 recall 未命中的信息** 一并交给 subagent。不要假设 subagent 能调 `cam_*` 工具。

---

## Agent Skill

支持 skill 的宿主（opencode、Claude Code）可以直接装 cam 自带的 skill，让 Agent 知道何时用 cam：[`.opencode/skill/cam/SKILL.md`](../.opencode/skill/cam/SKILL.md)。在仓库内工作时 opencode 会自动加载。

装到全局后所有项目都能用：

```bash
# opencode
mkdir -p ~/.config/opencode/skill/cam && cp .opencode/skill/cam/SKILL.md ~/.config/opencode/skill/cam/
# Claude Code
mkdir -p ~/.claude/skills/cam && cp .opencode/skill/cam/SKILL.md ~/.claude/skills/cam/
```

装完重启宿主。
