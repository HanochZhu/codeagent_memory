# Agent usage

`cam` has two entry points. Use the one that matches **who is calling**.

| Who | How | Why |
| --- | --- | --- |
| **Main agent** (Cursor / Claude Code / Codex / Windsurf / Copilot session) | MCP tools `cam_*` | Host injects tools; no extra process, structured JSON |
| **Subagent** (Task / explore / background / delegated CLI agent) | `cam --json …` in the project directory | Most hosts do **not** attach MCP to subagents |

Wire MCP first: [docs/mcp.md](mcp.md) (中文: [docs/mcp.zh.md](mcp.zh.md)).

---

## Shared workflow

Same order for both entry points:

1. **Recall first.** By default recall expands a matched revision to its latest replacement and hides the superseded revision. Reuse a hit that is `latest` and not `needs_update`; set `include_superseded` / `--include-superseded` only for history or comparison.
2. **Make sure the graph is indexed** before reading code. If `ls` / `read` / `ref` report the graph is not indexed, run `cam_index` / `cam index` once for that project. The first call indexes every file; later calls apply only changes (`force` / `--force` rebuilds everything).
3. **On miss / stale / needs_update**, walk the code graph: `ls` → `read` (symbol path) → `ref`.
4. **Write back** when you learn something reusable. Each memory is one fact, one established user habit or preference, one recurring workflow, or the solution path for one problem (symptom, cause, change, and how to verify). For habits, capture what the user states or repeatedly does and when it applies. For a workflow, keep its trigger and ordered steps together. If two pieces can be asked about separately, or can become outdated separately, store them separately. Several memories from the same task go in one `cam_add` as `memories`, using `#0`, `#1`, ... in `links` (recall appends one-hop linked memories as supplemental context). On the CLI, `cam add` stores one memory per invocation and `--link` connects it. Use `parent` only for structural hierarchy; use `supersedes` when the new memory replaces an older revision.

Virtual paths: `src/main.rs` is a file; `src/main.rs/main` is a symbol.

Project root: `--project` / tool argument `path` / env `CAM_PROJECT` / walk up for `.cam` or `.git`.

---

## Main agent (MCP)

After the host loads the `cam` MCP server, call tools. Do **not** shell out to `cam` unless a tool is missing or fails.

| Tool | When |
| --- | --- |
| `cam_recall` | Before exploring. Translate the question to English and use one sentence. |
| `cam_ls` | List a directory, file, or the symbols in a file. |
| `cam_read` | File outline, or a symbol body. Prefer `src/foo.rs/bar` over `full=true`. |
| `cam_ref` | One-hop callers (`dir=in`) or callees (`dir=out`). On `status: ambiguous`, re-call with a candidate `id` or add `file` / `kind` / `scope`. |
| `cam_find` | Symbols whose name contains `query` (case-insensitive). Exact names first, then prefixes. Each hit has a virtual `path` and `id` for cam_read / cam_ref. |
| `cam_grep` | Literal text in indexed source files; returns file, line, context, and the containing symbol path / id when available. |
| `cam_add` | Persist one fact, user habit or preference, recurring workflow, or problem solution path per memory. English `summary`. One call may pass `memories` and refer to other items with `#0`, `#1`, .... `links` connects related memories, `parent` sets hierarchy, `supersedes` replaces a revision. |
| `cam_mem_tree` / `cam_mem_show` | Browse the solution tree. |
| `cam_index` | Once per repo (or after large code moves). `.cam/` is created automatically. |

Tool results are JSON text. `cam_recall` refreshes retention on a successful hit (`needs_update = false`). Hits carry full bodies by default. With `snippets` / `--snippets`, long bodies below the top hit come back clipped with `body_truncated: true`; `cam_mem_show` one before relying on its details. `cam_ls` / `cam_find` / `cam_grep` / `cam_read` / `cam_ref` fail with `not_indexed` when the graph is empty; call `cam_index` once, then retry.

### Paste this into the main agent's rules / AGENTS.md

```text
This repo uses cam (code graph + solution memory).

Main agent: call MCP tools cam_recall / cam_find / cam_grep / cam_ls / cam_read / cam_ref / cam_add / cam_mem_tree / cam_mem_show. Do not run the cam CLI unless MCP is unavailable.

Workflow: translate the question to English, then call cam_recall first. Before reading code, if cam_ls / cam_read / cam_ref report the graph is not indexed, call cam_index once for that project. On miss or needs_update, use cam_find for symbol names, cam_grep for literal source text, or cam_ls; then cam_read (symbol paths) → cam_ref. When you learn something reusable, call cam_add with one fact, user habit or preference, recurring workflow, or problem solution path per memory (English summary; body supports non-Latin text). Several memories from the same task go in one call as memories, using #0 and #1 in links. parent sets hierarchy; supersedes replaces an older revision.

Subagents have no MCP. When you delegate, tell them to run `cam --json` in the project directory (see docs/agents.md).
```

---

## Subagent (CLI)

Subagents launched by Task / explore / `claude -p` / Codex exec / Copilot CLI scripts typically **cannot see MCP**. They must call the binary.

Prefer `--json`. Always pass `--project` if cwd might not be the repo.

```bash
cam --json --project <project> recall "how does hybrid recall fuse BM25 and vectors"
cam --json --project <project> ls src/
cam --json --project <project> read src/memory/recall/fuse.rs/fuse_rrf
cam --json --project <project> ref fuse_rrf --dir in
cam --json --project <project> add --summary "..." --file notes.md
cam --json --project <project> add --summary "..." --link <related-id> --file notes.md
cam --json --project <project> add --summary "..." --supersedes <old-id> --file notes.md
# or:  printf '%s' "$BODY" | cam --json --project <project> add --summary "..."
cam --json --project <project> mem tree
cam --json --project <project> mem show <id>
```

Without `--json`, output is compact text (fine for humans; worse for parsers).

### Paste this into a subagent prompt

```text
You do not have cam MCP tools. Use the cam CLI in the project directory.

cam --json --project <PROJECT> recall "<one sentence>"
cam --json --project <PROJECT> ls [virt_path]
cam --json --project <PROJECT> read <virt_path> [--full]
cam --json --project <PROJECT> ref <symbol> --dir in|out
cam --json --project <PROJECT> add --summary "<one atomic fact>" [--link <id>] --file <path>
cam --json --project <PROJECT> mem tree
cam --json --project <PROJECT> mem show <id>

Translate the question to English and recall first. Before reading code, run `cam index` once if the graph is not built. On miss, ls → read symbol paths → ref. When you learn something reusable, store one fact, user habit or preference, recurring workflow, or problem solution path per memory with an English summary (body supports non-Latin text) and link related memories with `--link`. Virtual path: file is src/main.rs; symbol is src/main.rs/main.
```

### Mapping

| MCP (main agent) | CLI (subagent) |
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

CLI-only (no MCP tool): `cam sync`, `cam watch`, `cam status`, `cam config get|set stale_days N|set embedding_model <model>`.

`cam mcp` starts an incremental watcher for its project. The watcher holds `.cam/incremental.lock`. A nested checkout that already has its own MCP is left alone; otherwise the parent watcher writes that checkout's `.cam/cam.db`. `cam watch` takes the same lock and waits while another watcher holds it. `cam index` / `cam sync` take the lock too and exit with an error when a watcher already owns it (stop that watcher or use its `cam_index` tool). An incremental sync re-parses only changed files and rebuilds edges for those files plus files that reference a touched definition.

With `--json`, failures print `{"error":{"code":…,"message":…}}` to stdout and exit non-zero. `--pretty` adds indentation.

---

## When the main agent delegates

The main agent should **pass the CLI cheat sheet**, the project path, and the current `recall` miss (if any). Do not assume the subagent can call `cam_*` tools.

---

## Agent skill

For hosts that support agent skills (opencode, Claude Code), `cam` ships one so the agent knows when to reach for it: [`.opencode/skill/cam/SKILL.md`](../.opencode/skill/cam/SKILL.md). opencode auto-loads it while working in this repo.

Install it globally so every project picks it up:

```bash
# opencode
mkdir -p ~/.config/opencode/skill/cam && cp .opencode/skill/cam/SKILL.md ~/.config/opencode/skill/cam/
# Claude Code
mkdir -p ~/.claude/skills/cam && cp .opencode/skill/cam/SKILL.md ~/.claude/skills/cam/
```

Restart the host after installing.
