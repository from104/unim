# 설정 파일 템플릿

UNIM의 실제 설정 파일은 `~/.config/unim/config.json`(Windows `%APPDATA%\unim\config.json`)에 자동 생성됩니다.
0.5.1 까지 쓰던 `config.yaml` 은 처음 실행할 때 한 번 `config.json` 으로 옮겨지고, 옛 파일은 그대로 남습니다.

| 파일 | 설명 |
|------|------|
| [`example.json`](example.json) | 자주 바꾸는 필드와 기본값 |

JSON 은 주석을 달 수 없어 필드 설명은 아래 표에 둡니다. 범위를 벗어난 값은 로드할 때 자동 보정됩니다.

| 필드 | 뜻 |
|------|----|
| `engine.default_category` | 첫 포커스 때 입력 모드. `Korean` / `English` |
| `engine.mode_sharing` | 입력 모드 공유 범위. `Global`(전역) / `PerApp`(앱별) |
| `engine.korean.layout` | 한국어 자판. 내장 `ko_2bulstd` / `ko_3bul390` / `ko_3bul391` / `ko_3bul_noshift` / `ko_3bul_qwerty` 등, 사용자 자판은 `~/.config/unim/layouts/<이름>.json` 의 `name`. 옛 값(`Dubeolsik`, `2bul`, `390` 등)도 정식 이름으로 읽는다 |
| `engine.english.layout` | 영어 자판. `Qwerty` / `Dvorak` / `Colemak` / `ColemakDh` / `Workman` |
| `engine.toggle_keys` | 한/영 전환키 |
| `engine.hanja_keys` | 한자·특수문자 후보 키 |
| `engine.auto_typefix.enabled` | 자동 오타 교정 전체 스위치 |
| `engine.auto_typefix.method` | 언어를 가리는 방법. `model`(모델 교정, 기본) 또는 `rules`(규칙 교정) |
| `engine.auto_typefix.keyless` | 한/영 키 없이 쓰기. 기본 `false` |
| `engine.auto_typefix.kor_syllable_threshold` | 영→한 교정을 시작하는 최소 한글 음절 수. 1..=6. `rules` 에서만 씀 |
| `engine.auto_typefix.eng_word_min_length` | 한→영 교정을 시작하는 최소 영단어 길이. 2..=8. `rules` 에서만 씀 |
| `engine.auto_typefix.forward` / `reverse` | 영→한 / 한→영 교정 |
| `engine.auto_typefix.suppress.english_word` | 영→한 결과가 영어 사전에 있으면 보류. `rules` 에서만 씀 |
| `engine.auto_typefix.suppress.complete_syllable` | 이미 완성된 한글 음절이 있으면 영→한 교정을 막음. `rules` 에서만 씀 |
| `engine.auto_typefix.suppress.rollback` | 개인 학습. 되돌린 낱말을 억제 단어로 배움 |
| `engine.auto_typefix.user_dict.enabled` | 역방향 사용자 사전 사용 (0.5.1 까지의 옛 평면 키 `skip_on_*`·`rollback_detection`·`user_dict_enabled` 는 읽을 때 자동으로 옮긴다) |
| `engine.auto_typefix.tentative_expiry_hours` | 임시 억제 단어가 꺼지기까지 시간. 1..=12 |
| `engine.auto_typefix.observation_timeout_secs` | 되돌림 관찰 시간. 5..=15 |

## 사용법

원하는 필드만 골라 자신의 `config.json` 에 넣습니다. 파일 전체를 바꿀 때는 데몬을 멈춘 뒤 복사하세요.

```bash
cp docs/examples/config/example.json ~/.config/unim/config.json
```

데몬 실행 중이면 자동으로 감지해 리로드합니다 (파일 mtime 감시).

## CLI로 안전하게 편집

JSON 을 직접 편집하지 않고 `unim-cli config`로 변경하면 범위 검증이 자동으로 적용됩니다:

```bash
unim-cli config set korean-layout 3bul390
unim-cli config set auto-typefix-tentative-expiry-hours 6
unim-cli config show
```

전체 키와 받는 값은 `unim-cli config keys` 로 봅니다.

## 관련 문서

- 구조체·범위 원본: [`../../../crates/core/unim/src/SPEC.md §3`](../../../crates/core/unim/src/SPEC.md)
- AutoTypeFix 동작: [`../../dev/architecture/IME_BEHAVIOR.md §9`](../../dev/architecture/IME_BEHAVIOR.md)
- 설정 동기화(개발자용): [`docs/dev/architecture/GEMINI.md`](../../dev/architecture/GEMINI.md)
