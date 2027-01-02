# 음성 모델별 옵션 (숫자 표기·문장부호·언어)

상태: 구현(2026-12-19). unim-asr 분리 PR 위에 쌓았다.

## 요구

기현님 결정(2026-12-19).

- 숫자 표기는 모델에 맡긴다. 모델이 숫자 변환(ITN) 스위치를 가지면 켜고 끌 수 있게 한다.
- 문장부호는 후처리로 지운다. 지울지 말지는 모델마다 정한다.
- 옵션은 모델마다 저장하고 그 모델이 할 수 있는 옵션만 보여 준다.

언어 설정(자동/수동 고정, 2026-12-17 논의)도 같은 틀에 넣는다. 언어 자동 판별도 모델마다 되고 안 되고가 갈린다.

## 모델 능력 (transcribe.cpp 0.6.0 `arch/*/capabilities.cpp`, GGUF 메타데이터 실측)

| 모델 | ITN 스위치 | 언어 자동 판별 | 영어 | 문장부호 출력(기현님 녹음 40문장) |
|---|---|---|---|---|
| Cohere 2.0, Nano | 없음(항상 숫자) | 있음 | 있음 | 40/40 |
| Qwen3 0.6B 기본판 | 없음(한글 수사 잦음) | 있음 | 있음 | 40/40 |
| Qwen3·Whisper 구음장애판 | 없음 | 있음(메타데이터) | 미확인 | 0/40 |
| Fun-ASR-MLT-Nano, SenseVoice | **있음** | 있음 | 있음 | 38~39/40 |
| sherpa-onnx(카탈로그 모델 없음, 2026-12-19) | 없음 | 모델마다 | 없음 | 모델마다 |

문장부호 켜기·끄기 스위치를 가진 모델은 없다. 그래서 문장부호는 후처리만 쓴다.

## 설정

`engine.voice.model_options` 에 모델 키(카탈로그 id 또는 `local:<파일 이름>`)마다 한 묶음을 둔다. 없는 키는 기본값이다.

```yaml
engine:
  voice:
    model_options:
      qwen3-asr-0.6b:
        punctuation: keep        # keep | strip_end | strip_all
        language: ko             # auto | ko | en
      local:Fun-ASR-MLT-Nano-2512-Q8_0.gguf:
        itn: true                # 모델이 ITN 을 지원할 때만 쓴다
```

| 키 | 값 | 기본 | 적용 조건 |
|---|---|---|---|
| `itn` | true / false / 없음 | 없음(모델 기본) | 모델이 `TRANSCRIBE_FEATURE_ITN` 을 지원할 때만. 아니면 무시하고 로그에 까닭을 남긴다 |
| `punctuation` | keep / strip_end / strip_all | keep | 모든 모델. 후처리 |
| `language` | auto / ko / en | ko | auto 는 언어 자동 판별 모델만. en 은 영어 목록에 든 모델만 |

`strip_end` 는 구간 끝의 `. ? ! 。 ？ ！ …` 를 지운다(말을 쉴 때마다 마침표가 찍히는 문제). 끝에 닫는 따옴표·괄호가 있으면 그 앞의 부호를 지운다. `strip_all` 은 이것들과 `, 、 ，` 를 다 지운다. 따옴표·괄호와 숫자 사이의 `.`·`,`(`3,000`·`1.5`)는 남긴다. 지운 부호가 한글·로마자 낱말을 띄어쓰기 없이 잇고 있었으면 한 칸 띄운다(`그래서...그렇게` → `그래서 그렇게`). 지우고 나서 빈 글이 되면 그 구간은 버린다. 알 수 없는 낱값은 기본값으로 읽는다(`itn` 은 `true`·`false`·`on`·`off`, 대소문자 무시). 목록·묶음처럼 낱값이 아닌 값은 다른 설정 키와 같이 설정 파일 읽기 오류가 된다.

## 배선

1. **엔진 API**(`unim-voice-api`): `SpeechEngine::capabilities() -> ModelCaps { itn, lang_detect, languages }` 를 더한다. 기본 구현은 빈 값이다. transcribe.cpp 엔진은 올린 뒤 `Model::capabilities()`·`Model::supports(Feature::Itn)` 로 채운다.
2. **실행 옵션**: `SpeechEngine::set_prefs(&RunPrefs { language, itn })` 로 넘긴다(`unim_asr::engine::apply_options`). `language` 는 `auto` 일 때 `None` 이다. 모델이 못 하는 값은 엔진이 무시하고 까닭을 돌려준다(판별 못 하는 모델의 `auto` 는 올릴 때 언어로 둔다). 언어와 ITN 은 실행마다 넘기는 값이라 바꿔도 모델을 다시 올리지 않는다. 상주 서비스는 켤 때마다 설정을 읽어 인식 단계에 `AsrIn::Options` 로 보낸다. 설정 앱에서 바꾼 값은 다음 켜기부터 들어간다.
3. **후처리**(`crates/voice/unim-asr/src/postprocess.rs`): `pipeline::transcribe_with` 가 지어낸 문장 거르기·이상한 글자 판정을 마친 뒤 `apply_punctuation(text, mode)` 를 적용한다. 판정은 지우기 전 원문으로 한다.
4. **화면에 보일 옵션**: 카탈로그 항목의 `OptionCaps { itn, auto_language, english }`(`voice_models::option_caps`)로 정한다. 카탈로그 다섯 모델은 아래 실측으로 값을 적었다. `local:` 모델은 알 수 없어 다 보이고, 못 하는 값은 엔진이 무시한다. 처음 설계한 `unim-voice --model-caps`(파일을 읽어 능력 조회)는 만들지 않았다 — 카탈로그 모델은 값이 정해져 있고 직접 넣은 파일은 엔진이 실행 때 걸러 내므로 따로 조회할 까닭이 없다.

## 함께 바꿀 곳 (Config 3지점 + 주변)

- 엔진 설정 `crates/core/unim/src/config.rs`(`VoiceConfig.model_options`, 직렬화 기본값, 이전 설정 호환)
- 설정 GUI `unim-settings`(Slint): 「모델 옵션」 콤보로 모델을 고르면 그 모델의 옵션만 보인다. 없는 옵션은 숨긴다. 첫 선택은 인식 모델 콤보의 모델이고, 자동이면 서비스가 실제로 쓸 모델(자동 순서에서 받아 둔 첫 모델)이다. 저장할 때 `model_options` 는 키 단위로 합쳐, 창이 열린 동안 CLI 로 바꾼 다른 모델의 값을 덮지 않는다
- CLI `unim-cli voice model option <모델> [--punctuation 값] [--language 값] [--itn on|off|default]`: 값을 주지 않으면 지금 값과 고를 수 있는 값을 보인다. 모델이 못 하는 값은 거절한다
- `unim-voice --wav` 시험 플래그 `--language`·`--itn`·`--punctuation`(설정 값 위에 얹는다)
- D-Bus `GetConfig`/`SetConfig` 에는 넣지 않았다. 키가 모델마다 달라 평평한 키 하나로 나타낼 수 없고 설정 앱·CLI 가 config.json 을 직접 고친다
- 번역 `crates/apps/unim-cli/locales/`, `crates/apps/unim-settings/translations/`
- Windows: 같은 `unim-voice` 를 쓰므로 엔진·후처리는 공통. 설정은 `unim-settings` 가 같은 config.json 을 고친다. TSF 폴백 설정창(`crates/windows/unim-tsf/src/settings_dialog.rs`)에는 넣지 않는다
- `docs/dev/architecture/FEATURES.md` 음성 입력 줄, `voice-engines.md`

## FEATURES.md 점검

1. 음절 단위 확정: 영향 없음. 받아쓴 글을 넣는 규칙(`crates/core/unim/src/voice_text.rs`)은 그대로다.
2. AutoTypeFix: 영향 없음. 음성 글은 ATF 를 거치지 않는다.
3. 비밀번호 칸: 음성 커밋은 이미 막혀 있다(voice-input-plan.md §비밀번호 게이트). 옵션은 받아쓰기 결과 문자열만 바꾼다.
4. 플랫폼: Linux(D-Bus 서비스)·Windows(파이프 서비스) 둘 다 `unim-voice` 공통 코드라 같이 된다. 설정 GUI 는 `unim-settings` 하나.
5. 재사용: 후처리 `postprocess.rs`, 언어 전달 `LoadRequest.language`, 모델 목록 `catalog.rs`. 새로 만드는 것은 능력 조회와 모델별 설정 묶음뿐이다. 전역 설정 대신 모델별로 두는 이유는 같은 옵션이 모델마다 뜻이 달라서다(예: 구음장애판은 부호를 아예 안 내므로 `strip_end` 가 필요 없고, Qwen3 는 필요하다).

## 시험

- 단위: `apply_punctuation` 세 모드, 숫자 안 쉼표 보존, 빈 문자열.
- 설정: 없는 키·이전 설정 파일 읽기, CLI set/show 왕복.
- 실측: 아래 「언어 실측」.

## 언어 실측 (2026-12-19, 개발자 육성 4문장, CPU)

`unim-voice --wav --language ko|auto|en` 으로 같은 4문장을 돌렸다.

| 모델 | auto | en | 정한 값 |
|---|---|---|---|
| Cohere 2.0 | ko 와 같음 | 한국어 그대로(띄어쓰기만 조금 다름) | auto·en 보임 |
| Cohere Nano | ko 와 같음 | 한국어 그대로(한 문장 조금 다름) | auto·en 보임 |
| Qwen3 0.6B 기본판 | ko 와 같음 | 2/4 문장을 영어로 옮김 | auto·en 보임 |
| Whisper 구음장애판 | 1/4 문장을 다른 글자로 써서 버려짐 | 1/4 문장이 영어·한국어 섞임 | 한국어만 |
| Qwen3 구음장애판 | 바뀌지 않음 | 바뀌지 않음 | 한국어만 |

`strip_end` 는 Qwen3 기본판으로 2문장을 돌려 끝 마침표가 빠지는 것을 확인했다. ITN 스위치가 있는 모델은 카탈로그에 없어 실측하지 않았다(엔진은 `Feature::Itn` 지원 때만 넘긴다).

## 기본값 (2026-12-19)

- `punctuation` 기본은 모든 모델 `keep`. 모델이 낸 문장부호를 그대로 둔다. 권장안을 기본값으로 둔 것이고 기현님이 바꿀 수 있다.

## 키워드 (2026-12-30)

기현님 요청: 키워드 기능이 있는 음성 모델을 위해 키워드를 추가하고 적용할지 정하는 설정을 둔다.

- `engine.voice.keywords`: 낱말 목록. 모든 모델이 함께 쓴다. 고유명사는 모델을 바꿔도 같기 때문이다. 100개, 한 개 40자까지. 제어 토큰으로 읽힐 글자(`< > | [ ]`)와 제어 문자는 거절한다.
- `model_options.<모델>.keywords`: `true`/`false`, 없으면 켬. 받는 모델에만 보인다(`OptionCaps.keywords`).

| 모델 | 받는 방법 | 한도 |
|---|---|---|
| Qwen3-ASR(기본판·구음장애판) | transcribe.cpp `RunOptions.vocabulary` → system 메시지 | 목록 그대로 |
| Whisper 구음장애판 | `initial_prompt`, 띄어쓰기로 이음 | 토큰 220 까지 앞에서부터 |
| TinyASR | `set_context_phrases`, 빔 탐색 가중치 | 앞 64개, 토큰 2~12개짜리만 |
| Cohere 2.0·Nano | 없음 | |

구간마다 `pipeline::transcribe_keywords` 가 키워드로 한 번 풀고, 결과가 빈 글·지어낸 글·되풀이로 멈춘 글이거나 거의 다 키워드로만 된 글이면(`keywords::echoes`, 셋 이상) 키워드 없이 한 번 더 푼다. 키워드만 이어 말했을 수도 있으므로 두 글이 비슷하면(`same_speech`) 키워드로 푼 글을 쓴다. 엔진 고장·너무 짧거나 긴 구간은 다시 풀지 않는다. 목록은 켤 때마다 읽으며 모델을 다시 올리지 않는다. 설정 앱은 저장할 때 목록을 낱말 단위로 합쳐, 창이 열린 동안 CLI 로 바꾼 낱말을 덮지 않는다.

FEATURES.md 점검

1. 음절 단위 확정: 영향 없음. 글을 넣는 규칙은 그대로다.
2. AutoTypeFix: 영향 없음. 음성 글은 ATF 를 거치지 않는다. ATF 사용자 사전을 키워드에 섞지 않는다(섞으면 CER 이 나빠진 실측이 있다, `voice-input-plan.md`).
3. 비밀번호 칸: 음성 커밋이 이미 막혀 있다. 키워드 내용은 로그에 남기지 않는다.
4. 플랫폼: Linux·Windows 가 같은 `unim-voice`·`unim-settings`·`unim-cli` 를 쓴다. TSF 폴백 설정창과 D-Bus 설정 키에는 넣지 않는다.
5. 재사용: 모델별 옵션 묶음, `set_prefs`, 다시 풀기 틀. 새로 만드는 것은 목록과 되읊음 판정이다.

### 키워드 실측 (2026-12-30, 개발자 육성, 전사는 남기지 않음)

글자 오류율 CER %. 괄호는 「없음」과 견줘 좋아진/나빠진 문장 수. 10문장은 목록의 낱말이 12번, 40문장은 1번 나온다. 상관없는 목록은 녹음에 나오지 않는 낱말 12개다.

| 모델 | 10문장: 없음 | 맞는 목록 | 상관없는 목록 | 40문장: 없음 | 맞는 목록 | 상관없는 목록 |
|---|---|---|---|---|---|---|
| Qwen3 0.6B | 26.4 | 24.7 (4/0) | 26.1 (2/1) | 4.1 | 4.1 (2/3) | 6.2 (1/7) |
| Qwen3 구음장애판 | 23.7 | 22.4 (2/1) | 22.0 (4/2) | 9.3 | 8.2 (6/1) | 9.3 (2/2) |
| Whisper 구음장애판 | 16.6 | 13.2 (7/2) | 16.6 (3/2) | 4.9 | 6.5 (0/6) | 6.5 (0/6) |
| TinyASR | 25.4 | 15.6 (3/0) | 25.1 (1/0) | 11.2 | 12.5 (1/2) | 11.4 (0/1) |

- 말에 나오는 낱말이면 네 모델 모두 좋아진다. 나오지 않는 낱말만 있으면 Qwen3 0.6B 와 Whisper 는 오류가 1.6~2.1%p 는다. 그래서 목록은 비어 있는 채로 두고, 안내에 꼭 필요한 낱말만 넣으라고 적는다.
- TinyASR 10문장의 개선은 대부분 인식에 실패하던 한 문장이 풀린 덕이다. 그 문장을 빼면 14.1 → 13.3 이다.
- 말하지 않은 키워드가 끼어든 것은 전체에서 1번이다. 처리 시간은 차이가 거의 없다.
- 표본이 작아 1~2%p 차이로 모델의 우열을 가릴 수 없다.
