# UNIM 기존 기능 지도

새 기능·자판·입력 규칙을 설계하기 전에 아래 지도에서 겹치는 기존 기능을 확인한다.

@../docs/dev/architecture/FEATURES.md

# 빌드는 늘 이어서, 시험은 걸리는 것만

컴파일 속도와 증분 빌드를 항상 최적화한다(기현 님 지시, 2027-01-02). 한 줄을 고치고 처음부터 다시 빌드하지 않는다.

- **작업은 로컬 폴더 `~/work/unim` 에서 한다**(기현 님 원칙). 새 clone 이나 worktree 는 동시에 다른 작업이 돌 때만 만들고, 병합 뒤에는 이 폴더를 최신 develop 으로 맞춘다. 올리지 않은 커밋과 파일은 허락 없이 지우지 않는다.
- **고치는 중에는** `cargo check -p <크레이트>`, 확인은 `cargo test -p <크레이트> --lib <이름>`. 코어 한 줄 수정 뒤 check 1초, 시험 빌드 3초쯤이다. `--workspace` 시험은 여러 크레이트에 걸친 변경을 마칠 때 한 번만 돌린다.
- **증분 빌드를 끄지 않는다.** `CARGO_INCREMENTAL=0` 이면 같은 한 줄에 시험 빌드가 5.5초에서 24초로 늘어난다.
- **`target/` 을 지우거나 새로 만들지 않는다.** `cargo clean`, 새 clone, 일마다 다른 `CARGO_TARGET_DIR`, `RUSTFLAGS`·프로필·기능 조합 바꾸기는 모두 처음부터 컴파일하게 만든다. 여러 작업 폴더가 `CARGO_TARGET_DIR` 하나를 나눠 쓰면 다른 폴더의 옛 결과가 섞이므로 그것도 하지 않는다.
- **새 작업 폴더가 꼭 필요하면 sccache 를 쓴다**(`RUSTC_WRAPPER=sccache`). 새 폴더의 `unim-cli`·`unim-dbus` 시험 빌드가 270초에서 92초로 줄었다.
- **deb·rpm 은** 꾸러미 구성이 바뀌었거나 설치할 때만, 그 배포판 하나만 만든다: `tools/build-linux-matrix.sh --only ubuntu26.04`. 도구 이미지와 컴파일 결과를 이어 쓴다. `--fresh` 와 배포판 전체 빌드는 릴리스 직전에만 쓴다. 배포본(CI·`--fresh`)은 `dist` 프로필(LTO, 창 앱은 크기 우선)이라 작지만 링크가 오래 걸린다. 개발 중에는 `release` 를 쓴다.
- **느려지면 먼저 잰다**: `cargo build --timings`. 의존성·기능·build.rs 를 더할 때는 컴파일 시간이 얼마나 느는지 함께 본다. 재 보니 이득이 없던 것: mold(기본 링커 lld 와 같음), cargo-nextest(코어 시험이 26초에서 55초로 느려짐), 디버그 정보 줄이기.

(루트 `AGENTS.md` 에 같은 절이 있다. 고칠 때는 두 파일을 함께 고친다.)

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
