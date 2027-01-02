# 공통 규칙과 기존 기능 지도

규칙의 원본은 루트 `AGENTS.md` 한 곳이다. 여기에 옮겨 적지 않는다.

@../AGENTS.md

@../docs/dev/architecture/FEATURES.md

# context-mode (v2) — routing rules

context-mode keeps large tool output out of the conversation. Every byte a tool returns stays in context for the rest of the session, so derive answers in the sandbox and bring back only the result.

## What the hooks enforce (v2.2, verified 2026-12-05)

- **WebFetch is denied.** Fetch pages with `ctx_index(url: ...)` and then `ctx_search`, or call the API inside `ctx_execute` (e.g. `await fetch(...)` in javascript) and print only what you need.
- **A large file's Read is denied.** Use `Read` with `offset`/`limit`, or `ctx_execute` with `file` set (the code gets the path in `CTX_FILE`).
- **Large tool results are indexed and cut** to their best-matching parts. `ctx_search` finds the rest.
- `curl`/`wget` in Bash are no longer blocked. Still keep their output small (`| head`, `-o file`).

## Tools

| Need | Tool |
|---|---|
| Count, sum, filter or find something in more than ~20 lines of data (logs, test/build output, big JSON/CSV, long files) | `ctx_execute(language, code)`: print only the answer. Set `intent` when output may be large. |
| Facts from several commands at once | `ctx_batch(commands, queries)` |
| Docs or files you will query more than once | `ctx_index(path / content / url)`, then `ctx_search(queries)` |
| Search earlier sandbox output, indexed content, past sessions | `ctx_search(queries: [...])`: pass all questions in one call. `sort: "timeline"` for chronological order |
| After compaction or resume, before repeating work | `ctx_resume()` |

- Small output and edits use the normal tools (Bash, Read, Edit). Bash is fine for `git`, `ls`, `mkdir`, `mv`, build commands, and anything with short output.
- If you Read a file in order to Edit it, use Read. If you only want to analyse or summarise it, use `ctx_execute` with `file`.
- Tools removed in v2: `ctx_batch_execute` (→ `ctx_batch`), `ctx_execute_file` (→ `ctx_execute` with `file`), `ctx_fetch_and_index` (→ `ctx_index` with `url`).

## ctx commands

| Command | Action |
|---------|--------|
| `ctx stats` | Call the `ctx_stats` MCP tool and display the full output verbatim |
| `ctx doctor` | Call the `ctx_doctor` MCP tool and display the result as a checklist |
| `ctx upgrade` | Call the `ctx_upgrade` MCP tool only when the user asks, and display what changed |

- context-mode v2 needs **Node 24.15 or newer**. With an older Node every hook silently does nothing (it exits 0). If the hooks seem dead, check `node -v` first.
