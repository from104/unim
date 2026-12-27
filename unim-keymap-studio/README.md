# UNIM 키맵 스튜디오 (unim-keymap-studio)

UNIM 입력기의 한·영 키맵을 보고 편집하는 Slint 도구. 빌트인 자판(두벌식·세벌식·QWERTY·Dvorak·Colemak·Workman 등)을 출발점으로 키 배열·자모 조합·규칙 세트·키 메타데이터를 편집하고, 사용자 자판을 `~/.config/unim/layouts/`에 저장한다. 저장 후에는 UNIM 데몬이 mtime 변화를 감지해 자동 재로드한다.

## 주요 기능

- **헤더 3단 드롭다운** — 언어(한글/영문) > 출처(빌트인/사용자) > 자판명 순으로 선택. 출처가 한눈에 보여 빌트인과 사용자 자판을 혼동하지 않는다.
- **4개 편집 탭** — 기본 / 자판 / 조합 / 확장. "조합"·"확장"은 한글 자판일 때만 노출되어, 한 번에 한 가지만 다루도록 구성.
- **빌트인 보호 정책** — 빌트인 자판은 자유롭게 편집하되 "저장"하면 안내만 띄우고 쓰지 않는다. 보관은 "다른 이름으로 저장"으로만 한다. 사용자 자판은 "저장"·"다른 이름으로 저장" 모두 가능.
- **클릭 편집 키보드** — typing-practice와 동일한 5행 stagger 키보드. 키 셀을 클릭하면 위쪽(Shift)/아래쪽(평문) 한 글자씩 편집. 한글 자판이면 초·중·종성 드롭다운 헬퍼 제공(종성은 첫가끝 자모 표시).
- **자모 조합 편집** — 같은 스코프끼리 1+1=1 조합(예: ㄱ+ㄱ→ㄲ)을 드롭다운으로 추가·편집·삭제.
- **규칙 세트 & 키 메타데이터** — rule_sets 활성 토글, 세트별/전역 key_meta(vowel_combine_head, context_alt 9 변이) 편집.
- **미저장 변경 가드** — 창 닫기·자판 전환·새 자판·복제·가져오기에서 미저장 변경이 있으면 저장 / 버리기 / 취소를 묻는다.
- **이름 보호** — 새 자판·복제·가져오기·이름 변경은 내장 이름·별칭(`390`·`2bul` 등)과 겹치거나 기존 사용자 자판을 덮어쓰면 거부한다. 파일 이름은 `A-Za-z0-9_-` 만 허용(저장 계층에서도 검사).

## 빌드와 실행

```bash
# 워크스페이스 루트(unim/)에서:
cargo run -p unim-keymap-studio           # 디버그
cargo run --release -p unim-keymap-studio # 릴리스

# 또는 빌드 후 직접 실행:
cargo build --release -p unim-keymap-studio
./target/release/unim-keymap-studio
```

### 사전 요구

- Slint 1.12 (winit + Skia 백엔드, `unim-settings` 와 같은 구성)
- 파일 열기·저장 대화상자: xdg-desktop-portal (`rfd`)
- GTK4 개발 패키지(`libgtk-4-dev` 등): 화면은 Slint 지만 공유 크레이트 `unim-keymap-common` 이 아직 gtk4 에 의존해 빌드에 필요하다
- Rust 1.95+

## 사용법

1. 헤더 좌측 드롭다운에서 언어 > 출처 > 자판을 선택
2. 탭을 옮겨 가며 편집:
   - **기본** — 언어·자판 유형·식별자·표시 이름(ko/en)·상속·메타데이터·태그, 한글이면 모아치기(v3) 지원 토글
   - **자판** — 키 셀 클릭 → 편집 다이얼로그(무조건 한 글자, 한글이면 초·중·종성 드롭다운)
   - **조합** — 초/중/종성 자모 조합 CRUD
   - **확장** — 규칙 세트와 키 메타데이터
3. 사용자 자판이면 `Ctrl+S`로 저장, 빌트인이거나 새 이름이 필요하면 `Ctrl+Shift+S`로 "다른 이름으로 저장"

### 단축키

| 키 | 동작 |
|---|---|
| `F1` | 사용법·단축키 도움말 |
| `Ctrl + N` | 새 자판 만들기 |
| `Ctrl + D` | 현재 자판 복제 |
| `Ctrl + S` | 저장 (빌트인은 안내만 띄우고 쓰지 않음) |
| `Ctrl + Shift + S` | 다른 이름으로 저장 |
| `Ctrl + E` | JSON 내보내기 |
| `Ctrl + I` | JSON 가져오기 |
| `Ctrl + 1 / 2 / 3 / 4` | 기본 / 자판 / 조합 / 확장 탭 |

### 헤더 메뉴 (☰)

새 자판 만들기 / 현재 자판 복제 / JSON 내보내기 / JSON 가져오기 / 사용자 자판 폴더 열기 / 원본으로 복원.

## 저장 규칙

- 저장 경로는 `~/.config/unim/layouts/<name>.json` 단일 경로
- 식별자는 영숫자·`_`·`-`만 허용
- 빌트인 이름과 충돌 불가(덮어쓰기 금지). 사용자 폴더는 현재 편집 중인 자판과 같은 이름일 때만 덮어쓰기 허용
- 영문 자판으로 전환하면 한글 전용 필드(combinations·rule_sets·key_meta·moachigi)는 자동으로 비워진다

## 아키텍처

```
ui/
  studio.slint       창·머리줄·네 탭·대화상자(창 안 모달)·알림
  keyboard.slint     106키 보드 (격자 전체가 탭 정지 하나, 방향키 이동)
  widgets.slint      카드·아이콘 단추·목록 줄·대화상자 틀
src/
  main.rs            로케일·백엔드(app_id)·글꼴 설정 후 창 실행
  app.rs             화면 상태 연결 — 콜백 배선, 탭 채우기, 대화상자·저장·가져오기·내보내기 흐름
  keyboard.rs        키 배치·라벨, 방향키 포커스 규칙
  logic.rs           라벨 정규화·키 메타 검증·요약 등 화면과 무관한 규칙
state/
  editor_state.rs    EditorState — 복사 후 편집(copy-on-edit), 메타·조합·rule_set·key_meta·save/save_as
helpers/
  jamo_catalog.rs    초(19)/중(21)/종(27) 자모 카탈로그 — 종성은 첫가끝 자모
(이름 검증·가져오기 검사는 설정 앱과 함께 쓰는 ../unim-keymap-common/src/{name_validator,import}.rs)
translations/        Slint 문구 영어 번역(.po). 원문은 한국어, Rust 쪽 문구는 locales/*.yml
```

- `editor_state`·`keyboard`·`logic` 은 화면 의존이 없어 단위 테스트 가능
- 자모 조합 규약: 초·중성은 호환 자모(`ㄱ`/`ㅗ`), 종성은 첫가끝 자모(`ᆨ`)
- 저장 후 별도 알림 불필요 — UNIM 데몬이 사용자 자판 폴더의 변경 지문(디렉토리·파일 mtime)을 1초 간격으로 따로 확인해, `config.json` 이 그대로여도 한국어 컨텍스트를 다시 만든다(조합 중인 창은 조합이 끝난 뒤 적용). 사용자 자판의 키 배열·key_meta·3벌식 여부는 엔진·ATF·타자 연습이 모두 같은 프로필에서 읽는다

## 라이선스

UNIM 워크스페이스의 라이선스를 따른다 — 루트의 [LICENSE](../LICENSE) 참조.

## 관련 문서

- [UNIM 메인 README](../README.md) — 입력기 본체
- [UNIM 타자 연습](../unim-typing-practice/README.md) — 같은 시각 언어를 쓰는 자매 도구
