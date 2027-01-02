# UNIM 코어 엔진 세부 기능 명세

> `src/`는 UNIM 프로젝트의 **핵심 라이브러리 크레이트**입니다.
> 한글 자모 조합, 키보드 레이아웃 매핑, 입력 상태 관리, 한자 변환 등
> 모든 입력 처리 로직이 이 디렉토리에 집약되어 있습니다.
> 프론트엔드(GTK/Qt/XIM/Wayland)와 데몬은 이 크레이트의 소비자입니다.

---

## 1. 아키텍처 개요

### 1.1 모듈 계층 구조

```
src/
├── lib.rs                  # 크레이트 루트 — 모듈 선언
├── input_engine.rs         # ★ 최상위 엔진 — 키 입력 진입점
├── config.rs               # 설정 구조체 (JSON 직렬화)
├── keycode.rs              # 키코드 추상화 (evdev/X11 → KeyCode)
├── status.rs               # 상태 파일 공유 (~/.cache/unim/status)
├── logging.rs              # 통합 로깅 (unim_log! 매크로)
├── hangul/                 # 한글 조합 서브시스템
│   ├── mod.rs              #   모듈 선언 + re-exports
│   ├── jamo.rs             #   자모 열거형 (Cho/Jung/Jong/JamoEnum)
│   ├── char.rs             #   유니코드 음절 조합 (HangulChar)
│   ├── composer.rs         #   조합기 트레이트 + 기본 구현 (BaseHangulComposer)
│   ├── composer_with_2bul.rs  두벌식 조합 (도깨비불 현상 포함)
│   ├── composer_with_3bul.rs  세벌식 조합
│   ├── input_context.rs    #   조합 세션 관리 (HangulInputContext)
│   └── hanja.rs            #   한자 사전 (빌드 시 임베드)
├── keystroke/              # 키보드 레이아웃 매핑
│   ├── mod.rs              #   JSON 키맵 로드 + 변환 유틸리티
│   ├── keyboard_map.rs     #   영어→자모 매핑 생성
│   ├── keystrokes_to_korean.rs  키스트로크 → 한글 변환
│   ├── korean_to_keystrokes.rs  한글 → 키스트로크 역변환
│   └── keymap/             #   JSON 키맵 데이터 (9개)
│       ├── en_qwerty.json      QWERTY
│       ├── en_dvorak.json      Dvorak
│       ├── en_colemak.json     Colemak
│       ├── en_colemak_dh.json  Colemak-DH
│       ├── en_workman.json     Workman
│       ├── ko_2bulstd.json     두벌식 표준
│       ├── ko_3bul390.json     세벌식 390
│       ├── ko_3bul391.json     세벌식 최종
│       ├── ko_3bul_noshift.json  세벌식 순아래
│       ├── ko_3bul_p3.json     3-P3 (팥알, 갈마들이)
│       ├── ko_3bul_p2.json     3-P2 (팥알, 갈마들이)
│       ├── ko_3bul_sin3_p2.json  신세벌식 P2 (팥알, 갈마들이)
│       ├── ko_3bul_87.json  3-87 (공병우)
│       ├── ko_3bul_89.json  3-89 (한글 문화원)
│       ├── ko_3bul_sun1990.json  안종혁 순아래 (안종혁)
│       ├── ko_3bul_95.json  3-95 (김창용)
│       ├── ko_3bul_2011.json  3-2011 (팥알)
│       ├── ko_3bul_2012.json  3-2012 (팥알)
│       ├── ko_3bul_314.json  한글문화원 314 (한글문화원)
│       ├── ko_3bul_2014.json  3-2014 (팥알, 갈마들이)
│       ├── ko_3bul_2015.json  3-2015 (소인배, 갈마들이)
│       ├── ko_3bul_2015m.json  3-2015M (메탈리쟈, 갈마들이)
│       ├── ko_3bul_2015p.json  3-2015P (팥알, 갈마들이)
│       ├── ko_3bul_18na.json  3-18Na (나빌레라, 갈마들이)
│       ├── ko_3bul_sin3_1995.json  신세벌식 1995 (신광조, 갈마들이)
│       ├── ko_3bul_sin3_2003.json  신세벌식 2003 (박경남, 갈마들이)
│       ├── ko_3bul_sin3_2012.json  신세벌식 2012 (팥알, 갈마들이)
│       └── ko_3bul_sin3_2015.json  신세벌식 2015 (소인배, 갈마들이)
└── data/
    └── hanja.txt           # 한자 사전 원본 (libhangul 호환)
```

### 1.2 코드 규모

| 영역 | 파일 수 | 코드 행 | 바이트 |
|------|---------|---------|--------|
| 엔진 + 설정 + 상태 | 4 | ~1,970 | 62KB |
| 한글 조합 (`hangul/`) | 8 | ~3,100 | 144KB |
| 키스트로크 매핑 (`keystroke/`) | 4+9 JSON | ~620 | 59KB |
| 로깅 | 1 | 71 | 2KB |
| **합계** | **~26** | **~5,800** | **~267KB** |

### 1.3 의존 흐름

```mermaid
graph TD
    IE["InputEngine<br/><i>input_engine.rs</i>"]
    HIC["HangulInputContext<br/><i>input_context.rs</i>"]
    HC["HangulComposer<br/><i>composer.rs (trait)</i>"]
    HC2["HangulComposer2Bul<br/><i>composer_with_2bul.rs</i>"]
    HC3["HangulComposer3Bul<br/><i>composer_with_3bul.rs</i>"]
    HCH["HangulChar<br/><i>char.rs</i>"]
    JM["Jamo (Cho/Jung/Jong)<br/><i>jamo.rs</i>"]
    KM["KeyboardMap / EnglishKeymap<br/><i>keyboard_map.rs</i>"]
    JSON["JSON Keymaps<br/><i>keymap/*.json</i>"]
    KC["KeyCode / ModifierState<br/><i>keycode.rs</i>"]
    CFG["Config<br/><i>config.rs</i>"]
    HJ["HanjaDictionary<br/><i>hanja.rs</i>"]
    ST["Status<br/><i>status.rs</i>"]

    IE --> HIC
    IE --> KM
    IE --> KC
    IE --> CFG
    IE --> HJ
    IE --> ST
    HIC --> HC
    HC --> HC2
    HC --> HC3
    HC2 --> HCH
    HC3 --> HCH
    HCH --> JM
    KM --> JSON
    KM --> JM
```

---

## 2. InputEngine — 키 입력의 심장

### 2.1 구조체

```rust
pub struct InputEngine {
    input_category: InputCategory,          // 현재 모드 (Korean/English)
    korean_context: HangulInputContext,      // 한글 조합 세션
    commit_buffer: String,                  // 확정된 텍스트 버퍼
    preedit_cache: String,                  // 조합 중 텍스트 캐시
    keyboard_map: Option<HashMap<char, JamoEnum>>,  // 영문→자모 매핑
    english_keymap: EnglishKeymap,          // 영어 레이아웃 키맵
    english_layout: EnglishLayout,          // 영어 레이아웃 설정
    korean_layout: KoreanLayout,            // 한국어 레이아웃 설정
    toggle_keys: Vec<KeyCode>,             // 한/영 전환키 (설정 기반)
    hanja_dict: Arc<HanjaDictionary>,       // 한자 사전 (공유)
    hanja_user: Arc<HanjaUserIndex>,        // 한자 사용자 사전 층 (docs/dev/specs/HANJA_USERDICT_SPEC.md) — 코어(src/hanja/user_dict.rs)의 프로세스 전역 캐시 스냅샷. 새 팝업을 여는 한자키에서만 mtime 확인 후 갱신, 조회는 hanja_lookup.rs 의 hanja_search/hanja_contains 가 사용자→내장 병합 (후보 순서: 즐겨찾기 → 사용자 → 내장). 파일 없음 = 종전과 바이트 동일
    hanja_candidates: Vec<HanjaEntry>,      // 현재 한자 후보
    hanja_mode: bool,                       // 한자 선택 모드
    hanja_target: String,                   // 사전 키 = 팝업 헤더 = 즐겨찾기 키 (어절 가능 — "대한민국")
    // ── 한자 단어 입력 (docs/dev/specs/HANJA_WORD_SPEC.md) ──
    recent_syllables: String,               // 최근 확정 음절 버퍼 (앱에 커밋한 한글 완성 음절열, ≤17자)
    recent_mark: usize,                     // press_key 래퍼가 저장한 commit_buffer 길이 (델타 흡수 기준점)
    hanja_source: HanjaSource,              // Syllable(종전) / RecentWord / WordBuffer / Selection / SurroundingWord(대상③)
    hanja_committed_chars: u32,             // 확정 접두 길이 (RecentWord 만 > 0)
    hanja_recommit: String,                 // 취소 시 재커밋 = 진입 시 preedit 전체 (Selection "")
    hanja_commit_prefix: String,            // 확정 문자열 앞 (단어 모드 비일치 접두 / 선택 앞 공백)
    hanja_commit_suffix: String,            // 확정 문자열 뒤 (선택 뒤 공백)
    pending_hanja_replacement: Option<HanjaReplacement>, // 교체 페이로드 (take_hanja_replacement)
    hanja_output_format: HanjaOutputFormat, // config 캐시 (set_hanja_output_format 비파괴)
    hanja_word_replace_capable: bool,       // 호스트 능력 플래그 (기본 false — IMM32·capi 바이트 동일)
    surrounding_includes_preedit: bool,     // TSF 만 true(호스트 선언) — 접두 검증 prefix+pre 절 게이트(학습과 OR)
    surrounding_prefix_unverifiable: bool,  // 호스트 선언(키 한 번) — CUAS 조합-only 문서: 대상① 접두 대조 생략 (HANJA_WORD_SPEC §2.2.3 CUAS 예외, 기본 false)
    popup_reprocessed: bool,  // 이번 키에서 팝업이 미지원 키로 닫히고 그 키가 재처리됨 (press_key 시작에서 내림, 호스트 조회용)
    learned_includes_preedit: bool,         // 관측 학습: surrounding 이 preedit 포함 (두 보고 대조, FocusIn·재생성 해제) — prefix+pre 절 게이트
    learn_obs: Option<PreeditLearnObs>,     // 학습용 직전 보고(앞부분·preedit 끝 글자), 확정·리셋 시 비움
    surrounding_seen: bool,                 // set_surrounding_text 를 받은 적 있음 (빈 값 포함)
    // ── 대상③ 커서 주변 단어 (HANJA_WORD_SPEC v1.6 §2.4b, surrounding_word.rs) ──
    surrounding_caps: u32,                  // 클라이언트 능력 비트 (0x1 REPLACE · 0x2 SELECTION_RELIABLE · 0x4 POINTER_HINTS). 0 = v1.5 와 바이트 동일
    surrounding_stale: bool,                // 마지막 surrounding 보고 뒤 문서를 바꿀 사건(확정·통과 키·포인터 힌트)이 있었음
    selection_possible: bool,               // 선택 거부 플래그 (Shift+이동·Ctrl+A·드래그·PRIMARY 변경·FocusIn). SELECTION_RELIABLE 이면 무시
    selection_unknown_once: bool,           // "다음 한자키 한 번" 선택 불명 표시 (SetSurroundingText·FocusIn·비한자키 press_key 가 내림)
    surrounding_word_exhausted: bool,       // pull 경로 후보 소진 — 다음 키(또는 새 surrounding)에서 내려가고 폴백 키가 이모지를 연다
    hanja_sw_cands / hanja_sw_idx / hanja_sw_before / hanja_sw_after,  // 후보 목록(길이↓·등급·시작↑)·현재 위치·앞 a자/뒤 b자
}
```

**한자 단어 상태의 수명**

| 필드 | `reset()` | 엔진 재생성(`new` — 데몬 CreateContext·FocusOut·Reset) | `rebuild_korean_context` |
|---|---|---|---|
| `recent_syllables`·`hanja_source` 등 대상 필드·`pending_hanja_replacement` | 비움 | 기본값 | 버퍼만 비움 |
| `hanja_word_replace_capable`·`surrounding_includes_preedit` | 보존(호스트 속성) | false — 호스트가 생성 직후 다시 켠다 | 보존 |
| `surrounding_prefix_unverifiable` | 보존(호스트가 키마다 켜고 끈다 — TSF 한자키 경로가 `press_key` 직후 끈다) | false | 보존 |
| `popup_reprocessed` | 보존(다음 `press_key` 시작에서 내린다) | false | 보존 |
| `learned_includes_preedit` | 보존(앱·포커스 컨텍스트; 데몬 `Reset` 은 엔진 재생성이라 해제) · 관측 `learn_obs` 는 비움 | false (데몬 FocusIn 도 `clear_learned_includes_preedit` 로 해제) | 보존 |
| `surrounding_seen` | 보존(앱·포커스 컨텍스트 — `surrounding_*` 와 동일) | false | 보존 |
| `surrounding_caps`·`surrounding_stale`·`selection_possible`·`selection_unknown_once`·`surrounding_word_exhausted` | 보존(앱·포커스 컨텍스트) | false — 데몬이 `surrounding_word_carry()` / `restore_surrounding_word_carry()` 로 이월 | 보존 |
| `hanja_sw_*` (대상③ 후보·위치·a·b) | 비움 | 기본값 | 비움 |

**대상③ 공개 API** (`InputEngine`): `set_surrounding_word_caps` / `surrounding_word_caps` · `surrounding_hint(kind, keyval, state)` · `surrounding_word_focus_in()` · `surrounding_word_carry()` / `restore_surrounding_word_carry(c)` · `mark_surrounding_stale()`(낡음만) / `note_surrounding_commit()`(낡음 + 선택 플래그 해제) · 진단 `surrounding_stale()` / `selection_possible()` / `surrounding_word_span()`. 교체 페이로드 `HanjaReplacement` 는 `delete_after_chars`·`source`·`expect_text` 를 갖고, `source == SurroundingWord` 면 호스트가 `ReplaceSurroundingText(delete_chars, delete_after_chars, text, expect_text)` 로 내보낸다. `unim-capi` 영향 없음(능력 기본 0).
| `hanja_output_format` | 보존 | config 값 | config 재동기 |

`surrounding_seen` 계약(Q9(b), Wayland U4): `set_surrounding_text` 가 한 번이라도 불린 컨텍스트(빈 값·비밀번호 필드 포함)에서는 이후 surrounding 이 비어 있으면 대상① 접두 검증(`recent_prefix_verified`)을 **실패**로 보아 확정 접두가 있는 대상① 을 단음절로 퇴화시킨다. Wayland 프런트는 text-input 활성화 `Done` 에서 `SetSurroundingText("",0,0)` 마커를 보내 surrounding 미지원 앱을 이 경로에 태운다. 한 번도 받지 않은 컨텍스트(XIM 등)는 종전대로 검증을 생략한다. 엔진 재생성(데몬 FocusOut·Reset 은 `InputEngine::new`)은 플래그를 false 로 되돌리지만 버퍼도 함께 비므로 확정 접두 교체가 생기지 않고, 이후 프런트가 surrounding 을 다시 보내면 곧바로 true 가 된다.

### 2.2 InputResult — 7가지 결과 패턴

| 팩토리 메서드 | consumed | preedit_changed | commit_changed | 사용 시점 |
|--------------|----------|-----------------|----------------|-----------|
| `not_consumed()` | ✗ | ✗ | ✗ | 엔진이 처리하지 않음 → 앱으로 전달 |
| `consumed()` | ✓ | ✗ | ✗ | 키 소비만 (한/영 전환 등) |
| `preedit_updated()` | ✓ | ✓ | ✗ | 조합 중 갱신 (자모 입력, Backspace) |
| `committed()` | ✓ | ✓ | ✓ | 문자 확정 (음절 완성, Space 등) |
| `committed_passthrough()` | ✗ | ✓ | ✓ | 조합 커밋 + 키 통과 (Enter, Tab, Escape) |
| `hanja_candidates()` | ✓ | ✗ | ✗ | 한자 후보 준비됨 |
| `special_char_candidates()` | ✓ | ✗ | ✗ | 특수문자 후보 준비됨 (한자 없을 때) |

> [!IMPORTANT]
> `committed_passthrough()`는 UNIM의 핵심 설계 중 하나입니다.
> Enter/Tab/Escape 같은 특수키가 조합을 확정시키되, **키 자체는 애플리케이션에 전달**되어야 합니다.
> `consumed=false`이므로 프론트엔드는 커밋을 처리한 뒤 키를 그대로 애플리케이션에 전달합니다.

### 2.3 키 처리 파이프라인 (`press_key`)

`press_key` 는 래퍼다: 키 진입 시 `commit_buffer` 길이·팝업 활성·입력 카테고리를 저장하고 본 처리 `press_key_inner` 를 부른 뒤 `recent_track_after_key` 로 최근 확정 음절 버퍼를 갱신한다(단일 초크포인트 — HANJA_WORD_SPEC §2.2.1). `InputResult` 는 inner 결과 그대로다. 팝업 미지원 키 재처리 재귀는 `press_key_inner` 를 불러 래퍼가 1회만 돈다.

| 순서 | 조건 | 버퍼 |
|---|---|---|
| (0) | 비밀번호/PIN 필드 | 비움 (fail-closed) |
| (1)~(3) | `commit_buffer` 가 줄었음 / 팝업 중 키였음 / 한·영 카테고리가 바뀜 | 비움 |
| (4) | 커밋 델타 | 한글 완성 음절이면 push(상한 17, 초과 시 앞에서 버림), 그 외 문자면 비움 |
| (5) | 수정자 단독 키 | 유지 |
| | Ctrl/Alt/Super 조합 | 비움 |
| | 통과 키(`consumed=false`) | Backspace(조합 없음·커밋 없음)면 끝 1자 pop(선택 있으면 비움), 그 외 비움 |

래퍼 밖 훅: chord idle 만료 flush(`chord_idle_flush_pending`)가 새로 커밋한 음절을 흡수, `set_input_category` 실제 변경·`reset()`·`rebuild_korean_context`·팝업 취소 3종(`cancel_hanja`/`cancel_special_char`/`cancel_emoji_popup`)·비밀번호 진입이 비운다. `recent_push_char` 는 차단 중이면 push 대신 비운다(`pub` — 데몬의 AutoTypeFix 순방향 시드용).

```mermaid
flowchart TD
    START["press_key(keycode, modifier, config)<br/>= 래퍼 → press_key_inner → recent_track_after_key"]
    POPUP{"팝업 활성?"}
    SHRINK{"한자 팝업 + 한자키<br/>+ 대상①·2자 이상?"}
    HK{"Hanja 키?\n(설정: hanja_keys)"}
    IDLE{"preedit/조합 idle?"}
    SEL{"신뢰 가능한 신선한 선택이<br/>있고 사전 정확 일치 한글?"}
    MOD{"수정자 키만?<br/>(Shift/Ctrl/Alt 등)"}
    CTRL{"Ctrl/Alt/Super<br/>눌림?"}
    COMPOSE_CHECK{"조합 중?"}
    TOGGLE{"한/영 키?\n(설정: toggle_keys)"}
    CATEGORY{"input_category?"}
    KOREAN["process_korean_key()"]
    ENGLISH["process_english_key()"]
    
    START --> MOD
    MOD -->|Yes| NC["not_consumed()"]
    MOD -->|No| POPUP
    POPUP -->|Yes| SHRINK
    SHRINK -->|Yes| SH["target 접미 축소 → ShowHanja 재발행"]
    SHRINK -->|No| PK["process_popup_key()"]
    POPUP -->|No| TOGGLE
    TOGGLE -->|Yes| T1["toggle + consumed/committed()"]
    TOGGLE -->|No| CTRL
    CTRL -->|Yes| COMPOSE_CHECK
    COMPOSE_CHECK -->|"Yes → flush"| CM1["committed()"]
    COMPOSE_CHECK -->|No| NC
    CTRL -->|No| HK
    HK -->|"Yes (chord finalize + 델타 흡수)"| IDLE
    IDLE -->|"No (조합 중)"| HC["start_hanja_conversion()<br/>대상① 또는 종전(마지막 음절)"]
    IDLE -->|Yes| SEL
    SEL -->|Yes| HC2["대상② 한자 팝업"]
    SEL -->|"불일치·낡은 선택"| EMO["start_emoji_popup() (종전 idle)"]
    SEL -->|"선택 없음 (v1.6 개정안)"| CW{"대상③ 조건?<br/>능력·신선·거부 플래그 없음·커서가 걸친 사전 단어"}
    CW -->|Yes| HC3["대상③ 한자 팝업<br/>확정 = ReplaceSurroundingText(a,b)"]
    CW -->|No| EMO
    HK -->|No| CATEGORY
    CATEGORY -->|Korean| KOREAN
    CATEGORY -->|English| ENGLISH
```

> [!NOTE]
> 한자키 분기는 언어 분기 **직전**(POPUP_SPEC §9.2)에 있어 영문 모드에서도 동작한다. 불일치 선택에서 이모지로 폴백하는 것은 HANJA_WORD_SPEC Q8(a) — 사전에 정확히 있는 한글 선택만 한자 팝업이다. **(v1.6 개정안, 미구현)** 선택이 없으면 커서가 걸친 단어(대상③, HANJA_WORD_SPEC §2.4b)를 먼저 보고, 없을 때만 이모지다. 대상③ 을 위한 엔진 상태(`surrounding_stale`·`selection_possible`·`surrounding_word_exhausted`·능력 비트)는 컨텍스트 상태로 엔진 재생성에서 이월하고 FocusIn 에서 초기화한다.

### 2.4 한국어 키 처리 (`process_korean_key`)

```mermaid
flowchart TD
    K["process_korean_key(keycode, modifier)"]
    HANJA{"Hanja 키?\n(설정: hanja_keys)"}
    BS{"Backspace?"}
    ENTER{"Enter/Tab/<br/>Escape?"}
    SPACE{"Space?"}
    CHAR{"문자 키?<br/>(영어 키맵 조회)"}
    JAMO{"자모 매핑<br/>존재?"}
    SPECIAL{"Special 자모?"}
    COMPOSING{"조합 중?"}

    K --> HANJA
    HANJA -->|Yes| HC["start_hanja_conversion()"]
    HANJA -->|No| BS
    BS -->|Yes, 조합 중| PU["preedit_updated()"]
    BS -->|Yes, 미조합| NC["not_consumed()"]
    BS -->|No| ENTER
    ENTER -->|Yes, 조합 중| CP["committed_passthrough()"]
    ENTER -->|Yes, 미조합| NC
    ENTER -->|No| SPACE
    SPACE -->|Yes| CM["committed()"]
    SPACE -->|No| CHAR
    CHAR -->|Some(c)| JAMO
    CHAR -->|None, 조합 중| CP2["committed_passthrough()"]
    CHAR -->|None, 미조합| NC2["not_consumed()"]
    JAMO -->|Yes| SPECIAL
    JAMO -->|No| SYM["기호: flush + committed()"]
    SPECIAL -->|Yes| SYM2["Special 문자 커밋"]
    SPECIAL -->|No| PROC["process_jamo → preedit/committed"]
```

> [!NOTE]
> **CapsLock 처리 차이**: 한국어 모드에서는 CapsLock을 **무시**합니다.
> Shift만 적용되어 쌍자음(ㄲ, ㄸ 등)을 입력할 수 있습니다.
> 영어 모드에서는 `Shift XOR CapsLock` 로직으로 표준 대소문자 전환을 지원합니다.

### 2.5 영어 키 처리 (`process_english_key`)

```
1. lower_char = english_keymap.get_char(keycode, false)
2. is_alpha = lower_char가 알파벳?
3. shifted:
   → 알파벳: Shift XOR CapsLock (둘 다 켜면 소문자)
   → 숫자/기호: Shift만 적용
4. ch = english_keymap.get_char(keycode, shifted)
5. ch → commit_buffer → committed()
6. None → not_consumed()
```

### 2.6 레이아웃 핫스왑

```rust
pub fn set_korean_layout(&mut self, layout: KoreanLayout) {
    // 1. 조합 중이면 flush
    // 2. keyboard_map 재생성 (영어↔한국어 매핑)
    // 3. ComposerType 결정 (TwoBul/ThreeBul)
    // 4. HangulInputContext 재생성
}

pub fn set_english_layout(&mut self, layout: EnglishLayout) {
    // 1. 조합 중이면 flush
    // 2. keyboard_map 재생성
    // 3. english_keymap 재생성 (JSON 기반)
}
```

---

## 3. 설정 시스템 (`config.rs`)

### 3.1 구조 계층

파일은 JSON 이다(0.5.x 의 `config.yaml` 은 처음 읽을 때 한 번 옮긴다, `src/legacy_yaml.rs`). 아래는 계층을 짧게 보이려고 YAML 꼴로 적었다.

```yaml
# ~/.config/unim/config.json 의 계층
engine:
  default_category: Korean          # InputCategory
  mode_sharing: Global              # ModeSharingMode
  korean:
    layout: Dubeolsik               # KoreanLayout
  english:
    layout: Qwerty                  # EnglishLayout
  toggle_keys:                      # Vec<String>
    - Korean
    - RightAlt
  hanja_keys:                       # Vec<String>
    - Hanja
    - F9
  auto_typefix:                     # AutoTypeFixConfig
    enabled: true
    time_window_ms: 2000
    kor_syllable_threshold: 2
    eng_word_min_length: 3
    forward: true                   # 영→한 오타 교정 (ASCII 흐름 중 한글 음절 감지)
    reverse: true                   # 한→영 오타 교정 (한글 preedit 중 영단어 감지)
    suppress:                       # 교정을 억제하는 조건 (옛 평면 키는 읽을 때 옮김)
      english_word: true            # 사전에 있는 영단어면 교정 보류 (옛 skip_on_english_word)
      complete_syllable: true       # 이미 완성된 한글 음절이면 차단 (옛 skip_on_complete_syllable)
      rollback: true                # (4315dce) 롤백 관측 기반 Blacklist 자동 등록 (옛 rollback_detection)
    user_dict:
      enabled: true                 # 역방향 사용자 사전 (옛 user_dict_enabled)
    tentative_expiry_hours: 1       # (4315dce, aeab5f5) Tentative 엔트리 Inactive 전환까지의 시간
    observation_timeout_secs: 10    # (aeab5f5) 롤백 관측 pending flag 유지 시간(초)
```

```rust
pub struct Config {
    pub engine: EngineConfig,       // config_path, last_mtime 포함
}

pub struct EngineConfig {
    pub default_category: InputCategory,
    pub mode_sharing: ModeSharingMode,
    pub korean: KoreanConfig,       // { layout: KoreanLayout }
    pub english: EnglishConfig,     // { layout: EnglishLayout }
    pub toggle_keys: Vec<String>,   // 한/영 전환키 목록 (기본: ["Korean", "RightAlt"])
    pub hanja_keys: Vec<String>,    // 한자/특수문자키 목록 (기본: ["Hanja", "F9"])
    pub auto_typefix: AutoTypeFixConfig,  // 자동 오타 교정 설정 (§3.1.1)
}
```

#### 3.1.1 `AutoTypeFixConfig`

자동 오타 교정(AutoTypeFix) 서브 구조. 범위 상수는 `config.rs`의
`AUTO_TYPEFIX_*_MIN/MAX`로 노출되며 `Config::clamp_ranges()`가
로드/세트 시점에 강제한다.

| 필드 | 타입 | 기본값 | 범위 | 역할 |
|------|------|-------|------|------|
| `enabled` | bool | true | — | 마스터 스위치 |
| `method` | `model`·`rules` | `model` | — | 낱말의 언어를 가리는 방법. `model` 은 모델 교정(판정 모델 `src/lang_judge/`), `rules` 는 규칙 교정(아래 음절 수·단어 길이·사전 조건) |
| `keyless` | bool | false | — | 한/영 키 없이 쓰기. Space 로 낱말이 끝날 때마다 지금 상태와 상관없이 더 그럴듯한 쪽으로 맞춘다. 켜면 `method`·`forward`·`reverse` 와 상관없이 판정 모델로 두 방향을 모두 맞춘다 |
| `time_window_ms` | u32 | 2000 | 500..=5000 | 키 입력 버퍼 유지 시간(ms) |
| `kor_syllable_threshold` | u8 | 2 | 1..=6 | forward 트리거 최소 한글 음절 수 |
| `eng_word_min_length` | u8 | 3 | 2..=8 | reverse 트리거 최소 영단어 길이 |
| `forward` | bool | true | — | 영→한 교정 활성 (영어 모드인데 한글로 변환되는 ASCII 흐름 감지) |
| `reverse` | bool | true | — | 한→영 교정 활성 (한글 모드 preedit이 사전상 영단어일 때) |
| `suppress.english_word` | bool | true | — | forward에서 한글 변환 결과를 영어 사전에 질의해 매치되면 보류 (옛 키 `skip_on_english_word`) |
| `suppress.complete_syllable` | bool | true | — | 이미 완성된 한글 음절이 있으면 트리거 차단. 4글자 이하 영단어는 글쇠가 온전한 한글로 읽히거나 낱말 앞부분을 모르면 차단 (옛 키 `skip_on_complete_syllable`) |
| `suppress.rollback` | bool | true | — | 개인 학습. 되돌린 낱말을 Blacklist 에 자동 등록 (옛 키 `rollback_detection`) |
| `user_dict.enabled` | bool | true | — | 역방향 사용자 사전 사용 (옛 키 `user_dict_enabled`) |
| `tentative_expiry_hours` | u16 | 1 | 1..=12 | **(4315dce, aeab5f5)** Tentative 엔트리의 Inactive 자동 전환 시간. 초기 구현에서 `tentative_expiry_days`(1..=90)였으나 aeab5f5에서 `hours`/1..=12로 개명·축소. 레코드는 보존, 억제 효과만 해제 |
| `observation_timeout_secs` | u8 | 10 | 5..=15 | **(aeab5f5)** 롤백 관측 pending flag 유지 시간(초). BS/모드 전환 관찰이 이 시간 내에 재시도로 이어져야 Tentative 등록 |

> [!NOTE]
> `kor_syllable_threshold`·`eng_word_min_length`·`suppress.english_word`·`suppress.complete_syllable` 은 `rules` 에서만 쓴다.
> 억제 단어, 역방향 사용자 사전, 시간 창, 되돌림 관찰은 두 방법에 모두 적용된다.

> [!NOTE]
> `forward`/`reverse` 방향 판정의 IME 관측 관점은
> [`IME_BEHAVIOR.md §9`](../../../../docs/dev/architecture/IME_BEHAVIOR.md#9-autotypefix-억제-사전-blacklist--ime-레벨-관측-동작)을 참조한다.

### 3.2 열거형 정의

#### InputCategory

| 값 | 설명 |
|----|------|
| `Korean` (기본) | 한국어 입력 모드 |
| `English` | 영어 입력 모드 |

#### ModeSharingMode

| 값 | 설명 |
|----|------|
| `Global` (기본) | 모든 컨텍스트가 동일한 모드 공유 |
| `PerApp` | 각 InputContext가 독립 모드 유지 |
| `PerWindow` | 각 창이 독립 모드 유지 |

#### KoreanLayout

| 값 | repr | 세벌식? | 설명 |
|----|------|---------|------|
| `Dubeolsik` (기본) | 0 | ✗ | 두벌식 표준 |
| `Sebeolsik390` | 1 | ✓ | 세벌식 390 |
| `Sebeolsik391` | 2 | ✓ | 세벌식 최종 |
| `SebeolsikNoShift` | 3 | ✓ | 세벌식 순아래 |

#### EnglishLayout

| 값 | repr | keymap 파일 | 설명 |
|----|------|-------------|------|
| `Qwerty` (기본) | 0 | `en_qwerty` | 표준 QWERTY |
| `Dvorak` | 1 | `en_dvorak` | Dvorak |
| `Colemak` | 2 | `en_colemak` | Colemak |
| `ColemakDh` | 3 | `en_colemak_dh` | Colemak-DH (인체공학 개선) |
| `Workman` | 4 | `en_workman` | Workman |

#### HanjaOutputFormat

`config.engine.korean.hanja_output_format` — 한자 팝업 확정 문자열 서식(단음절·단어 공통, `select_hanja` 한 곳에서 조립). 괄호는 반각 `(` `)`.

| 값 | repr | 출력 | 설명 |
|----|------|------|------|
| `Hanja` (기본) | 0 | `漢字` | 종전 동작 |
| `HangulHanja` | 1 | `한자(漢字)` | 한글 뒤 괄호 한자 |
| `HanjaHangul` | 2 | `漢字(한자)` | 한자 뒤 괄호 한글 |

### 3.3 설정 관리 메서드

| 메서드 | 기능 |
|--------|------|
| `Config::new()` | 기본값 생성 |
| `Config::default_config_path()` | `~/.config/unim/config.json` |
| `Config::load_from_default_path()` | 파일 로드 (없으면 기본값 + 파일 생성) |
| `Config::save_to_default_path()` | 파일 저장 |
| `Config::reload_if_changed()` | 파일 수정 시간 비교, 변경 시 리로드 (Throttling) |
| `Config::ensure_config_file()` | 파일 없으면 기본값으로 생성 |

> [!NOTE]
> `reload_if_changed()`는 **매 키 입력마다** 호출되므로, 파일 시스템 접근을 최소화하기 위해
> 내부적으로 `last_mtime` 캐시와 비교하여 실제 변경 시에만 파싱합니다.

---

## 4. 한글 조합 서브시스템 (`hangul/`)

### 4.1 계층 설계 — Strategy 패턴

```
                  ┌─────────────────────────────┐
                  │    HangulComposer (trait)    │
                  │                             │
                  │  add_jamo() → Option<char>   │
                  │  remove_jamo()               │
                  │  compose_korean()            │
                  │  force_compose_korean()      │
                  │  is_compose()                │
                  │  compose_cho/jung/jong()     │
                  └──────────┬──────────────────┘
                             │ impl
              ┌──────────────┴──────────────┐
              │                             │
    ┌─────────┴─────────┐        ┌─────────┴─────────┐
    │ HangulComposer2Bul│        │ HangulComposer3Bul│
    │                   │        │                   │
    │ • 도깨비불 현상   │        │ • 초/중/종 분리키 │
    │ • 초→종 자동변환  │        │ • 초성 조합       │
    │ • 겹받침 분리     │        │ • 순서 위반 감지  │
    └─────────┬─────────┘        └─────────┬─────────┘
              │ delegate                   │ delegate
              └──────────┬─────────────────┘
                         │
               ┌─────────┴─────────┐
               │ BaseHangulComposer │
               │                   │
               │ • jamo_queue      │
               │ • combined_jamo   │
               │ • current_korean  │
               │ • last_jamo_queue │
               └─────────┬─────────┘
                         │ uses
               ┌─────────┴─────────┐
               │    HangulChar     │
               │                   │
               │ • cho/jung/jong   │
               │ • to_syllable()   │
               │ • 유니코드 연산   │
               └───────────────────┘
```

### 4.2 HangulInputContext — 조합 세션 관리

```rust
pub struct HangulInputContext {
    composer_type: ComposerType,         // TwoBul / ThreeBul
    composer: Box<dyn HangulComposer>,   // 동적 디스패치
    preedit: String,                     // 현재 조합 중 문자열
    committed: String,                   // 확정된 문자열
}
```

#### 주요 메서드

| 메서드 | 설명 |
|--------|------|
| `process_jamo(jamo)` | 자모 입력 → 조합 → preedit/committed 갱신 |
| `backspace()` | 마지막 자모 제거 |
| `commit()` | 현재 조합 강제 확정 |
| `get_preedit()` / `get_committed()` | 버퍼 조회 |
| `is_composing()` | 조합 중 여부 |
| `set_composer_type()` | 조합기 전환 (조합 중이면 먼저 확정) |

#### 조합 흐름 예시 (두벌식: "한글" 입력)

| 입력 | jamo_queue | preedit | committed | 설명 |
|------|-----------|---------|-----------|------|
| ㅎ | [Cho(H)] | ㅎ | | 초성 입력 |
| ㅏ | [Cho(H), Jung(A)] | 하 | | 중성 결합 → 음절 |
| ㄴ | [Cho(H), Jung(A), Jong(N)] | 한 | | 종성 결합 |
| ㄱ | [Cho(G)] | ㄱ | 한 | 도깨비불: "한" 확정, "ㄱ" 새 음절 |
| ㅡ | [Cho(G), Jung(Eu)] | 그 | 한 | 중성 결합 |
| ㄹ | [Cho(G), Jung(Eu), Jong(R)] | 글 | 한 | 종성 결합 |

### 4.3 도깨비불 현상 (두벌식 핵심)

한국어 두벌식 입력의 가장 중요한 특성은 **도깨비불 현상**입니다.

```
"한" + 'ㄱ' (초성) 입력 시:
  ↓
  종성 ㄴ과 구별 불가 (두벌식에서는 초성과 종성이 같은 키)
  ↓
  "한ㄱ"으로 일단 조합 유지
  ↓
  다음 입력이 중성이면: "한" 확정 + "ㄱ"을 새 음절의 초성으로 분리
  다음 입력이 초성이면: 겹받침 가능 여부 확인 → 불가능하면 새 음절
```

```rust
// composer_with_2bul.rs
fn handle_dokkaebi_effect(&mut self, jamo: JamoEnum) -> Option<Option<char>> {
    // 종성 다음에 중성이 입력되면:
    // 1. 마지막 종성을 큐에서 pop
    // 2. 현재까지의 글자를 force_compose → 완성 char 반환
    // 3. 제거된 종성을 Cho로 변환 → 새 글자의 초성으로 push
}
```

### 4.4 세벌식 규칙 위반 감지

세벌식은 초성/중성/종성이 물리적으로 다른 키에 할당되므로 도깨비불 현상이 없습니다.
대신 **입력 순서 위반**을 감지하여 새 음절을 시작합니다:

| 위반 유형 | 큐 상태 | 입력 | 동작 |
|-----------|---------|------|------|
| `ChoWithoutJung` | 초+중 없음 | 초성 | 이전 확정, 새 음절 |
| `JongWithoutJung` | 중 없음 | 종성 | 개별 자모 출력 |
| `ChoAfterJungOrJong` | 중 또는 종 있음 | 초성 | 이전 확정, 새 음절 |
| `JungAfterJong` | 종 있음 | 중성 | 이전 확정, 새 음절 |

### 4.5 자모 조합 규칙

#### 중성 조합 (2벌/3벌 공통)

| 첫째 | 둘째 | 결과 | 예 |
|------|------|------|----|
| ㅗ | ㅏ | ㅘ | 화 |
| ㅗ | ㅐ | ㅙ | 왜 |
| ㅗ | ㅣ | ㅚ | 외 |
| ㅜ | ㅓ | ㅝ | 원 |
| ㅜ | ㅔ | ㅞ | 웬 |
| ㅜ | ㅣ | ㅟ | 위 |
| ㅡ | ㅣ | ㅢ | 의 |

#### 종성 조합

| 첫째 | 둘째 | 결과 | 예 |
|------|------|------|----|
| ㄱ | ㅅ | ㄳ | 삯 |
| ㄴ | ㅈ | ㄵ | 않 |
| ㄴ | ㅎ | ㄶ | 많 |
| ㄹ | ㄱ | ㄺ | 읽 |
| ㄹ | ㅁ | ㄻ | 삶 |
| ㄹ | ㅂ | ㄼ | 밟 |
| ㄹ | ㅅ | ㄽ | — |
| ㄹ | ㅌ | ㄾ | — |
| ㄹ | ㅍ | ㄿ | — |
| ㄹ | ㅎ | ㅀ | — |
| ㅂ | ㅅ | ㅄ | 없 |
| ㅅ | ㅅ | ㅆ | 있 |

### 4.6 HangulChar — 유니코드 음절 연산

유니코드 한글 음절 계산 공식:

```
음절 코드 = 0xAC00 + (초성 × 21 + 중성) × 28 + 종성
```

| 상수 | 값 | 의미 |
|------|-----|------|
| `SYLLABLE_BASE` | 0xAC00 | 한글 음절 시작점 ('가') |
| `CHOSEONG_NUMBER` | 19 | 초성 개수 |
| `JUNGSEONG_NUMBER` | 21 | 중성 개수 |
| `JONGSEONG_NUMBER` | 28 | 종성 개수 (받침 없음 포함) |
| `SYLLABLE_NUMBER` | 11,172 | 총 음절 수 |

```rust
impl HangulChar {
    pub fn to_syllable(&self) -> Option<char> {
        // 초성 + 중성이 최소 조건
        let cho = self.cho?;
        let jung = self.jung?;
        let jong = self.jong.unwrap_or_default();  // 0 = 받침 없음
        
        let code = SYLLABLE_BASE
            + (cho as u32) * JUNGSEONG_NUMBER * JONGSEONG_NUMBER
            + (jung as u32) * JONGSEONG_NUMBER
            + (jong as u32);
        
        char::from_u32(code)
    }
}
```

### 4.7 자모 열거형 (`jamo.rs`)

```rust
pub enum JamoEnum {
    Cho(Cho),           // 초성 (19종)
    Jung(Jung),         // 중성 (21종)
    Jong(Jong),         // 종성 (27종 + None)
    Special(char),      // 비-한글 특수문자 (세벌식 레이아웃 전용)
}
```

#### Cho (초성) — 19개

| 값 | 문자 | 값 | 문자 | 값 | 문자 |
|----|------|----|------|----|------|
| G | ㄱ | SsG | ㄲ | N | ㄴ |
| D | ㄷ | SsD | ㄸ | R | ㄹ |
| M | ㅁ | B | ㅂ | SsB | ㅃ |
| S | ㅅ | SsS | ㅆ | — | ㅇ |
| J | ㅈ | SsJ | ㅉ | Ch | ㅊ |
| K | ㅋ | T | ㅌ | P | ㅍ |
| H | ㅎ | | | | |

#### Jung (중성) — 21개 / Jong (종성) — 27개

(초성→종성 변환 테이블 포함, 겹받침 정의)

---

## 5. 키보드 레이아웃 매핑 (`keystroke/`)

### 5.1 JSON 키맵 구조

모든 키맵은 **빌드 시 `include_str!()`로 바이너리에 임베드**됩니다.

```json
// en_qwerty.json (예시)
{
  "q": "q", "Q": "Q",
  "w": "w", "W": "W",
  // ...
}

// ko_2bulstd.json (예시)  
{
  "q": "ㅂ", "Q": "ㅃ",
  "w": "ㅈ", "W": "ㅉ",
  // ...
}
```

### 5.2 매핑 생성 흐름

```
영어 JSON + 한글 JSON → KeyboardMap::create_keyboard_map_from_str()
                        → HashMap<char, JamoEnum>
```

핵심: **영어 키맵의 출력 문자를 키로, 한글 키맵의 출력 자모를 값으로** 매핑합니다.

예시 (QWERTY + 두벌식):

| QWERTY 출력 | 두벌식 출력 | 결과 매핑 |
|------------|-----------|----------|
| `q` → `q` | `q` → `ㅂ` | `'q' → Cho(Bieup)` |
| `Q` → `Q` | `Q` → `ㅃ` | `'Q' → Cho(SsangBieup)` |

이렇게 하면 Dvorak 등 **다른 영어 레이아웃**에서도 한글 매핑이 자연스럽게 동작합니다.

### 5.3 EnglishKeymap

```rust
pub struct EnglishKeymap {
    normal: HashMap<KeyCode, char>,   // 일반 키 → 문자
    shifted: HashMap<KeyCode, char>,  // Shift + 키 → 문자
}

impl EnglishKeymap {
    pub fn from_json(json: &str) -> Self;
    pub fn get_char(&self, keycode: KeyCode, shifted: bool) -> Option<char>;
}
```

---

## 6. 키코드 추상화 (`keycode.rs`)

### 6.1 KeyCode 열거형

물리적 키보드 키를 프론트엔드 독립적으로 추상화합니다.

```rust
#[repr(u16)]
pub enum KeyCode {
    // 알파벳 (A=0x04 ~ Z=0x1D) — USB HID 기준
    A = 0x04, B = 0x05, ..., Z = 0x1D,
    
    // 숫자 (Num1=0x1E ~ Num0=0x27)
    Num1 = 0x1E, ..., Num0 = 0x27,
    
    // 기능키
    Enter = 0x28, Escape = 0x29, Backspace = 0x2A,
    Tab = 0x2B, Space = 0x2C,
    
    // 기호
    Minus = 0x2D, Equal = 0x2E, ...
    
    // 한국어 전용
    Korean = 0x90,  // 한/영 전환
    Hanja = 0x91,   // 한자 변환
    
    // 수정자
    LeftControl = 0xE0, LeftShift = 0xE1, ...
    
    Unknown = 0xFFFF,
}
```

### 6.2 변환 메서드

| 메서드 | 입력 | 설명 |
|--------|------|------|
| `from_evdev_keycode(code)` | evdev keycode | Wayland/XIM 프론트엔드용 |
| `from_x11_keycode(code)` | X11 keycode (evdev+8) | GTK/Qt 프론트엔드용 |
| `name()` | — | KeyCode → 문자열 이름 (예: `"Korean"`, `"F9"`) |
| `from_name(name)` | 문자열 | 이름 → KeyCode (설정 파싱용) |
| `to_char()` | — | 일반 문자 (Shift 없음) |
| `to_shifted_char()` | — | Shift 포함 문자 |
| `is_character_key()` | — | 문자 입력 키 여부 |
| `is_modifier()` | — | 수정자 키 여부 |
| `is_alpha()` | — | 알파벳(A-Z) 여부 |

### 6.3 ModifierState

```rust
#[repr(C)]
pub struct ModifierState {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub super_key: bool,
    pub caps_lock: bool,
}
```

| 메서드 | 설명 |
|--------|------|
| `from_x11_mask(mask)` | X11/GDK 수정자 비트마스크 변환 |
| `is_empty()` | 수정자 없음 |
| `is_shift_only()` | Shift만 눌림 |

---

## 7. 한자 변환 시스템

### 7.1 사전 데이터

```rust
const HANJA_DATA: &str = include_str!("../data/hanja.txt");
```

- **출처**: libhangul 호환 형식
- **형식**: `한글:한자:뜻풀이` (줄 단위)
- **저장**: `HashMap<String, Vec<HanjaEntry>>` — 한글 발음을 키로 한자 목록 검색
- **임베딩**: 빌드 시 바이너리에 포함 (런타임 파일 의존 없음)

### 7.2 검색 인터페이스

```rust
pub struct HanjaDictionary {
    entries: HashMap<String, Vec<HanjaEntry>>,
}

pub struct HanjaEntry {
    pub hangul: String,     // 한글 발음 (검색 키)
    pub hanja: String,      // 한자 문자열
    pub meaning: String,    // 뜻풀이
}
```

| 메서드 | 설명 |
|--------|------|
| `search("가")` | 발음으로 전체 검색 |
| `contains("대한민국")` | 키 존재 여부 (Vec 복제 없음 — 대상 탐색용) |
| `display_meaning(entry)` | 표시용 뜻 — 다음절 항목은 글자별 뜻 합성(`나라 국 · 집 가`) |
| `search_last_syllable("대한민국")` | 마지막 음절("국")로 검색 |
| `entry_count()` | 총 항목 수 |
| `key_count()` | 고유 발음 키 수 |

### 7.3 엔진 레벨 한자 흐름

```
1. 한자 키 (설정: hanja_keys) → start_hanja_conversion()
2. resolve_hanja_target() 로 대상 결정 (HANJA_WORD_SPEC §2.2~§2.4)
   - 조합 중: pool = 최근 확정 음절 버퍼 + preedit (단어 모드는 preedit 만)의
     최장 사전 접미(2~18자). 버퍼 글자를 포함하면 RecentWord(확정 접두 N>0, 접두 검증 필수,
     hanja_word_replace_capable 일 때만), preedit 안이면 WordBuffer(앞 preedit = 커밋 접두).
     일치 없으면 종전(마지막 음절 — Syllable, 단어 모드는 접두 보존).
   - idle: 앱 선택 영역(selection_span — 오프셋 초과·a≥b 는 거부, 클램프 금지)이 앞뒤 공백
     제외 전부 완성 음절·18자 이하·사전 정확 일치면 Selection(공백은 커밋 접두/접미).
     (능력 선언 컨텍스트에서는 낡은 선택 스냅샷을 쓰지 않는다.)
   - idle + 선택 없음: 대상③ — 커서가 걸친 한글 구간의 사전 일치 후보를 길이↓·등급(커서에서
     끝남 0 / 시작 1 / 가로지름 2)·시작↑ 로 정렬(`SurroundingWord`, 능력 `REPLACE` ∧
     (`SELECTION_RELIABLE` ∨ `POINTER_HINTS`) · 신선 · 선택 거부 플래그 없음 · 커서≠0).
3. hanja_search(target) → 후보 리스트 (사용자 사전 → 내장, 즐겨찾기 우선 stable sort — HANJA_USERDICT_SPEC §3)
4. hanja_mode = true, 대상 필드 저장, ShowHanja(뜻은 display_meaning)
5. InputResult::hanja_candidates() 반환
6. (프론트엔드가 팝업 표시)
7. select_hanja(index) → 커밋 접두 + 서식(target, 한자) + 커밋 접미
   - RecentWord: 교체 페이로드 HanjaReplacement{delete_chars, preedit_chars, text} 를 남기고
     commit_buffer 에는 넣지 않는다 → preedit_updated() (호스트가 take_hanja_replacement 로
     드레인해 AutoTypefixApply(delete_chars, text, "") 로 발행)
   - SurroundingWord: 페이로드 {delete_chars=a, delete_after_chars=b, source, expect_text=target} 를
     남기고 commit_buffer 에는 넣지 않는다 → consumed() (호스트가 ReplaceSurroundingText 로 발행)
   - 그 외: commit_buffer 에 push → committed()
8. 취소(Escape·미지원 키) → hanja_cancel_text()(= 진입 시 preedit 전체, Selection 은 "") 재커밋
   → cancel_hanja() → 모드 해제
9a. 대상③ 팝업 중 한자키 재타 → 다음 후보(`cycle_surrounding_word`). 마지막 후보 다음은 재커밋 없이 닫고 push 는 곧바로 이모지, pull 은 `surrounding_word_exhausted` 를 세워 같은 키의 폴백 `ProcessKey` 가 이모지를 연다
9. 팝업 중 한자키 재타 → 대상① target 접미 축소(사전에 있는 더 짧은 접미, 최종 1자). push(`press_key` 팝업 분기)·pull(`start_hanja_conversion` 재호출 — Qt·GTK4·GTK3 X11·XIM) 두 경로 모두. 한 키가 두 경로를 다 타지 않으므로 이중 축소는 없다
```

**불변식**: 다음절 일치 없음 ∧ 서식 `Hanja` ∧ preedit 1자 ⇒ `InputResult`·`commit_buffer`·`get_hanja_target()` 이 종전과 바이트 동일. `hanja_word_replace_capable` 기본 false 라 IMM32·`unim-capi`(`unim_engine_set_hanja_word_replace_capable` 로만 켤 수 있음)는 버퍼 포함 접미를 채택하지 않는다.

**비밀번호 게이트**: `set_content_purpose` 차단 분기 **첫 줄**(`flush_preedit` 앞)에서 버퍼·surrounding 3필드를 비우고, 팝업이 열려 있으면 재커밋 없이 닫는다(`HidePopup` 대기). pull 경로(`GetHanjaCandidates`)는 `resolve_hanja_target` 첫머리에서 차단. 로그에는 target 길이만 남긴다.

> [!IMPORTANT]
> `HanjaDictionary`는 `Arc<>`로 래핑되어 **여러 InputEngine 인스턴스 간 공유**됩니다.
> 사전 파싱은 비용이 크므로 한 번만 수행합니다.

---

## 8. 특수문자 변환 시스템 (`hangul/special_chars.rs`)

### 8.1 개요

한자 후보가 없을 때 **자모(초성) 기반 특수문자** 후보를 제공합니다.
한자 키(F9)로 트리거되며, 조합 중인 자모에 매핑된 특수문자 테이블을 반환합니다.

### 8.2 데이터 구조

```rust
/// 특수문자 카테고리 (자모별)
struct SpecialCharCategory {
    key: char,              // 자모 문자 ('ㄱ', 'ㄴ', ...)
    top_row: &'static str,  // 열 헤더 라벨 (9자, 논리 문자 기준)
    chars: &'static [&'static str],  // 특수문자 배열
}
```

> [!NOTE]
> `top_row`는 **논리 문자 기준**입니다 (드보락: `',.PYFGCR`, 콜맥: `QWFPGJLUY`, QWERTY: `QWERTYUIO`).
> 프론트엔드 팝업에서는 열 헤더 **표시**에 사용되고, 열 점프 **키 매칭**은 항상 물리 키 `"qwertyuio"`로 수행합니다.
> `config.rs`의 `EnglishLayout::top_row_labels()` 메서드가 레이아웃별 문자열을 반환합니다.

### 8.3 API

| 함수 | 반환 | 설명 |
|------|------|------|
| `get_special_chars(jamo)` | `Option<(&str, &[&str])>` | `(top_row, chars[])` 반환 |
| `get_special_chars_for_target(target)` | `Option<(&str, Vec<String>)>` | 문자열 기반 조회 (DBus용) |

### 8.4 자모별 특수문자 매핑

| 자모 | top_row | 문자 예시 | 총 개수 |
|------|---------|-----------|---------|
| ㄱ | `QWERTYUIO` | `$`, `%`, `₩`, `°F`, `‰`, `µℓ`, kℓ, mm, ... | ~162 |
| ㄴ | (카테고리별) | 숫자 부호, 분수, 로마 숫자 등 | 카테고리별 |
| ... | ... | ... | ... |

### 8.5 팝업 그리드 배치

```
         Q    W    E    R    T    Y    U    I    O    ← top_row (열 헤더)
    1    $    %    ₩    °F   ‰    µℓ   kℓ   mm   mg   ← row 0
    2    ...                                           ← row 1
    ...
    9    ...                                           ← row 8
```

- **최대 9열 × 9행 = 81문자/페이지** (`PAGE_SIZE = 81`)
- 81개 초과 시 **페이지 분할** (Tab/Shift+Tab으로 이동)
- 배치 순서: **열 우선** (col 0의 row 0~8 → col 1의 row 0~8 → ...)

---

## 8A. AutoTypeFix 억제 사전 (Blacklist)

자동 오타 교정이 **특정 ASCII 입력에 대해서만** 작동하지 않도록 사용자별
억제 사전을 운영한다. 롤백 관측(재시도 순간 등록) 기반 자동 학습과 GUI 수동
관리를 동시에 제공한다.

### 8A.1 파일 및 구현

| 항목 | 값 |
|------|---|
| 사용자 파일 | `~/.config/unim/typefix-blacklist.json` |
| 구현 모듈 | `src/typefix_blacklist.rs` |
| 핵심 타입 | `TypefixBlacklist`, `BlacklistEntry`, `EntryState` |
| 설정 원본 | [`AutoTypeFixConfig` §3.1.1](#311-autotypefixconfig) (`suppress.rollback`, `tentative_expiry_hours`, `observation_timeout_secs`) |
| 등록 관측 절차 | [`IME_BEHAVIOR.md §9`](../../../../docs/dev/architecture/IME_BEHAVIOR.md#9-autotypefix-억제-사전-blacklist--ime-레벨-관측-동작) |

### 8A.2 엔트리 상태 (3상태 머신)

```text
        (retrigger 관측)              (GUI Confirm)
  none ───────────────▶ Tentative ──────────────▶ Confirmed
                           │  ▲                       │
    (expiry_hours 경과)    │  │ (GUI Reactivate)      │ (GUI Deactivate)
                           ▼  │                       ▼
                        Inactive ◀─────────────────────
                           ▲
                           │ (GUI Remove는 레코드 자체 삭제)
```

| 상태 | 의미 | 억제 효과 |
|------|------|---------|
| `Tentative` | 롤백 관측 + 재시도로 자동 등록된 임시 엔트리 | 있음 |
| `Confirmed` | 사용자가 GUI에서 Confirm 버튼으로 확정한 엔트리 | 있음 |
| `Inactive` | 만료·수동 비활성화된 엔트리 (레코드 보존, 감사용) | 없음 |

### 8A.3 등록 시점

**되돌리기로 등록.** Ctrl+Z 나 Backspace 로 교정을 되돌리면(`src/auto_typefix/undo.rs` `FixUndo`) 그 낱말이 끝날 때 낱말 전체를
Tentative 로 등록한다(`LearningWord`). 교정이 난 앞부분만 적으면 그렇게 시작하는 다른 낱말까지 막힌다(`dks`=안 이 `안녕`·`안에` 등을
막았다). 치는 중인 글이 등록한 낱말의 앞부분이면 갈라질 때까지 판정을 미룬다(`may_become_suppressed`).

Backspace 는 다음 한 번이 교정된 글까지 지우게 될 때 지우는 대신 되돌린다. 교정 뒤 15번(`BACKSPACE_UNDO_LIMIT`)까지이고, 누르고 있는
Backspace(반복 표시나 80ms 안)·10초 넘는 쉼·클릭·커서 이동 뒤에는 되돌리지 않는다. 한/영 상태도 교정 전으로 돌린다.

모델 교정은 되돌린 횟수(`times_undone`, 많아도 3)만큼 문턱을 올린다. 억제가 풀린(Inactive) 기록도 센다.

**재시도로 등록.** 지우고 한/영을 바꿔 다시 친 경우다.

초기 구현(4315dce)은 롤백 시점 즉시 등록이었으나, aeab5f5에서
**동일 ASCII의 두 번째 AutoTypeFix 트리거 시점**으로 변경되었다.
이유: 롤백 단독은 모드 오전환 등 오탐 가능성이 있고, 재시도는 사용자 의도
("또 교정당했다")의 강력한 증거다.

1. 1차 교정 수행 (forward 또는 reverse) → `RecentCorrection` 기록
   - forward: `ascii = fix.original` (ASCII 원문)
   - reverse: `ascii = fix.corrected` (영단어)
2. BS(`corrected_len`만큼) 또는 모드 전환 관찰 → `pending=true` 플래그
   - forward 게이트: **BS AND 모드 전환**
   - reverse 게이트: **BS OR 모드 전환** (reverse는 `clear_preedit=true`로
     후속 BS가 engine_worker에 전달되지 않아 AND가 구조적 도달 불가)
3. `observation_timeout_secs`(기본 10초) 내 동일 ASCII가 재차
   AutoTypeFix 트리거 → Tentative 등록 + **해당 재시도 억제** (한 번에 종결)
4. 사용자가 GUI에서 Confirm → Confirmed
5. Tentative는 `tentative_expiry_hours`(기본 1시간) 경과 시 Inactive로 플립.
   레코드는 보존되어 GUI에서 Reactivate 가능

### 8A.4 조회 경로

`check_forward` / `check_reverse` 진입부에서 Blacklist 조회:

- forward: ASCII 키로 `is_suppressed(ascii)` 질의
- reverse: 영단어(eng_to_kor 이전의 `corrected`)로 질의
- `Confirmed` / `Tentative` 매치 시 즉시 억제 (교정 미발화)

### 8A.5 핫리로드

데몬은 `typefix-blacklist.json`의 mtime을 주기적으로 감시하여 변경 시
in-memory 사본을 자동 리로드한다. 외부 편집·GUI 수정 모두 즉시 반영된다.

### 8A.6 GUI 표시 규칙 (참고)

GUI(`unim-gui-gtk`)의 "억제 단어" 페이지는 방향별로 행 라벨을 다르게 표시한다:

| 방향 | 제목 | 부제 |
|------|------|------|
| forward | ASCII 원문 | 한글 변환 결과 |
| reverse | 한글 자모 (사용자가 실제 본 것) | 커밋된 영단어 ASCII |

자세한 GUI 동작은 `unim-gui-gtk/src/settings_dialog.rs` 참조.

---

## 9. 상태 파일 공유 (`status.rs`)

```
~/.cache/unim/status
```

| 내용 | 의미 |
|------|------|
| `korean\n` | 한국어 모드 |
| `english\n` | 영어 모드 |

- **목적**: 인디케이터(트레이 아이콘) 등 외부 프로그램이 현재 입력 모드를 알 수 있도록 합니다.
- **업데이트 시점**: `toggle_input_category()`, `set_input_category()` 호출 시
- **설계 의도**: DBus 시그널과 별도로, DBus에 연결하지 않은 프로그램도 상태를 조회할 수 있습니다.

---

## 10. 로깅 시스템 (`logging.rs`)

### 9.1 활성화 조건

```
UNIM_DEVELOP=1 → 로깅 활성화
```

`OnceLock`으로 프로세스 수명 동안 한 번만 체크하여 **매 호출마다 환경변수를 읽지 않습니다**.

### 9.2 출력 대상

| 대상 | 경로 |
|------|------|
| 콘솔 | `stderr` |
| 파일 | `~/.unim-errors.log` (append 모드) |

### 9.3 포맷

```
[2026/02/17 16:30:45] - [ENGINE] - 키 입력 처리: keycode=A
```

### 9.4 매크로

```rust
#[macro_export]
macro_rules! unim_log {
    ($module:expr, $($arg:tt)*) => {
        $crate::logging::log_message($module, &format!($($arg)*))
    };
}
```

---

## 11. 설계 원칙 및 핵심 의사결정

### 11.1 프론트엔드 독립성

| 설계 | 이유 |
|------|------|
| `KeyCode` 추상화 | evdev/X11/Wayland 키코드 차이 흡수 |
| JSON 키맵 임베딩 | 런타임 파일 의존 제거 |
| `InputResult` 값 객체 | 프론트엔드가 `consumed` 플래그만 보고 판단 |

### 11.2 한글 조합 분리

| 설계 | 이유 |
|------|------|
| Strategy 패턴 (2벌/3벌) | 조합 규칙 차이를 다형성으로 해결 |
| `Box<dyn HangulComposer>` | 런타임 레이아웃 전환 지원 |
| `BaseHangulComposer` 위임 | 공통 로직 중복 제거 |

### 11.3 성능 최적화

| 기법 | 적용 대상 |
|------|-----------|
| `OnceLock` 캐시 | 로깅 활성화 여부 1회 체크 |
| `Lazy<CombinedJamoMap>` | 자모 조합 테이블 1회 빌드 |
| `Arc<HanjaDictionary>` | 한자 사전 인스턴스 간 공유 |
| `include_str!()` 임베딩 | JSON 키맵 + 한자 사전 I/O 제거 |
| `preedit_cache` String | 매번 조합 재계산 방지 |
| `config.reload_if_changed()` | 파일 mtime 비교로 불필요 파싱 방지 |

### 11.4 committed_passthrough 패턴

```
Enter 키 → 조합 커밋 + 키 자체는 앱으로 전달
         → consumed=false, commit_changed=true
         → 프론트엔드: 커밋 처리 후 return false (이벤트 전파)
```

이 패턴이 없으면 Enter/Tab/Escape 입력 시:

1. 조합만 커밋되고 Enter가 씹히거나
2. Enter만 전달되고 조합이 소실됩니다.

---

## 12. 테스트

### 12.1 테스트 분포

| 모듈 | 테스트 수 | 테스트 항목 |
|------|-----------|------------|
| `input_engine.rs` | 4 | 엔진 생성, 영어 입력, 모드 토글, 리셋 |
| `hangul/input_context.rs` | 7 | 기본 조합, 커밋, Backspace, 도깨비불, clear, 타입 변경, 3벌식 |
| `hangul/hanja.rs` | 5 | 사전 로드, 단일 검색, 마지막 음절 검색, 미검색, 첫 한자 문자 |
| `keycode.rs` | 2 | evdev/X11 변환 |
| `keystroke/keystrokes_to_korean.rs` | 2 | 기본 변환, 비-한글 |
| `status.rs` | 2 | 카테고리 변환, 파일 경로 |

### 12.2 실행

```bash
cargo test -p unim
```

---

## 13. 빌드

```bash
# 라이브러리 빌드
cargo build -p unim

# 릴리스 빌드
cargo build -p unim --release
```

`build.rs`는 현재 최소한의 설정만 포함 (56 바이트).
한자 사전과 JSON 키맵은 `include_str!()` 매크로로 컴파일 타임에 임베드됩니다.
