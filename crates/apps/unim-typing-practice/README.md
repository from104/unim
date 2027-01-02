# UNIM 타자 연습 (unim-typing-practice)

UNIM 입력기와 함께 동작하는 Slint 한·영 타자 연습 도구. 실제 사용자의 자판(두벌식·세벌식·Workman·Dvorak 등) 그대로 측정하고, 한글 음절을 자모 키스트로크 단위로 분해해 WPM/CPM/오타 분포를 추적한다.

## 주요 기능

- **자판 자동 인식** — UNIM 데몬에서 현재 활성 한·영 키맵을 읽어 동일 layout으로 연습. 설정에서 자판을 바꾸면 2초 내 키보드 그림·라벨·세션이 자동 갱신.
- **글자 단위 편집 거리 정렬** — 목표 줄과 입력을 글자 단위로 맞대어(편집 거리) 바꿔 친 글자·더 친 글자·빠뜨린 글자를 가린다. 한 곳이 어긋나도 뒤 글자 판정에 번지지 않는다. 틀린 글자는 색과 물결 밑줄로 표시.
- **분당 타수(CPM)** — 한글 음절은 자모 키스트로크 수(예: '정' = ㅈ+ㅓ+ㅇ = 3타)로 환산하여 한국 표준 측정 방식과 일치. WPM = CPM ÷ 5.
- **오타 히트맵** — 음절을 키스트로크로 분해한 셀별 오타율을 5단계 색으로 시각화. Practice 탭과 동일 디자인의 키보드 위젯에 표시.
- **사용자 정의 지문** — 파일/클립보드에서 가져와 `$XDG_CONFIG_HOME/unim-typing-practice/corpora/*.txt`에 저장. 2000 byte 상한. 드롭다운 호버 시 이름 변경·삭제 아이콘.
- **자동 진행** — 줄을 오타 없이 끝까지 치면 곧바로 다음 줄로 넘어간다. 오타가 있으면 끝까지 쳐도 자동으로 넘어가지 않고, 단어 수를 채운 뒤 공백을 치거나 Enter/Tab으로 직접 넘긴다(오타 줄을 고칠 기회). 통계 패널은 줄을 치는 동안에도 실시간으로 갱신된다.

## 빌드와 실행

```bash
# 워크스페이스 루트(unim/)에서:
cargo run -p unim-typing-practice           # 디버그
cargo run --release -p unim-typing-practice # 릴리스

# 또는 빌드 후 직접 실행:
cargo build --release -p unim-typing-practice
./target/release/unim-typing-practice
```

### 사전 요구

- Linux: Wayland 또는 X11 (Slint winit 백엔드, Skia 렌더러)
- Linux: 지문 파일 가져오기는 XDG Desktop Portal(FileChooser) 사용, 포털이 없으면 `zenity`
- Linux: UNIM 데몬(`unim-daemon`) 실행 중 — 미실행 시 3-step 안내 다이얼로그만 띄우고 종료
- Windows 10/11: UNIM MSI 에 함께 설치된다(시작 메뉴 「UNIM Typing Practice」). 데몬이 없어 안내 창 없이 바로 뜨고, 자판은 `%APPDATA%\unim\config.json` 에서 읽으며, 사용자 지문은 `%APPDATA%\unim-typing-practice\corpora\` 에 둔다. 파일 고르기는 Windows 공용 열기 대화상자
- Rust 1.95+

## 사용법

1. UNIM 트레이에서 입력기를 활성화한 뒤 본 앱 실행
2. 헤더 좌측 드롭다운에서 지문 선택 → 입력 필드 자동 포커스
3. 한 줄씩 따라 입력. 각 줄 끝에서 Space/Enter/Tab으로 다음 줄, 모든 줄 완료 시 결과 화면 자동 전환
4. 결과 화면에서 WPM/CPM/정확도/오타율과 키별 히트맵 확인 → "다시 시작" 또는 코퍼스 변경 후 재진행

### 단축키

| 키 | 동작 |
|---|---|
| `F1` | 사용법·단축키 도움말 |
| `Ctrl + R` | 처음부터 다시 시작 |
| `Ctrl + Shift + C` | 결과 클립보드 복사 |
| `Ctrl + 1` | 연습 화면 |
| `Ctrl + 2` | 결과 화면 |
| `Ctrl + O` | 지문 파일 가져오기 |
| `Ctrl + Shift + V` | 클립보드에서 지문 가져오기 |
| `F2` | 지금 지문 이름 변경(사용자 지문) |
| `Ctrl + Shift + Del` | 지금 지문 삭제(사용자 지문) |
| `F4` | 지문 목록 열기 — `↑`·`↓` 로 가리키고 `Enter` 로 고름 |
| `F10` | 메뉴 열기 |
| `Shift + Tab` | 입력칸에서 머리 단추로 키보드 초점 이동(단추 사이는 `Tab`·`Shift + Tab`, 실행은 `Enter`·`Space`, `Esc` 로 입력칸 복귀) |

### 사용자 정의 지문

- **메뉴 → "지문 파일 가져오기…"** 또는 `Ctrl+O` — `.txt` 선택, 줄바꿈(`\r\n`/`\r`/`\n`) 자동 정규화 후 저장
- **메뉴 → "클립보드에서 가져오기"** 또는 `Ctrl+Shift+V` — 클립보드 텍스트로 즉석 corpus 생성 (`clipboard_YYYYMMDD_HHMMSS`)
- **드롭다운 호버** — 사용자 지문 행 우측에 ✏ (이름 변경) / 🗑 (삭제) 아이콘 노출. 빌트인 지문은 보호되어 아이콘 없음
- **2000 byte 상한** — 초과 시 토스트로 거부. 이름은 영숫자·한글·`_`·`-`만 허용 (공백은 `_`로 치환)

### 입력 필드 정책

- **붙여넣기 차단** — `Ctrl+V`, `Shift+Insert`, 중간 클릭(primary selection) 모두 차단(입력칸에 우클릭 메뉴 없음). 직접 타이핑한 키만 측정에 반영
- **IME 합성 그대로 측정** — UNIM이 OS 수준에서 한글 조합·preedit·백스페이스를 처리하므로 본 앱은 통계만 담당

## 아키텍처

```
practice_engine.rs   순수 통계 코어 — 편집 거리 정렬, 음절→키스트로크 분해, WPM/CPM
logic.rs             줄 완료·Tab 확정·긴 줄 분할·통계 문자열 등 순수 판단 함수
keyboard.rs          106키 키보드 모델 (한·영 라벨, 히트맵 5단계, 물리 키 찾기)
app.rs               화면 제어 — 세션·지문·단축키·붙여넣기 차단·키 반짝임 (winit 이벤트 선처리)
portal.rs            지문 파일 고르기 (XDG Desktop Portal, zenity 대체)
active_layout.rs     UNIM DBus로 활성 한·영 자판 읽기 (config fallback)
corpus.rs            빌트인 + 사용자 정의 지문 (저장/로드/이름변경/삭제)
ui/app.slint         Slint UI — 연습/결과 화면, 키보드 그림, 메뉴·대화상자·토스트, 데몬 안내 창
```

- UI 를 뺀 모듈(`practice_engine`·`logic`·`keyboard`)은 단위 테스트로 검증한다
- 입력칸은 Slint `TextInput` 이다. 조합 중 글자는 `preedit-text` 로 읽고, Tab·단축키·붙여넣기 차단은 winit 이벤트 단계(`on_winit_window_event`)에서 처리한다
- 한글 음절 → 키스트로크 분해는 엔진과 같은 조합 규칙으로 키열을 찾는 `unim::typefix::syllable_keystrokes_with` 를 쓰고, 찾지 못하면 `kor_to_eng` 로 되돌린다
- 자판 변경 감지는 2초 polling (`korean.layout` / `english.layout` DBus key 비교, 작업 스레드에서 읽음)

## 라이선스

UNIM 워크스페이스의 라이선스를 따른다 — 루트의 [LICENSE](../../../LICENSE) 참조.

## 관련 문서

- [DESIGN.md](DESIGN.md) — UI/UX 시안과 토큰
- [docs/design-brief.md](docs/design-brief.md) — 디자인 명세
- [UNIM 메인 README](../../../README.md) — 입력기 본체
