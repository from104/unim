# 음성 인식 엔진·모델과 처리 단계의 경계

음성 입력은 엔진·모델·처리 단계를 서로 모르게 나눈다. 인식 방식이 크게 바뀐 엔진이나 모델이 나와도 그 부분만 바꾸면 된다.

## 크레이트

| 크레이트 | 하는 일 | 기대는 것 |
|---|---|---|
| `unim-voice-api` | 엔진과 서비스 사이의 약속(`Engine`, `SpeechEngine`, `LoadRequest`, `DevicePref`, `GpuDevice`, `SAMPLE_RATE`) | 표준 라이브러리만 |
| `unim-voice-engines/transcribe-cpp` | GGUF 모델(Cohere Transcribe 등). Vulkan 기능 | `unim-voice-api`, transcribe-cpp |
| `unim-voice-engines/sherpa-onnx` | ONNX 모델. CPU. 지금 카탈로그 모델 없음(2026-12-19 Zipformer·Dolphin 제외) | `unim-voice-api`, sherpa-onnx |
| `unim-asr` | 엔진 id·모델 id 형(`VoiceEngine`, `VoiceModel`, `VoiceBackend`), 엔진 표(`ENGINES`)·모델 표(`CATALOG`). 기능 `engine`: 엔진 등록 목록, 소리 게이트, VAD, 후처리, 한 구간 인식(`pipeline`). 기능 `download`: 모델 받기. UNIM 설정·D-Bus·IME 를 모르고 모델 폴더는 인자로 받는다 | 기본은 serde·serde_yaml 만. 기능을 켜면 위 크레이트·HTTPS |
| `unim-voice` | 서비스. 상주 처리 단계(`serve.rs`, `stages.rs`), 마이크, 단축키, UNIM 모델 폴더 규칙으로 모델 고르기 | `unim-asr`, 코어 `unim` |
| 코어 `unim::voice_models` | `unim-asr` 의 카탈로그를 다시 내보내고, UNIM 모델 폴더 규칙(사용자·시스템·exe 옆)을 더한다. 설정 앱·CLI 가 엔진을 링크하지 않고 읽는 데이터 | `unim-asr`(기본 기능), `dirs` |

엔진 크레이트끼리는 서로 모른다. 엔진은 코어 설정·모델 표·처리 단계도 모른다. 카탈로그가 엔진에 넘기는 값은 파일 경로, 언어 힌트, 엔진만 해석하는 모델 종류(`kind`) 문자열 셋이다.

sherpa-onnx 엔진 크레이트는 워크스페이스 멤버가 아니다(`Cargo.toml` 의 `exclude`). sherpa-onnx-sys 는 빌드 때 정적 라이브러리를 받고 Rust 1.88 을 요구하므로 `cargo … --workspace` 가 끌어들이지 않게 했다. `unim-asr` 의 `sherpa` 기능(`unim-voice` 의 `sherpa` 가 넘긴다)으로만 빌드된다.

## unim-voice 기능

`unim-voice` 의 기능은 `unim-asr` 의 같은 이름 기능으로 넘어간다.

| 기능 | 뜻 |
|---|---|
| `transcribe-cpp` (기본) | transcribe.cpp 엔진 |
| `vulkan`, `dynamic-backends` | transcribe.cpp 의 기능. 켜면 `transcribe-cpp` 도 켜진다 |
| `sherpa` | sherpa-onnx 엔진 |

엔진 하나만 넣은 빌드: `cargo build -p unim-voice --no-default-features --features sherpa`. 엔진이 없는 빌드도 컴파일된다. 그때는 모델을 올리지 못한다는 오류가 난다.

## 엔진 더하기

1. `unim-voice-engines/<이름>/` 에 크레이트를 만든다. `unim-voice-api` 에만 기대고 `pub static ENGINE` 하나를 낸다.
2. `unim-asr/Cargo.toml` 에 선택 의존성과 기능을 더하고(`unim-voice/Cargo.toml` 에 같은 이름의 넘김 기능), `unim-asr/src/engine.rs` 의 `registry()` 에 한 줄을 넣는다.
3. `unim-asr/src/catalog.rs` 의 `ENGINES` 에 행(id·이름·확장자·주소)을, `CATALOG` 에 모델 행을 더한다.

설정(`src/config.rs`), 설정 앱, CLI, D-Bus 코드는 고치지 않는다. `VoiceEngine::ALL` 은 `ENGINES` 에서 만들어진다. 시험 `registry_matches_core_engine_table` 이 등록 목록과 코어 표가 맞는지 보고, `new_engine_plugs_in_with_one_registry_line` 이 코어가 모르는 가짜 엔진으로 끼워 넣기를 본다.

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

## 카탈로그 평가 (2026-12-18)

카탈로그를 다섯 모델로 줄이고 자동 순서를 정한 근거다. 개발자 육성 40문장(242초)을 GPU(Vulkan)로 받아 적어 띄어쓰기를 뺀 글자 오류율(CER)을 쟀다. 합성 음성(TTS) 160개로는 상위 아홉 모델이 모두 0~0.4% 라 가려지지 않아 육성 결과를 기준으로 삼았다.

| 모델 | 엔진 | CER | 문장 완전 일치 | CPU 속도(말한 시간 대비) |
|---|---|---|---|---|
| Qwen3-ASR 0.6B 기본판 | transcribe.cpp | 3.8% | 70% | 1.7배 |
| Cohere Transcribe 2.0 | transcribe.cpp | 4.6% | 80% | 15배 넘음 |
| Whisper 구음장애판 | transcribe.cpp | 4.9% | | 15배 넘음 |
| Qwen3 구음장애판 | transcribe.cpp | 9.2% | | |
| Cohere Nano | transcribe.cpp | 14.4% | | 1.2배 |
| Dolphin small | sherpa-onnx | 18.6% (띄어쓰기 거의 없음) | | |
| Zipformer Korean | sherpa-onnx | 44.9% | | |

- 자동 순서: GPU 는 Cohere 2.0 → Qwen3 0.6B → Whisper 구음장애판 → Nano, CPU 는 Qwen3 0.6B → Nano → Cohere 2.0. Cohere 2.0 은 CPU 에서 다른 모델이 없을 때만 고른다.
- Zipformer·Dolphin 은 카탈로그에서 뺐다. sherpa-onnx 엔진은 남겨 두었고 카탈로그 모델이 없는 동안 설정 앱·CLI 의 엔진 목록에서 숨긴다(`catalog::selectable_engines`). 여러 파일 모델 경로는 시험 전용 항목(`catalog::TEST_ENTRIES`)으로 계속 시험한다.
- Nano 는 이 화자에게서 ㅈ 을 ㄷ·ㅅ 으로 자주 듣는다(잠깐→장관). Qwen3 두 모델은 숫자를 한글로 적을 때가 있고 ITN 스위치가 없다. Qwen3 구음장애판은 PL-HFT 와의 약속에 따라 선택 항목으로 남긴다.
- 평가 스크립트와 녹음은 저장소에 넣지 않았다.

## 모델별 옵션 (2026-12-19)

문장부호·받아쓰기 언어·숫자 변환(ITN)을 모델마다 따로 둔다. 설계·실측·배선은 `voice-model-options.md`. 엔진 쪽 계약은 `SpeechEngine::capabilities()`·`set_prefs()`(기본 구현은 아무것도 하지 않는다)이다. 문장부호는 엔진 밖 `pipeline::transcribe_with` 가 처리한다. 새 엔진은 두 메서드를 구현하지 않아도 되지만 구현하지 않으면 언어·ITN 옵션은 효과가 없다.
