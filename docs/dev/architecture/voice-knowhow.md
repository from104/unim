# 음성 입력 노하우 — 실측으로 얻은 것 (2026-11-30 ~ 12-03)

계획은 [voice-input-plan.md](voice-input-plan.md)와 [voice-windows-port-plan.md](voice-windows-port-plan.md)에 있다.
모델 조사는 [../research/2026-11-30-korean-asr-models.md](../research/2026-11-30-korean-asr-models.md)에 있다.
이 문서에는 그 문서들에 없는 **해 보고 나서 알게 된 것**을 모은다.

> **2026-12-30 정정**: 단어목록 기능을 「음성 키워드」(`engine.voice.keywords`)로 되살렸다. 키워드를 받는 모델에만 넘긴다. 설계는 `voice-model-options.md` 「키워드」.
>
> **2026-12-10 정정 (0.5.0)**: 배포하는 인식 모델은 Cohere Transcribe 2.0 / 2.0 Nano(Q4_K_M)뿐이다. whisper·Qwen 계열 모델과 단어목록(vocabulary) 기능은 제품에서 뺐다(Cohere 가 단어목록을 무시한다). 아래는 그 전에 실측한 기록으로, 그대로 둔다. `unim-voice --model <경로>` 로는 다른 GGUF 도 여전히 올린다.

- 기현님 육성 녹음(`~/work/vibevoice-eval/audio/my*.wav`)은 개인정보다.
  - 시험에 쓰더라도 **숫자(CER·RTF)만** 남긴다. 전사한 글은 저장소·문서·외부 어디에도 남기지 않는다.
  - CI와 zip에도 넣지 않는다.
- 공개 샘플은 FLEURS `fl*.wav`다. 변환이 맞는지 맞춰 보는 시험은 이것만 쓴다.

## 1. 모델 바꿔 끼우기 — whisper 아닌 모델

### 1.1 `unim-voice`가 whisper 전용 옵션을 넘기면 다른 모델은 거부한다

- `RunOptions.family = Some(RunExtension::Whisper(..))`를 넘기면 Qwen3-ASR 같은 다른 계열은 예열 단계에서 `invalid argument (status 1)`로 실패한다.
  - 모델은 올라가고 나서 실패한다. 그래서 "로드 성공"만 보고 된다고 판단하면 안 된다.
- 지금 코드(`crates/voice/unim-voice/src/asr.rs`)는 `model.arch()`로 갈라 탄다.
  - `whisper*`이면 예전처럼 `initial_prompt`(띄어쓰기로 이은 단어목록)를 넘기고, 다시 풀 때는 온도 0만 쓴다.
  - 그 밖의 계열이면 엔진 공통 `RunOptions.vocabulary: Vec<String>`(낱말 목록)으로 넘긴다. 다시 풀 때는 단어목록만 뺀 기본 옵션을 쓴다.
    - 온도 조절은 whisper 확장에만 있다.
- 시작 로그에 `unim-voice: 모델 구조 <arch>`가 찍힌다. Qwen은 `qwen3_asr`, whisper는 `whisper`다.
- Qwen 계열은 단어목록이 거의 안 먹힌다(2026-11 실측). 고유명사가 많은 글은 whisper보다 불리하다.

### 1.2 PL-HFT `qwen3-asr-0.6b-ko-dysarthria` → GGUF

- 저장소에는 LoRA(r=64, alpha=128)를 **이미 합친** `model.safetensors` 하나(bf16, 텐서 611개)가 있다. peft로 합칠 필요가 없다.
- 레이아웃이 transformers 5.13 이상 네이티브(-hf) 형식이라 `convert-qwen3_asr.py`가 바로 받지 않는다. 기본 모델과 이름만 맞추면 모양은 전부 같다.

  | PL-HFT(-hf) | 원형(기본 Qwen3-ASR) |
  |---|---|
  | `model.audio_tower.*` | `thinker.audio_tower.*` |
  | `model.language_model.*` | `thinker.model.*` |
  | `multi_modal_projector.linear_1` / `linear_2` | `audio_tower.proj1` / `proj2` |
  | (없음, embed와 묶임) | `lm_head` ← embed 복제 |

- 토크나이저(vocab·merges·추가 토큰 62개)가 기본 `Qwen/Qwen3-ASR-0.6B`와 똑같다. 그래서 config·vocab·merges·tokenizer_config·preprocessor_config는 기본 모델 것을 빌려 써도 안전하다.
- 파인튠으로 바뀐 텐서는 LLM의 q/k/v/o/gate/up/down 전부와 오디오 타워의 q/k/v(54개)다. 나머지는 기본 모델과 비트 단위로 같다.
- 변환 순서. 스크립트는 `~/work/vibevoice-eval/results/`에 있다.
  1. `stage_pl_q3.py`로 이름을 바꿔 원형 레이아웃 디렉터리를 만든다.
  2. `convert-qwen3_asr.py`로 bf16 GGUF를 만든다.
  3. `transcribe-quantize --quant Q8_0`으로 양자화한다. 결과는 850 MB다.
  4. `transcribe-quantize`는 transcribe.cpp를 `-DTRANSCRIBE_BUILD_TOOLS=ON`으로 빌드해야 생긴다.
- 원본이 fp32인 체크포인트는 변환기가 거부한다(Thaki 사례). `results/cast_bf16.py`로 bf16 캐스팅부터 한다.

### 1.3 변환이 맞는지 맞춰 보기

- 파이썬 원본 기준은 venv `~/work/vibevoice-eval/.venv-q3`(transformers 5.25.1, GPU bf16)에서 `results/q3_ref.py`로 뽑는다.
- FLEURS 10문장에서 원본과 GGUF는 글자 차이 1.57%였다. 10문장 중 8문장은 글자까지 똑같았다.
  - 양자화 전 bf16 GGUF도 같은 두 문장에서 같은 차이를 냈다. 그래서 양자화 문제가 아니라 bf16 수치와 런타임의 차이다.
- 교훈: 원본과 맞춰 보지 않은 변환본으로 낸 CER은 "모델이 나쁜지, 변환이 틀렸는지"를 가를 수 없다.
  - 2026-11-30의 25% 수치는 손으로 변환한 판으로 낸 것이었다. 다시 변환해 보니 매핑은 맞았다. 그 수치는 모델 자체 성적으로 본다.
- 숫자와 실제 사용 느낌은 다를 수 있다. whisper 구음장애판은 낭독 10문장 CER로는 기본 모델보다 나빴다. 그런데 실제로 써 보니 기현님이 "더 잘 알아듣는다"고 했다.
  - 낭독 채점은 후보를 거르는 데만 쓰고, 최종 판단은 실사용으로 한다.

## 2. 빌드

- `unim-voice`의 기본 기능은 **CPU 빌드**다. `cargo build -p unim-voice`만 하면 GPU가 있어도 CPU로 돈다.
  - 2026-12-03에 이 판을 실세션에 깔아 5분 동안 CPU로 돌았다.
  - 깔고 나면 반드시 로그의 `준비됨 (backend=...)`가 `Vulkan0`인지 본다.
- 배포용은 `make build-voice`(`--features vulkan`)다. gofu에는 `glslc`가 없어서 그대로 하면 CMake가 `Could NOT find Vulkan (missing: glslc)`로 멈춘다. 로컬 SDK로 이렇게 빌드한다.

  ```sh
  SDK=~/work/vibevoice-eval/src/vksdk/1.4.363.1/x86_64
  VULKAN_SDK=$SDK PATH=$SDK/bin:$PATH CPATH=$SDK/include MAKEFLAGS= \
    cargo build --release -p unim-voice --features vulkan
  ```

- `--backend vulkan`을 줘도 Vulkan 없이 빌드한 판은 조용히 CPU로 돈다. 백엔드 이름은 로그로만 확인할 수 있다.

## 3. 실세션 교체 절차

- `unim-voice --serve`는 systemd 유닛이 아니라 **D-Bus 활성화**로 뜬다.
  - 서비스 파일은 `~/.local/share/dbus-1/services/org.atit.unim.Voice.service`이고, 모델은 `Exec=` 줄의 `--model`로 정한다.
- 순서는 이렇다.
  1. 지금 바이너리와 서비스 파일을 `~/backup/unim-voice-live-20261124-010907/`에 `*.before-<이유>-<날짜>`로 복사한다.
  2. RESTORE.md에 되돌리는 방법을 적는다.
  3. 새 바이너리를 `install -m755`로 `~/.local/bin/unim-voice`에 깐다.
  4. 서비스 파일의 `--model`을 바꾼다.
  5. `pkill -x unim-voice`로 지금 서비스를 끈다.
  6. `gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus --method org.freedesktop.DBus.StartServiceByName org.atit.unim.Voice 0`로 다시 띄운다.
  7. `journalctl --user --since -30s | rg 'unim-voice: (모델 구조|준비됨)'`로 구조와 백엔드를 확인한다.
- 새 바이너리는 whisper 모델도 그대로 받는다. 모델만 되돌릴 때는 `--model` 한 줄만 바꾸고 5~7을 하면 된다.

## 4. 속도 (RTF, 낮을수록 빠름, 로드·예열 제외)

| 장비 | 모델 | GPU(Vulkan) | CPU |
|---|---|---|---|
| gofu (RTX 5060 Ti) | whisper-turbo 구음장애판 Q8_0 | 0.013~0.015 | 약 0.74 |
| gofu | Qwen3-ASR 0.6B 구음장애판 Q8_0 | 0.017~0.018 | 0.21~0.30 |
| 회사 PC (i3-10100, UHD 630) | whisper-turbo 구음장애판 Q8_0 | 1.84~2.87 | 0.89~1.30 |

- 첫 파일은 예열이 섞여 높게 나온다(Qwen GPU 첫 문장 0.13). 비교는 두 번째 파일부터 한다.
- **내장 GPU는 CPU보다 느릴 수 있다.** UHD 630에서 Vulkan이 CPU의 약 2배 느렸다. Windows 기본 백엔드는 "별도 그래픽카드가 있을 때만 GPU"가 맞다.
- CPU만 있는 PC에서 whisper-turbo는 RTF 1 안팎이라 겨우 실시간이다. 0.6B급 모델(Qwen)은 CPU에서 약 3배 빠르다. 낮은 사양용 후보다.

## 5. Windows 이식 (S0 탐침)

### 5.1 CI (`.github/workflows/windows-voice.yml`)

- ggml-vulkan은 `find_package(SPIRV-Headers CONFIG)`를 부른다. stripdown한 LunarG SDK에는 그 설정 파일이 없다.
  - KhronosGroup/SPIRV-Headers를 SDK와 같은 태그(`vulkan-sdk-<버전>`)로 받아 `cmake --install`한 뒤 `CMAKE_PREFIX_PATH`에 더한다.
- `transcribe-cpp-sys` 0.4.1의 `dynamic-backends`는 `OUT_DIR`에서 4단계 위를 프로필 폴더로 보고 DLL을 복사한다.
  - 새 cargo build 폴더 배치(`build/<crate>/<hash>/out`)에서는 그 자리가 `target/release/build/`다. zip 단계는 `target/release/*.dll`과 `target/release/build/*.dll`을 둘 다 본다.
  - 레지스트리 crate의 build.rs 경고는 cargo가 숨긴다. 그래서 DLL이 어디 떨어지는지는 진단 출력으로 직접 찍어 봐야 알 수 있다.
  - PowerShell `-match '\\build\\'` 같은 경로 필터는 모든 경로에 걸려 전부 빠졌다. 이름(`^(transcribe|ggml.*)\.dll$`)으로 거른다.
- `unim-settings`는 Windows에서 `unim_gui_common`을 쓸 수 없다. `voice_probe.rs`가 Linux 쪽을 다시 내보내고, 다른 OS에는 대체 구현(빈 `enum GpuProbe {}` 등)을 둔다.
  - `if cfg!(...)`가 아니라 `#[cfg(...)]` 블록이어야 컴파일된다.

### 5.2 회사 PC 실측 (2026-12-02)

- zip과 DLL은 그대로 떴다. Vulkan 장치(UHD 630)도 잡혔다.
- 전역 단축키 `Ctrl+Alt+Space`는 다른 프로그램이 이미 쓰고 있어 `RegisterHotKey`가 1409로 실패했다. 단축키는 설정에서 바꿀 수 있어야 한다.
- Defender는 반응하지 않았다. 다만 Syncthing으로 옮긴 파일에는 인터넷에서 받았다는 표시(Zone.Identifier)가 없다. 그래서 SmartScreen "알 수 없는 게시자" 창은 시험되지 않은 셈이다. 브라우저로 받은 zip으로 다시 봐야 한다.
- 시험 음성은 Windows TTS로 만들었다. 인식 품질 판단에는 쓸 수 없다.
- 큰 파일은 Syncthing `cowork` 폴더(`~/cowork/`)로 옮기면 GitHub 로그인 없이 회사 PC에 닿는다.
  - 대신 gofu·cube에도 복제된다. 시험이 끝나면 지운다.
  - 회사 PC 에이전트가 zip을 그 폴더 안에 풀면 DLL까지 되돌아 동기화된다. 동기화 폴더 밖에 풀라고 미리 말한다.
- 구음장애판 모델(AI Hub 데이터로 학습)은 약관을 확인하지 않았다. 개인 시험에만 쓰고 배포물·CI에 넣지 않는다.

## 6. 데몬 PID 파일과 시험 환경

- D-Bus 활성화는 `unim-daemon -n --replace`로 데몬을 띄운다. `--replace`는 PID 파일이 가리키는 프로세스를 끈다.
- 예전에는 PID 파일이 하나뿐이었다. 그래서 `dbus-run-session` 같은 다른 버스(중첩 셸·시험 환경)에서 뜬 데몬이 **실제 세션 데몬을 SIGTERM으로 죽였다**(2026-12-01, 12-02 두 번).
- 지금은 버스마다 PID 파일이 따로 있다.
  - 기본 버스(`unix:path=$XDG_RUNTIME_DIR/bus`)는 예전 이름 `unim-daemon.pid`를 그대로 쓴다.
  - 다른 버스는 주소의 FNV-1a 64비트 해시로 `unim-daemon-<hex>.pid`를 쓴다.
- 중첩 셸은 버스와 설정은 격리돼도 **오디오는 실제 PipeWire**에 붙는다. 볼륨·마이크 시험은 가짜 `pactl`로 한다.

## 7. 인식 모델 선택 (`engine.voice.model`)

- 값: `auto`(기본) · `whisper-turbo` · `whisper-turbo-ko-dys` · `qwen3-asr-0.6b-ko-dys` · `qwen3-asr-0.6b` · `cohere-transcribe-2.0-nano`. 필드 부재·알 수 없는 값은 `auto`. CLI `unim-cli config set voice-model <값>`, 설정 앱 "인식 모델" 콤보(GTK·Slint), D-Bus `GetConfig`/`SetConfig` 키 `voice_model`, `unim-voice --voice-model <값>`.
- 파일 이름: `whisper-large-v3-turbo-Q8_0.gguf` · `whisper-turbo-ko-dys-Q8_0.gguf` · `qwen3-asr-0.6b-ko-dys-Q8_0.gguf` · `qwen3-asr-0.6b-Q8_0.gguf` · `cohere-transcribe-2.0-nano-Q8_0.gguf`. `~/.local/share/unim/models/`(Windows `%LOCALAPPDATA%\unim\models\`) → `/usr/share/unim/models/` 순으로 찾는다.
- 자동: **실제로 쓰는 장치**로 정한다. 연산 장치가 `cpu` 면 CPU, `gpu` 면 GPU(내장 그래픽 포함)가 있을 때 GPU, `auto` 면 **별도 그래픽카드**가 있을 때만 GPU다(Vulkan 이 빠진 빌드는 GPU 없음 → CPU). GPU 면 whisper 구음장애 → whisper 기본 → Cohere Nano → Qwen 구음장애 → Qwen 기본, CPU 면 Qwen 구음장애 → Cohere Nano → Qwen 기본 → whisper 구음장애 → whisper 기본 중 처음 있는 파일.
  - Qwen 기본판(`Qwen/Qwen3-ASR-0.6B`, Apache-2.0)은 구음장애판과 구조가 같아 속도가 같고, 2026-12-07 측정(FLEURS·육성 각 10문장, CER)에서 구음장애판과 같거나 조금 나았다: FLEURS 11.8~12.3% 대 13.6~14.1%, 육성 24.4~26.4% 대 25.1~26.8%. 구음장애판 배포가 막혀도 CPU 기본 모델로 쓸 수 있다.
  - Cohere Transcribe 2.0 Nano(`handy-computer/cohere-transcribe-2.0-nano-gguf`, Apache-2.0, 구조 `cohere_v2`, transcribe.cpp 0.6.0 이상 필요)는 2026-12-08 로컬 시험(FLEURS ko 10문장)에서 CER 10.0%(Qwen 11.8%, whisper 10.7%), CPU 가 Qwen 보다 3~4배 빠르고 528MB 라서 CPU 기본 권장이 되었다. 숫자는 아라비아 숫자로 적고, 공통 `vocabulary`(단어목록)는 무시한다. `unim-voice` 는 0.6.0 때문에 Rust 1.82 가 필요하다(`rust-version` 을 이 패키지만 올림).
  - 내장 그래픽만 있으면 `auto` 는 모델만이 아니라 **실행도 CPU** 로 한다(`main.rs` 가 `Asr::load` 에 `Cpu` 를 넘긴다). 까닭: 회사 PC UHD 630 에서 whisper 가 CPU 보다 약 2배 느렸다(RTF CPU 0.89~1.30, Vulkan 1.84~2.87). 내장 그래픽을 쓰려면 연산 장치를 `gpu` 로 못 박는다.
- 특정 모델을 골랐는데 파일이 없으면 stderr 경고 후 자동으로 내려간다. `--model <경로>` 는 항상 이긴다. 시작 로그에 고른 id·장치·경로를 찍는다(`unim-voice: 모델 선택 …`).
- 반영: 데몬 엔진 워커가 설정 파일 변경을 감지해 `backend` 와 똑같이 `model` 이 바뀌면 떠 있는 음성 서비스에 `Quit` 을 보낸다. 다음 토글 때 새 설정으로 다시 뜬다(`unim-voice --serve` 는 시작 때 한 번만 설정을 읽는다). 코드: `crates/linux/unim-dbus/src/engine_worker.rs`, `crates/voice/unim-voice/src/model_path.rs`(`resolve_for`).
- 아직 안 한 곳: 트레이 팝업 메뉴(`unim-popup-service` voice_menu)·GNOME 확장 패널은 `backend` 만 노출한다.

### 7.1 받을 수 있는 모델(카탈로그)과 고정 커밋 (0.5.0)

`unim::voice_models::CATALOG`(`crates/voice/unim-asr/src/catalog.rs`, 코어가 다시 내보냄)가 단일 출처다. 받기 주소는 `https://huggingface.co/<repo>/resolve/<커밋>/<파일>` — **`main` 이 아니라 40자 커밋 해시로 고정**하고, 크기·sha256 도 같이 박는다(저장소가 바뀌어도 같은 바이트만 받는다).

| id | repo | 커밋 | 파일 | 크기(바이트) | 라이선스 |
|---|---|---|---|---|---|
| `whisper-turbo` | `handy-computer/whisper-large-v3-turbo-gguf` | `18ada752005f5fddef499256f9a458d0b37a203a` | `whisper-large-v3-turbo-Q8_0.gguf` | 886,381,728 | MIT |
| `qwen3-asr-0.6b` | `handy-computer/Qwen3-ASR-0.6B-gguf` | `7e7c69a577fa2725dfedbe34b5e999336e30a19b` | `Qwen3-ASR-0.6B-Q8_0.gguf` | 850,423,456 | Apache-2.0 |
| `cohere-transcribe-2.0-nano` | `handy-computer/cohere-transcribe-2.0-nano-gguf` | `e964315c3683c5c767418452ccce0819f455ac11` | `cohere-transcribe-2.0-nano-Q8_0.gguf` | 527,797,280 | Apache-2.0 |

sha256 은 각각 `257aa7ec9121c22c167d5e2c49e3e76b4ba0e6e27ebc13074eba0a80f8190220`, `f081b2d5e23bd669d92cc331d722a8a0681943b8e6f34b48996fd5c319b5acd8`, `2afb16bce03e75f2c25aefc3dbc0eaba8734a98a6ddb3bba50147d6b6fcbcd89`. 권장은 `recommended(gpu)`: GPU 면 whisper-turbo, CPU 면 Cohere Transcribe 2.0 Nano.

- **Qwen 파일 이름 바꿈**: 받는 이름은 `Qwen3-ASR-0.6B-Q8_0.gguf` 다. (2026-12-19 정정: `file_names` 는 없어졌고 카탈로그 항목은 파일 이름 하나만 안다. 예전 소문자 이름 `qwen3-asr-0.6b-Q8_0.gguf` 는 카탈로그 모델로 잡히지 않고 `local:` 모델로 보인다. 카탈로그 파일과 이름이 대소문자만 다른 파일은 `local:` 목록에서 뺀다 — Windows 에서 같은 파일이 두 번 보이지 않게.) 이름 규칙을 건드릴 때는 `model_path.rs`(unim-voice)가 아니라 `crates/voice/unim-asr/src/catalog.rs` 를 고친다.
- **구음장애판은 받을 수 없다**: `whisper-turbo-ko-dys`·`qwen3-asr-0.6b-ko-dys` 는 코드(설정값·`auto` 순서·모델 경로)에는 남아 있지만 **카탈로그에 없다.** `--download-model` 은 `unknown-model` 로 거절하고, 설정 앱·CLI 는 목록에 올리지 않으며, `remove_user_copy` 도 카탈로그 밖 id 는 오류다. **받을 곳(URL·저장소)을 사용자 문서·도움말·코드 어디에도 적지 않는다**(배포 조건 문의 답장 전까지 §1.2). 사용자 문서(`docs/user/**`, README, 도움말, CHANGELOG)에도 이 모델을 언급하지 않는다.
- **`--download-model <id>` 줄 규약**(`crates/voice/unim-asr/src/download.rs` 머리말, 표준 출력의 탭 구분 줄 하나가 이벤트 하나): `start<TAB>id<TAB>전체<TAB>이어받기시작`, `progress<TAB>받은<TAB>전체`(250ms 에 한 번 이하), `verify`, `done<TAB>경로`, `error<TAB>code[<TAB>상세]`(code: `unknown-model`·`busy`·`no-space`·`network`·`http`·`checksum`·`io`). 종료 코드 0 완료 · 1 오류 · 2 알 수 없는 id · 3 표준 출력 닫힘(`.part` 는 남김). 파서는 `unim_gui_common::voice_model_download::parse_line`, 설정 앱(GTK·Slint)과 `unim-cli voice model` 이 같이 쓴다. 이어받기·잠금은 항상 `<파일>.<sha256 앞 8자>.part` 에만 쓰고(핀이 바뀌면 옛 조각을 이어 받지 않게. 옛 이름 `<파일>.part` 는 받기 시작·지우기 때 치운다) sha256 이 맞을 때만 이름을 바꾼다. 프록시는 `HTTPS_PROXY`. 동의는 호출한 쪽(설정 앱 동의창·CLI 확인 질문)이 받는다 — 받는 쪽은 묻지 않는다.

### 7.2 모델 없음·받기 뒤의 서비스 동작

`unim-voice --serve` 는 모델 없이도 뜨고, 켜 달라는 요청에서 모델이 없으면 D-Bus 시그널 `ModelMissing()` 을 낸다(막대는 "눌러서 설정에서 받기"). 받기가 끝나거나 파일을 지워도 서비스를 내리지 않는다. 쉬는 동안 켜 달라는 요청마다 모델 경로를 다시 풀어, 바뀌었으면 다시 올린다(`--voice-model` 로 못 박지 않았으면 설정의 모델도 다시 읽는다). 받는 중(조각 파일이 잠겨 있으면) 지우기는 거절한다. 규약: `docs/dev/architecture/IME_BEHAVIOR.md` §3.13.1.

### 7.3 고정 커밋 올리는 법

모델 저장소에 새 판이 나와 올릴 때는 **커밋·sha256·크기 셋을 반드시 함께** 바꾼다(`CATALOG` 의 한 항목).

1. 새 커밋 해시를 정한다(HF 저장소의 커밋 목록). 파일 이름이 바뀌면 `file` 을 고치고, 옛 이름이 이미 배포됐다면 `file_names()` 에 후보로 남긴다.
2. 그 커밋의 파일을 받아 `sha256sum`·`stat -c %s` 로 크기와 해시를 구한다(HF 의 `x-linked-etag` 와도 맞춘다).
3. `CATALOG` 항목 셋을 고치고 `cargo test -p unim voice_models`(`urls_pin_commit` 이 40자 hex 커밋·64자 소문자 sha256·이름 후보를 검사한다)를 돌린다.
4. 사용자 문서의 크기(약 886MB·850MB)가 달라지면 `docs/user/**` 와 도움말을 고치고 `make help-html` 을 돌린다.
