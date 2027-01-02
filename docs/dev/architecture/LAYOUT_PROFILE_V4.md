# UNIM 자판 프로필 v4 스키마

v3(`LAYOUT_PROFILE_V3.md`)의 상위 집합. v4 필드를 하나라도 적으면 `schema_version` 4 이상이어야 한다. 낮은 버전에 v4 필드가 있으면 로더가 `FieldNeedsVersion` 으로 거부한다. `schema_version` 은 파싱 전에 1~4 범위를 검사한다(`MAX_SCHEMA_VERSION`).

## 1. v4 필드

| 필드 | 형 | 의미 | 상속 |
| --- | --- | --- | --- |
| `supports_vowel_pull` | bool | 모음 끌어오기 능력(순아래 두벌식). `type: "2bul"`·`language: "korean"` 이고 모아치기와 함께 쓰지 않는다 | 자식이 적으면 자식 값(`false` 포함), 아니면 부모 값 |
| `unpack_lone_double_on_space` | bool | 홀로 쌍자음 풀어쓰기의 자판 기본값. 적지 않으면 `false` | 자식이 적으면 자식 값(`false` 포함), 아니면 부모 값 |

두 필드 모두 `None`(적지 않음)과 `false` 를 구분한다. 자식이 적지 않으면 부모 값을 따르고 `false` 를 적으면 부모의 `true` 를 끈다.

## 2. 홀로 쌍자음 풀어쓰기 (`unpack_lone_double_on_space`)

같은 자음 X 를 연타해 만든 쌍초성 하나만 조합 중일 때 Space 를 치면 조합을 버리고 낱자음 X 둘을 확정한다. 뒤의 Space 는 평소대로 들어간다(`ㄱ`,`ㄱ`,Space = `ㄱㄱ `).

### 2.1 대상

활성 조합(최상위 `combinations.cho` + 켜진 `rule_sets`)에 `X+X=쌍초성` 이 있는 홑자음 X 다. 쌍초성은 X 의 된소리여야 한다(ㄱ→ㄲ, ㄷ→ㄸ, ㅂ→ㅃ, ㅅ→ㅆ, ㅈ→ㅉ). 계산은 `vowel_pull_targets` 를 재사용하며 `supports_vowel_pull` 과 무관하다.

- 세벌식 390·391·순아래: 최상위 `combinations.cho` 에 `ㄱ+ㄱ=ㄲ` 등이 있어 대상이다.
- 순아래 두벌식: 규칙 세트 `noshift` 가 켜져 있을 때 대상이다.
- 안마태: `ㄱ+ㅇ=ㄲ` 처럼 서로 다른 자음의 조합이라 대상이 없다.

### 2.2 값 검증

- 로더: 필드가 있는데 `schema_version` 이 4 미만이면 거부한다.
- 상속 해석(`resolve`): 값을 바꾸지 않고 오류로 막지도 않는다. 활성 규칙 세트는 사용자 설정(`active_rule_sets`)이 상속 해석 뒤에 덮어쓰므로 이 시점에는 대상을 확정할 수 없다.
- 엔진(`HangulInputContext::new_with_profile`): 사용자 설정이 규칙 세트를 바꾼 뒤의 최종 조합 맵에서 대상을 구한다. 값이 `true` 인데 대상이 없으면 경고 로그를 남기고 풀어쓰기를 끈 것으로 본다. 대상이 없으면 어느 설정이어도 풀어쓰지 않는다.
- 키맵 스튜디오: 저장 전 검사(`validate_profile`)는 활성 규칙 세트에도, 꺼진 규칙 세트에도 대상 규칙이 없을 때만 저장을 거부한다. 대상이 꺼진 규칙 세트에만 있으면 저장을 허용하고 "그 세트를 켜야 동작한다"는 알림(`SaveNote::UnpackNeedsRuleSet`)을 낸다(엔진은 사용자가 그 세트를 켜면 동작시킨다).

### 2.3 사용자 설정

`engine.korean.unpack_lone_double`: `layout`(기본)·`on`·`off`.

| 설정 | 유효값 |
| --- | --- |
| `layout` | 자판 필드 |
| `on` | 켬 |
| `off` | 끔 |

유효값은 위 결과와 "활성 조합에 대상이 있음"의 논리곱이다. 옛 키 `engine.korean.vowel_pull.unpack_lone_on_space` 는 읽기 전용이다. 로드 때 `true` 이고 새 키가 없으면 `on` 으로 옮긴다(`layout` 을 명시했으면 새 키가 이긴다). `false` 는 옮기지 않는다. 설정 앱이 전체 설정을 저장하며 기본값 `false` 를 남겼을 수 있어, `off` 로 옮기면 자판 필드를 막기 때문이다.

연결 지점: `crates/core/unim/src/config.rs`(`UnpackLoneDouble`), `crates/core/unim/src/input_engine/mod.rs`(`build_korean_context`), `crates/core/unim/src/input_engine/engine.rs`(자판·설정 재구성 시 값 이월), `crates/linux/unim-dbus/src/service.rs`(`korean_unpack_lone_double`)·`engine_worker.rs`(컨텍스트 지문), `unim-cli`(`korean-unpack-lone-double`), `unim-settings`(자판 페이지 콤보), `crates/windows/unim-tsf/src/settings_dialog.rs`, 키맵 스튜디오 기본 탭 스위치.

### 2.4 판정 (`HangulInputContext::unpack_lone_double`)

Space 직전에 부른다. 모두 만족할 때만 풀어쓴다.

- 대상 조합이 있고 설정이 켜져 있으며 비밀번호·PIN 칸 등으로 일시 정지된 상태가 아니다.
- 낱말 경계 뒤 앱에 확정된 글자가 없다(`text_since_boundary`가 거짓). 기호·숫자·영문·한자·특수문자·이모지 확정도 글자로 센다. 규칙은 하나다.
  - 올린다: 엔진이 앱에 글자를 확정할 때. 키 프레임에서는 `press_key` 래퍼가 "이번 프레임에 `commit_buffer` 가 자랐는가"로 한 번에 정한다(`track_word_text_after_key`). 키 프레임 밖의 확정(마우스 팝업 선택·RPC 팝업 취소 재확정·chord idle flush·음성 받아쓰기·AutoTypeFix 재생 뒤 앞 음절)은 `InputEngine::note_text_committed` 로 올린다. 조합기가 직접 확정하는 `commit()` 도 실제로 글을 확정했을 때만 올린다.
  - 내린다: 실제 처리 분기가 Space·Enter·Tab·Esc 에 닿았을 때(`frame_boundary`, 한글·영문 모드, 소비·통과 무관). 키 코드를 겉에서 보지 않으므로 고정키 잔류 수정자를 지운 뒤의 키는 경계이고 음성 중지 Esc·ATF/음성 단축키·전환키·한자키로 소비된 키와 팝업 조작 키는 경계가 아니다. 엔진 `reset()`(포커스 이동), 칸 용도(`content_purpose`) 변경에서도 내린다.
  - 엔진을 거치지 않는 호스트 경로(Windows TSF 의 `OnTestKeyDown` 확정 통과, 조합 없는 Space·Enter·Tab·Esc 와 영문 글자 직행, IMM32 `ImeProcessKey` 미소비 키)는 호스트가 `InputEngine::note_word_boundary`·`note_text_committed` 로 같은 규칙을 알린다.
  - 건드리지 않는다: 확정 없이 조합을 버리는 `clear()`, 확정할 것이 없는 flush.
  - 비밀번호·PIN 칸에서는 추적하지 않고 표시를 내려 둔다.
- `word_buffer` 가 비어 있고 모아치기 chord inject 상태가 아니다.
- 끌어오기 두벌식은 입력 키열(`run_keys`)이 Shift 없이 친 같은 홑자음 둘이다. 그 밖의 자판(세벌식 등)은 조합기 큐가 정확히 `[Cho(X), Cho(X)]` 이고 두 키의 출처(`JamoOrigin`)가 모두 `Plain`(Shift 없음)이다.
- 조합 중인 초성이 쌍초성이고 중성·종성이 없다.

따라서 Shift 등으로 한 키에 친 쌍자음(큐에 쌍자음 하나), 종성 쌍자음, 모음이 붙은 글자, 앞 글자 뒤의 쌍자음은 그대로다. 포커스 이탈·리셋·Enter 경로는 부르지 않으므로 쌍자음으로 확정된다.

## 3. 내장 자판

| 자판 | `schema_version` | `unpack_lone_double_on_space` |
| --- | --- | --- |
| `ko_2bul_noshift` | 4 | `false` |
| `ko_3bul_noshift` | 4(1 에서 올림, `metadata.version` 1.1) | `false` |
| `ko_3bul390`, `ko_3bul391` | 2 | 적지 않음(`false` 와 같음) |

`ko_3bul_noshift` 를 4 로 올려도 v1/v2 경로가 v3 경로로 바뀌는 것 외에 해소 결과가 같음을 `builtin_3bul_noshift_resolves_the_same_at_schema_v4` 가 확인한다.
