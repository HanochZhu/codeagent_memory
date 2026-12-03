---
name: cam
description: Use when a repo has a `.cam/` directory, or the user asks whether a problem was solved before, wants to navigate symbols / callers / callees without reading whole files, or asks to run `cam`. Guides agents to reuse cam solution memory and query the code graph instead of grep/glob/Read.
---

# cam — code graph + solution memory

`cam` is a local (SQLite, no API keys) memory for coding agents. It has two halves:

- **Code graph** — every indexed file and symbol as a virtual filesystem, plus one-hop callers / callees.
- **Solution tree** — past write-ups, recalled with vector + BM25 so you do not re-solve the same problem.

Check for a `.cam/` directory at the project root. If the graph is not built yet, run `cam index` once; `.cam/` is created automatically.

## Who calls what

| Caller | Interface |
| --- | --- |
| **Main agent** (this session) | MCP tools `cam_index`, `cam_ls`, `cam_read`, `cam_ref`, `cam_find`, `cam_recall`, `cam_add`, `cam_mem_tree`, `cam_mem_show` |
| **Subagent** (Task / explore / delegated) | `cam --json …` in a shell — subagents usually do not get MCP |
| No MCP wired | Fall back to `cam --json …` |

Prefer the MCP tool when it is available. Do not shell out to `cam` if `cam_*` tools exist.

## Workflow

1. **Recall first.** Translate the question to English, then use `cam_recall` (MCP) / `cam recall "<one sentence>"` (CLI).
   - Reuse a hit only when it is `latest` and not `needs_update`.
   - Hits carry full bodies. Only with `snippets` / `--snippets` do long lower-ranked bodies come back clipped with `body_truncated`; read one with `cam_mem_show` / `cam mem show <id>` before relying on details.
   - `stale` / `needs_update` / no hit → continue.
2. **Make sure the graph is indexed** before reading code. If `ls` / `read` / `ref` report the graph is not indexed, run `cam_index` (MCP) / `cam index` (CLI) once for that project. `cam_index` rebuilds the whole graph; use `cam sync` for later edits.
3. **Walk the graph** on a miss: `ls` → `read` (symbol path) → `ref`.
4. **Write back** when you learn something reusable. One memory is one fact, one established user habit or preference, one recurring workflow, or the solution path for one problem (symptom, cause, change, and how to verify). For habits, capture what the user states or repeatedly does and when it applies. For a workflow, keep its trigger and ordered steps together. If two pieces can be asked about separately, or can become outdated separately, store them separately; the body holds only the detail that one memory needs. Call `cam_add` with an English `summary` (the body supports non-Latin characters). Several memories from the same task go in one call as `memories`, using `#0`, `#1`, ... in `links`, `parent`, and `supersedes`. On the CLI, call `cam add` once per memory and pass `--link`. Use `parent` for structural hierarchy and `supersedes` for a complete replacement revision.

Virtual paths: `src/main.rs` is a file; `src/main.rs/main` is a symbol in that file. Prefer symbol reads (`src/foo.rs/bar`) over `full`, and prefer `read`/`ls` over opening whole files.

## Commands

```text
cam index                                        # tree-sitter → .cam/cam.db (creates .cam/ if needed)
cam sync                                         # incremental update for changed files
cam watch [--debounce-ms N]                      # auto-sync on file changes
cam ls [virt_path]                               # dirs / files / symbols
cam read <virt_path> [--full]                    # outline, or a symbol body
cam ref <symbol> --dir in|out                    # one-hop callers / callees
cam find <query> [--kind KIND] [--limit N]       # symbols whose name contains <query>
cam recall "<query>" [--limit N] [--include-superseded]
cam add --summary "..." [--parent ID] [--supersedes ID] [--link ID]... [--body TEXT | --file PATH]
cam mem tree | cam mem show <id>
cam status                                       # resolved project, db counts, config
cam config get | config set stale_days N | config set embedding_model <model>  # read/update ~/.cam/config.toml
cam mcp                                          # stdio MCP server (main agent)
```

Global flags: `--project <dir>` when the cwd is not the repo; `--json` for compact structured output; `--pretty` to indent JSON. In `--json` mode a failure prints `{"error":{"code":…,"message":…}}` to stdout and exits non-zero. Project root resolution: `--project` → env `CAM_PROJECT` → walk up for `.cam` / `.git`.

## Memory rules

- Store **one fact, user habit or preference, recurring workflow, or problem solution path per memory**. If two pieces can be asked about separately, or can become outdated separately, store them separately. Related memories use `links` / `--link`, or `#0`, `#1`, ... inside one `cam_add` `memories` array (recall does not traverse graph links yet).
- Recall score is vector + BM25 fused with **RRF**, scaled by `0.9 + 0.1 × R` for Ebbinghaus retention `R = exp(-t / S)`. `score` about 2 means both paths matched, about 1 means only one did.
- `R < 0.3` → `needs_update`; older than `stale_days` (default 30) → `stale`.
- A successful returned match refreshes retention (`S *= 1.7`); expanded or filtered revisions do not.
- Memories are never deleted. `parent` may branch; `supersedes` is a linear revision chain whose tail is `latest`.

## Wiring MCP

Main agent hosts register a stdio server: command `cam`, args `["mcp"]` — optionally `["--project", "/abs/project", "mcp"]` when the host cwd is not the repo. Logs go to stderr; stdout is JSON-RPC only. Restart the host after editing its MCP config. Per-IDE configs and copy-paste prompts ship in the cam repository (`docs/mcp.md`, `docs/agents.md`).
