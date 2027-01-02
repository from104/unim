# 음성 인식 엔진·모델과 처리 단계의 경계

음성 입력은 엔진·모델·처리 단계를 서로 모르게 나눈다. 인식 방식이 크게 바뀐 엔진이나 모델이 나와도 그 부분만 바꾸면 된다.

## 크레이트

| 크레이트 | 하는 일 | 기대는 것 |
|---|---|---|
| `unim-voice-api` | 엔진과 서비스 사이의 약속(`Engine`, `SpeechEngine`, `LoadRequest`, `DevicePref`, `GpuDevice`, `SAMPLE_RATE`, 구간별 옵션 `RecognizeOptions`·`CancelToken`·`Timestamps`, 오류 `AsrError`) | 표준 라이브러리만 |
| `crates/voice/unim-voice-engines/transcribe-cpp` | GGUF 모델(Cohere Transcribe 등). Vulkan 기능 | `unim-voice-api`, transcribe-cpp |
| `crates/voice/unim-voice-engines/sherpa-onnx` | ONNX 모델. CPU. 지금 카탈로그 모델 없음(2026-12-19 Zipformer·Dolphin 제외) | `unim-voice-api`, sherpa-onnx |
| `unim-asr` | 엔진 id·모델 id 형(`VoiceEngine`, `VoiceModel`, `VoiceBackend`), 엔진 표(`ENGINES`)·모델 표(`CATALOG`). 기능 `engine`: 엔진 등록 목록, 연산 장치 판정(`decide_device`), 소리 게이트, VAD, 리샘플(`Resampler`), 후처리, 한 구간 인식(`pipeline`). 기능 `download`: 모델 받기(진행 이벤트·멈춤 표). UNIM 설정·D-Bus·IME 를 모르고 모델 폴더는 인자로 받는다 | 기본은 serde·serde_json 만. 기능을 켜면 위 크레이트·HTTPS |
| `unim-voice` | 서비스. 상주 처리 단계(`serve.rs`, `stages.rs`), 마이크, 단축키, UNIM 모델 폴더 규칙으로 모델 고르기 | `unim-asr`, 코어 `unim` |
| 코어 `unim::voice_models` | `unim-asr` 의 카탈로그를 다시 내보내고, UNIM 모델 폴더 규칙(사용자·시스템·exe 옆)을 더한다. 설정 앱·CLI 가 엔진을 링크하지 않고 읽는 데이터 | `unim-asr`(기본 기능), `dirs` |

TinyASR 은 별도 프로그램으로 띄운다(`unim-voice-ipc`, `crates/voice/unim-voice-engines/tinyasr`) — `voice-engine-process.md`.

엔진 크레이트끼리는 서로 모른다. 엔진은 코어 설정·모델 표·처리 단계도 모른다. 카탈로그가 엔진에 넘기는 값은 파일 경로, 언어 힌트, 엔진만 해석하는 모델 종류(`kind`) 문자열 셋이다.

sherpa-onnx 엔진 크레이트는 워크스페이스 멤버가 아니다(`Cargo.toml` 의 `exclude`). sherpa-onnx-sys 는 빌드 때 정적 라이브러리를 받으므로 `cargo … --workspace` 가 끌어들이지 않게 했다. `unim-asr` 의 `sherpa` 기능(`unim-voice` 의 `sherpa` 가 넘긴다)으로만 빌드된다.

## unim-voice 기능

`unim-voice` 의 기능은 `unim-asr` 의 같은 이름 기능으로 넘어간다.

| 기능 | 뜻 |
|---|---|
| `transcribe-cpp` (기본) | transcribe.cpp 엔진 |
| `vulkan`, `dynamic-backends` | transcribe.cpp 의 기능. 켜면 `transcribe-cpp` 도 켜진다 |
| `sherpa` | sherpa-onnx 엔진 |
| `tinyasr` (기본) | TinyASR 을 별도 프로그램으로 띄운다. 엔진은 링크하지 않는다 |

`make build-voice`(deb·rpm)와 Windows 배포 빌드는 `dynamic-backends` 를 켠다. CPU 계산 부분이 명령어 집합마다 따로(`libggml-cpu-haswell.so` 등) 나오고 실행할 때 맞는 것을 고른다. 끄고 하나로 링크하면 꾸러미 빌드에서 `SOURCE_DATE_EPOCH` 때문에 ggml 이 SSE4.2·AVX·AVX2·FMA 를 모두 꺼서 CPU 인식이 15배 넘게 느려진다(0.5.3 까지의 deb·rpm). Linux 에서 라이브러리는 `<PREFIX>/lib/unim-voice` 에 모두 함께 있어야 한다 — 실행 파일의 RUNPATH(`crates/voice/unim-voice/build.rs`)가 그 자리를 가리키고, ggml 은 `libtranscribe` 가 있는 폴더에서 나머지를 찾는다.

엔진 하나만 넣은 빌드: `cargo build -p unim-voice --no-default-features --features sherpa`. 엔진이 없는 빌드도 컴파일된다. 그때는 모델을 올리지 못한다는 오류가 난다.

## 엔진 더하기

1. `crates/voice/unim-voice-engines/<이름>/` 에 크레이트를 만든다. `unim-voice-api` 에만 기대고 `pub static ENGINE` 하나를 낸다.
2. `crates/voice/unim-asr/Cargo.toml` 에 선택 의존성과 기능을 더하고(`crates/voice/unim-voice/Cargo.toml` 에 같은 이름의 넘김 기능), `crates/voice/unim-asr/src/engine.rs` 의 `registry()` 에 한 줄을 넣는다.
3. `crates/voice/unim-asr/src/catalog.rs` 의 `ENGINES` 에 행(id·이름·확장자·주소)을, `CATALOG` 에 모델 행을 더한다.

설정(`crates/core/unim/src/config.rs`), 설정 앱, CLI, D-Bus 코드는 고치지 않는다. `VoiceEngine::ALL` 은 `ENGINES` 에서 만들어진다. 시험 `registry_matches_core_engine_table` 이 등록 목록과 코어 표가 맞는지 보고, `new_engine_plugs_in_with_one_registry_line` 이 코어가 모르는 가짜 엔진으로 끼워 넣기를 본다.

## 처리 단계

상주 서비스(`serve.rs`, `stages.rs`)는 네 단계이고, 단계마다 스레드가 따로이며 채널로만 잇는다.

```
마이크 스레드 --VadIn::Frame--> 말 구간 자르기 --AsrIn::Segment--> 인식 --StageEvent--> 상태 기계(글자 넣기)
```

- 말 구간 자르기는 `Segmenter` 를 돌린다. 소리 크기는 상태 기계에 바로 알리고, 오래 조용함·녹음 끊김은 인식 단계를 거쳐 알린다(앞 구간의 결과보다 먼저 도착하지 않게).
- 인식 단계가 모델을 올리고 쓴다. 엔진이 패닉하면 프로세스가 끝난다(`panic = "abort"`). 다음 켜기 때 D-Bus 활성화·허브가 다시 띄운다.
- 명령은 도착한 때 바로 처리한다. 끌 때는 마이크를 먼저 닫고 끝 표시(`End`)를 보낸다. 말 구간 단계는 그 앞의 소리를 다 처리한 뒤 끝 표시를 보고, 상태 기계는 남은 구간이 인식·커밋될 때까지 기다린다. 기다리는 동안 온 명령은 미룬다. `Cancel`·`Quit` 은 버림 플래그를 먼저 세워 인식 단계가 남은 구간을 건너뛰게 한다.
- 단계 사이 채널에는 상한이 없다. 쌓이는 양은 듣는 시간에 묶인다(실시간으로 들어온 소리만 쌓인다). 인식이 소리를 못 따라가면 끈 뒤에 남은 구간을 차례로 인식·커밋한다.
- 모든 메시지에 켜기 번호가 붙는다. 끈 켜기의 늦은 메시지는 받는 쪽이 버린다.
- 지금 엔진은 말 구간을 통째로 받는다. 소리를 받는 대로 글을 내는 엔진이 들어오면 `SpeechEngine` 에 기본 구현이 있는 메서드를, `AsrIn` 에 프레임 메시지를 더한다. 다른 단계는 고치지 않는다.

파일 모드(`--wav`)는 같은 `Segmenter`·`pipeline::transcribe` 를 한 스레드에서 차례로 부른다.

## 다른 앱이 쓰는 확장 (2026-12-19)

Glasslet Scribe(녹취·회의록) 설계가 요청한 것이다. UNIM 동작은 바꾸지 않았다 — `unim-voice` 는 아래를 쓰지 않거나 기본값으로 쓴다.

- **구간별 인식** `SpeechEngine::recognize_with(pcm, &RecognizeOptions)`. 언어(이번 구간만), 멈춤 표(`CancelToken`), 시각(`Timestamps::{None, Segment, Word}`)을 준다. 결과의 `words`·`segments` 시각은 넣은 `pcm` 의 처음부터 센 ms 다. 기본 구현은 `recognize` 를 부르고 멈춤은 구간 앞뒤로만 본다. transcribe.cpp 엔진은 실행 중 멈춤을 라이브러리의 멈춤 콜백에 잇고, 모델이 못 내는 시각은 낼 수 있는 만큼으로 줄인다.
- **오류 분류** `AsrError::{Segment, Cancelled, Fatal}`. 출력이 상한·되풀이로 멈췄는데 앞부분이 있으면 오류가 아니라 `Recognized { partial: true }` 로 돌려준다. 모델 로드·장치·메모리 오류는 `Fatal`(모델을 다시 올린다), 그 밖은 그 구간만 실패한다.
- **멈춤 표** `CancelToken` 은 `unim-voice-api` 의 형이다(엔진 라이브러리의 형을 계약에 드러내지 않는다). 엔진은 실행하는 동안 `on_cancel` 로 알림을 걸고 끝나면 푼다. 알림은 잠금 밖에서 불러 알림 안에서 다른 표를 멈춰도 교착하지 않고, 한 번 멈춤에 한 번만 불린다.
- **VAD 위치** `Segmenter::new(cfg, origin)` 의 구간마다 `Span`(원본 표본 번호)과 끊긴 까닭 `Cut::{Pause, Forced, End}` 이 붙는다. `idle_secs: None` 은 저절로 끄지 않는다. `prime(pcm, in_speech)` 는 이어서 녹음할 때 잡음 바닥만 배운다(말소리로 넣어도 가장 조용한 틀에서 시작하고 말하는 중 규칙으로 따라간다). 말 틀이 없는 구간(이어서 하기 직후 조용함)은 내지 않는다.
- **리샘플** `Resampler::new(장치 표본률, 채널)` — 채널 평균, 창 씌운 sinc. UNIM 은 녹음 프로그램·WASAPI 가 16 kHz 를 주므로 쓰지 않는다.
- **후처리 규칙** `is_hallucination_with(text, HallucinationRules::{Dictation, Transcript})`. 녹취 규칙은 "감사합니다" 단독을 남긴다. `suspicion_for(text, lang)` 은 언어별 글자 범위로 다른 나라 글자를 본다(일본어·중국어 구간이 의심받지 않는다). `is_hallucination`·`suspicion` 은 받아쓰기·한국어 그대로다.
- **받기** `download(entry, dir, &DlOptions { cancel, user_agent }, on)` 이 `DlEvent` 를 낸다. 받기는 작업 스레드가 하고(읽기 시간 제한 60초 그대로) 부른 스레드는 0.1초마다 멈춤 표를 본다 — 회선이 끊겨 있어도 멈춤이 곧바로 돌아오고, 느린 서버를 짧은 시간 제한으로 끊지 않는다. 끊긴 회선에 묶인 작업 스레드는 시간 제한까지 `.part` 잠금을 쥐므로 그사이 같은 모델을 다시 받으면 `Busy` 다. `download_model` 은 같은 이벤트를 탭 줄로 쓴다(출력 바이트 그대로).
- **연산 장치** `decide_device(BackendChoice)` 는 `unim-voice` 의 자동 판정(별도 그래픽카드만 GPU)을 옮긴 것이다.
- **언어 판별** `LangId::load(path, DevicePref)` → `pick(pcm, &["ko","en"], cancel)` 이 허용 언어 가운데 하나와 확률 `p`, 허용 목록 밖까지 본 몫 `allowed_mass` 를 준다(기능 `transcribe-cpp`). 모델이 모르는 코드는 빼고, 남는 언어가 하나면 판별 없이 돌려준다. `min_secs()`(0.5초)보다 짧으면 `TooShort`. 모델은 `catalog::LANGID_CATALOG`(VoxLingua107 ECAPA Q8_0, 27 MB)에 따로 두어 인식 모델 목록·자동 선택·`local:` 모델에 섞이지 않는다. 옛 코드 `iw`·`jw` 는 `he`·`jv` 로 바꿔 준다. 실측(2026-12-19, CPU): 합성 한국어 12개·영어 1개 모두 맞음(`p` 1.0), 구간당 50 ms 안팎. 사람 육성 4개 가운데 1개는 일본어로 골랐고 2개는 `allowed_mass` 가 0.06 이하였다 — 문턱값은 `p` 와 `allowed_mass` 를 함께 본다.
- **마이크** 기능 `capture`(Linux 용): `list_mics()` 는 `pactl list sources` 에서 모니터 소스를 뺀 목록(설정 앱·음성 막대의 `unim-gui-common::audio_devices` 도 같은 해석을 쓴다). `Mic::open(id, sink)` 는 `pw-record` → `parecord` → `arecord` 가운데 처음 띄울 수 있는 것을 띄우고 곧바로 돌아온다. 프로그램이 **소리를 한 번도 내지 않고 끝나면** 녹음 스레드가 다음 프로그램을 띄운다(`MicEvent::Note` 로 알림). 살아 있으면서 조용한 프로그램은 버리지 않는다 — 설계안의 「0.5초 안에 소리가 없으면 다음」은 블루투스 헤드셋 프로필 전환처럼 첫 소리가 늦는 장치에서 고른 마이크를 버리고 `arecord`(ALSA 기본 장치)로 내려가며 그동안의 말을 잃어 따르지 않았다(Opus 검토, 2026-12-19). 끝은 꼭 한 번 `Ended`(멈춤) 또는 `Lost`(소리를 내던 프로그램이 끝남, 또는 모두 실패). `unim-voice` 의 Linux 캡처도 이 위에 선다. 실측: 기본 마이크에서 `pw-record` 첫 소리 0.29초. Windows 마이크는 `unim-voice` 의 WASAPI 캡처 그대로다.

남은 요청(언어 판별 LangId, 마이크 목록, 녹음 프로그램 넘김)은 다음 PR 이다.

## 카탈로그 평가 (2026-12-18)

카탈로그를 다섯 모델로 줄이고 자동 순서를 정한 근거다. 개발자 육성 40문장(242초)을 GPU(Vulkan)로 받아 적어 띄어쓰기를 뺀 글자 오류율(CER)을 쟀다. 합성 음성(TTS) 160개로는 상위 아홉 모델이 모두 0~0.4% 라 가려지지 않아 육성 결과를 기준으로 삼았다.

| 모델 | 엔진 | CER | 문장 완전 일치 | CPU 속도(말한 시간 대비) |
|---|---|---|---|---|
| Qwen3-ASR 0.6B 기본판 | transcribe.cpp | 3.8% | 70% | 1.7배 |
| Cohere Transcribe 2.0 | transcribe.cpp | 4.6% | 80% | 15배 넘음 |
| Whisper 구음장애판 | transcribe.cpp | 4.9% | | 15배 넘음 |
| Qwen3 구음장애판 | transcribe.cpp | 9.2% | | |
| TinyASR (2026-12-28 추가) | TinyASR | 11.2% (한 문장은 빈칸) | | 0.1배 |
| Cohere Nano | transcribe.cpp | 14.4% | | 1.2배 |
| Dolphin small | sherpa-onnx | 18.6% (띄어쓰기 거의 없음) | | |
| Zipformer Korean | sherpa-onnx | 44.9% | | |

- CPU 속도 칸은 AVX2 가 꺼진 리눅스 빌드로 잰 것으로 보인다(위 「unim-voice 기능」). AVX2 를 켠 빌드의 Cohere 2.0 은 4코어로 제한한 Ryzen 5600T 에서 0.23배다(2026-12-30). 다른 모델은 다시 재지 않았고, 아래 자동 순서도 옛 값으로 정한 것이다.
- 자동 순서: GPU 는 Cohere 2.0 → Qwen3 0.6B → Whisper 구음장애판 → Nano → TinyASR, CPU 는 Qwen3 0.6B → Nano → TinyASR → Cohere 2.0. Cohere 2.0 은 CPU 에서 다른 모델이 없을 때만 고른다.
- Zipformer·Dolphin 은 카탈로그에서 뺐다. sherpa-onnx 엔진은 남겨 두었고 카탈로그 모델이 없는 동안 설정 앱·CLI 의 엔진 목록에서 숨긴다(`catalog::selectable_engines`). 여러 파일 모델 경로는 시험 전용 항목(`catalog::TEST_ENTRIES`)으로 계속 시험한다.
- Nano 는 이 화자에게서 ㅈ 을 ㄷ·ㅅ 으로 자주 듣는다(잠깐→장관). Qwen3 두 모델은 숫자를 한글로 적을 때가 있고 ITN 스위치가 없다. Qwen3 구음장애판은 PL-HFT 와의 약속에 따라 선택 항목으로 남긴다.
- 평가 스크립트와 녹음은 저장소에 넣지 않았다.

## 모델별 옵션 (2026-12-19)

문장부호·받아쓰기 언어·숫자 변환(ITN)을 모델마다 따로 둔다. 설계·실측·배선은 `voice-model-options.md`. 엔진 쪽 계약은 `SpeechEngine::capabilities()`·`set_prefs()`(기본 구현은 아무것도 하지 않는다)이다. 문장부호는 엔진 밖 `pipeline::transcribe_with` 가 처리한다. 새 엔진은 두 메서드를 구현하지 않아도 되지만 구현하지 않으면 언어·ITN 옵션은 효과가 없다. 음성 키워드(`RunPrefs.keywords`)도 `set_prefs` 로 받는다. 받을 수 있는 엔진은 `ModelCaps.keywords` 를 참으로 돌려주고, `RecognizeOptions.no_keywords` 가 오면 그 구간만 키워드 없이 푼다.
