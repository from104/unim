# UNIM CLI (unim-cli) 명세

`unim-cli` 는 한/영 자판 변환과 UNIM 관리(설정·자판·사전·상용구·음성·데몬)를 하는 명령줄 도구다. 사람, 스크립트, AI 에이전트가 함께 쓴다. 리눅스 패키지와 Windows MSI 에 들어간다.

- 변환과 파일 관리는 코어(`src/`)를 바로 쓰므로 데몬이 없어도 된다.
- 파일을 고치면 데몬·설정 앱이 알아서 다시 읽는다.
- `trigger`·`commit-text`·`daemon`·`voice toggle|start|stop` 만 실행 중인 서비스에 D-Bus 로 보낸다. Windows 에는 없다(`unsupported_platform`).

명령마다의 인자는 `unim-cli <명령> --help`, 설정 키는 `unim-cli config keys` 가 정본이다. 여기에는 옮겨 적지 않는다.

## 1. 명령

| 명령 | 하위 명령 | 하는 일 |
|------|-----------|---------|
| `convert` | (없음) | 한/영 변환. 명령 이름을 빼고 `unim-cli in.txt -o out.txt` 처럼 써도 된다 |
| `config` | `show` `get` `set` `unset` `keys` `path` `reset` `interactive` | 설정 |
| `layout` | `list` `describe`(=`show`) `validate` | 자판 보기와 자판 파일 검사 |
| `dict user-dict` | `list` `add` `remove` `clear` `path` | 한→영 자동 교정 단어 |
| `dict blacklist` | `list` `remove` `clear` `path` | 자동 교정하지 않을 단어 |
| `dict hanja` | `list` `add` `edit` `remove` `clear` `path` | 한자 사용자 사전 |
| `snippet` | `list` `get` `add` `edit` `remove` `import` `export` `path` | 상용구 |
| `voice` | `toggle` `start` `stop` `model list\|download\|remove\|option` | 음성 입력과 모델 |
| `daemon` | `status` `frontends` | 데몬 상태 |
| `trigger` | `<동작>` | 데스크톱 단축키에서 데몬에 보내는 동작(`emoji_popup`) |
| `commit-text` | `<글>` | 활성 입력칸에 글 넣기(진단용) |

0.5.2 까지의 `config layout`·`config user-dict`·`config blacklist` 는 도움말에는 보이지 않지만 그대로 받는다.

첫 낱말이 명령도 옵션도 아니면 `convert` 로 본다(`args::parse`). 파일이 없으면 비슷한 명령이나 `--text` 를 권한다.

## 2. 출력 규약

| | 표준 출력 | 표준 오류 |
|---|---|---|
| 기본 | 결과 글 | `경고: …`, `오류: …`, 가능한 값, 힌트 |
| `--json` | JSON 객체 하나 | 진행 안내뿐(모델 내려받기, `commit-text --delay`) |

```json
{"ok":true,"data":…,"warnings":[]}
{"ok":false,"error":{"code":"unknown_key","message":"…","hint":"…","allowed":["…"]},"data":…,"warnings":[]}
```

- `code` 는 언어와 무관하게 고정이다. `message`·`hint` 는 사람용이라 언어를 따르고 바뀔 수 있다.
- `hint`·`allowed` 는 있을 때만 나온다. 실패의 `data` 는 여러 대상 가운데 일부만 된 때(`partial_failure`) 된 것과 안 된 것을 담는다.
- `--json` 이 있으면 사용법 오류도 JSON 이고, 묻지 않는다.
- `config get`·`snippet get`·`… path` 는 값만 찍어 셸에서 그대로 쓸 수 있다.

| 종료 코드 | 뜻 |
|------|------|
| 0 | 성공. 바꿀 것이 없던 때도 0 |
| 1 | 실패. 여러 대상 가운데 하나라도 실패하면 1 |
| 2 | 잘못된 사용법. `config` 의 모르는 키, `convert` 의 없는 자판, `commit-text` 의 거절, `layout validate` 의 오류도 2 |

| `code` | 뜻 |
|------|------|
| `usage` | 잘못된 사용법 |
| `unknown_key` `invalid_value` `unknown_action` `unknown_model` | 모르는 이름이나 값 |
| `not_found` `file_not_found` `already_exists` `partial_failure` | 대상이 없거나 이미 있음, 일부만 됨 |
| `confirmation_required` `cancelled` `needs_terminal` | `-y` 가 필요함, 사용자가 취소함, 터미널에서만 됨 |
| `unreadable_file` `newer_version` | 깨졌거나 더 새 버전의 파일이라 손대지 않음 |
| `busy` | 다른 프로세스가 같은 파일이나 모델을 쓰는 중(파일은 10초 기다림) |
| `save_failed` `io_error` `no_config_dir` `too_large` | 읽기·쓰기 실패 |
| `invalid_layout` `layout_warnings` | 자판 파일 검사 결과 |
| `daemon_unreachable` `daemon_error` `commit_refused` `voice_unreachable` | 서비스가 없거나 거절함 |
| `system_model` `engine_missing` `voice_missing` `voice_outdated` `no_space` `network` `checksum` `download_failed` `interrupted` | 음성 모델 관리 |
| `unsupported_platform` | 이 운영체제에 없는 기능 |

지우거나 되돌리는 명령은 터미널에서는 묻고, 터미널이 아니거나 `--json` 이면 `-y` 없이는 `confirmation_required` 로 끝난다. 하나만 지우는 `dict … remove` 는 묻지 않는다.

## 3. 파일 안전

파일을 고치는 명령은 모두 `store::update` 를 거친다.

1. `<파일>.lock` 을 잡는다(`unim::atomic_io::lock_for_update`, 최대 10초).
2. 잡은 **뒤에** 최신 파일을 읽어 고치고, 임시 파일에 써서 이름을 바꾼다.
3. 읽을 수 없는 파일은 덮어쓰지 않는다.

그래서 `unim-cli` 를 여러 개 동시에 돌려도 서로의 변경을 지우지 않는다. 확인을 묻는 명령은 답을 받은 뒤에 잠근다. 데몬과 설정 앱은 아직 이 잠금을 쓰지 않으므로, 그쪽 저장과 정확히 겹치면 한쪽이 사라질 수 있다.

- 읽기 명령은 파일을 만들거나 고치지 않는다. 0.5.1 까지의 YAML 파일만 있으면 코어가 JSON 으로 옮기는 것은 예외다.
- `config reset` 은 쓰던 파일을 `config.json.backup-<시각>` 으로 남긴다.
- `… clear` 는 깨진 파일을 지우지 않고 `….broken-<날짜>` 로 치워 둔다. 더 새 버전이거나 읽을 권한이 없는 파일은 깨진 것이 아니므로 건드리지 않는다.
- `convert` 는 입력을 다 읽은 뒤에 출력 파일을 쓴다. 입력과 출력이 같은 파일이어도 되고, 변환이 실패하면 출력 파일을 건드리지 않는다.

## 4. 구조

```
src/
├── main.rs          언어 판별, 명령 나누기
├── args.rs          clap 명령 정의, 도움말 번역 연결
├── output.rs        Reply·CliError, 글/JSON 출력, 종료 코드
├── prompt.rs        확인 묻기
├── store.rs         파일 읽기·잠그고 고치기 (Store 트레이트)
├── text.rs          표, 비슷한 말, 제어 문자 가리기
├── convert.rs  layout.rs  snippet.rs  daemon.rs  voice_model.rs
├── dict/            words(user-dict) · blacklist · hanja
└── config/
    ├── mod.rs           show·get·set·unset·keys·reset
    ├── registry.rs      설정 키 표
    ├── shortcuts.rs     단축키 값 검사와 겹침 확인
    └── interactive.rs   메뉴
locales/app.yml      모든 문구 (키마다 ko·en)
tests/cli.rs         실행 파일을 직접 돌리는 시험
```

- 명령 함수는 아무것도 찍지 않고 `CliResult` 를 돌려준다. 출력과 종료 코드는 `output::emit` 한 곳에서 정한다.
- 언어는 `LC_ALL`, `LANG` 순으로 따르고 없으면 영어다(Windows 는 OS 표시 언어). `ko`·`en` 이 있다.

### 설정 키 더하기

`config/registry.rs` 의 `KEYS` 에 한 줄(이름·묶음·형식·받는 값·읽기·쓰기)을 더하고 `locales/app.yml` 에 `key.<이름>` 설명을 적는다. `show`·`get`·`set`·`unset`·`keys` 와 도움말이 모두 이 표에서 나온다. 설명이 빠지거나 기본값을 다시 넣을 수 없으면 시험이 실패한다.

## 5. 시험

```bash
cargo test -p unim-cli
```

`tests/cli.rs` 는 `UNIM_CONFIG_DIR`·`UNIM_DATA_DIR` 로 임시 폴더를 써서 사용자 파일을 건드리지 않는다.
