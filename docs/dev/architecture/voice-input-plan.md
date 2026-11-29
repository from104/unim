# 음성 입력(unim-voice) 구현 계획 — Claude Code 인계용

- 작성: 2026-11-09, 헤라 (조사·실험 담당). **구현은 Claude Code가 한다.**
- 근거 보고서: `docs/references/research/2026-11-08-voice-input-asr-evaluation.md` (반드시 먼저 읽을 것)
- 로드맵 항목: `ROADMAP.md` ④ 음성 입력
- 기준 커밋: develop `ec9a682`
- 사용자: 서기현님. 사지마비라 입에 젓가락을 물고 타자를 친다. 이 기능은 **주 사용자의 핵심 접근성 수단**이다 — 키 하나로 켜고 끄고, 결과가 곧바로 포커스된 앱에 들어가야 한다.

## 0. 작업 규칙 (기현님 상시 지침)

- 로컬 브랜치 `feature/voice-input` 에서만 작업한다. **push·PR·태그·릴리스는 기현님 승인 후.**
- 시스템 설정 변경, 패키지 설치(apt), 서비스 재시작 같은 되돌리기 어려운 조작은 사전 승인을 받는다.
- 기현님 육성 녹음(`~/work/vibevoice-eval/audio/my*.wav`)은 개인정보다. 저장소 커밋, 외부 전송 금지. 회귀 테스트는 로컬 경로를 환경변수로 받아서만 돌린다.
- 클라우드 ASR은 쓰지 않는다. 온디바이스 전용이다(ROADMAP ④ (a) 결정).

## 1. 확정된 결정

| 항목 | 결정 | 근거 |
|---|---|---|
| ASR 엔진 | `transcribe-cpp` crate (transcribe.cpp 공식 Rust 바인딩, MIT, 검증 커밋 `5700f12`) | 단일 ggml 엔진으로 whisper·Qwen3 등 교체 가능. Vulkan/CUDA/ROCm 지원 |
| 기본 모델 | `whisper-large-v3-turbo-Q8_0.gguf` (886MB, HF `handy-computer/whisper-large-v3-turbo-gguf`) | 육성 CER 6.4%(채점 문장 속 단어목록 — 낙관치), RTF 0.011 |
| 언어 | `RunOptions.language = Some("ko")` 고정 | 자동판별 모델(VibeVoice)이 외국어를 지어냈다 |
| 단어목록 | `RunOptions.family = Whisper(WhisperRunOptions{ initial_prompt })` | 14.9% → 6.4%(목록이 채점 문장 단어라 상한). Qwen3 계열은 `vocabulary`(효과 미미) |
| 가속 | `Backend::Auto` (Vulkan 우선, 없으면 CPU) | AMD·Intel GPU 대응. 단 AMD·Intel 실측은 아직 없음 |
| 프로세스 구조 | **별도 프로세스 `unim-voice`**. 데몬에는 ASR을 넣지 않는다 | 1.6~2GB 모델과 GPU 드라이버 크래시를 입력기 데몬에서 격리 |
| 결과 반영 | 1차 버전은 발화 종료 후 **바로 커밋**. 부분 결과 preedit는 2차 | ROADMAP ④ (b). whisper는 비스트리밍 |

## 2. 아키텍처

```
[단축키/트레이] ──ToggleVoice──▶ unim-voice (상주, 모델 로드 유지)
                                   │ 1) PipeWire 마이크 캡처 16kHz mono f32
                                   │ 2) 정지(키 재입력 or 무음 VAD) → transcribe-cpp run
                                   │ 3) 후처리(공백·구두점 정리)
                                   ▼
                     org.atit.unim.InputMethod.CommitExternalText(text, source="voice")
                                   ▼
            unim-daemon: last_active_input_context_path 로 CommitText 시그널
                                   ▼
            GTK3/4·Qt5/6·XIM·Wayland 프런트엔드 → 사용자 앱
```

### 2.1 데몬 측 — 새 D-Bus 메서드 (unim-dbus)

기존 `commit_emoji` (`unim-dbus/src/service.rs:1895`, `org.atit.unim.InputMethod`)가 이미 같은 일을 한다.
- 마지막 포커스 컨텍스트로 `CommitText` 시그널을 redirect한다.
- 캐시가 비면 경고만 남기고 no-op이다.
이 로직을 **공통 헬퍼로 추출**하고 새 메서드를 추가한다.

```rust
/// 외부 입력원(음성 등)의 텍스트를 마지막 활성 입력 컨텍스트에 커밋.
/// 반환: 실제 커밋 여부. false 사유는 로그로 남긴다.
async fn commit_external_text(&self, text: &str, source: &str) -> zbus::fdo::Result<bool>;
```

필수 조건:
1. **비밀번호 게이트**: 대상 컨텍스트의 `ContentPurpose::should_block_hangul()` (Password·Pin, `src/config.rs:356`)이 참이면 커밋을 거부하고 `false`를 반환한다. 음성 결과가 비밀번호 칸에 들어가면 안 된다.
2. **preedit 정리**: 조합 중인 글자가 있으면 먼저 확정(flush)하거나 비운 뒤 커밋한다. `engine_worker.rs` 의 기존 커밋 경로(~1124행)를 참고해서 순서가 꼬이지 않게 한다.
3. emoji MRU 갱신 같은 이모지 전용 부수효과는 공통 헬퍼에서 뺀다.
4. `unim-dbus/src/client.rs` 의 클라이언트 트레잇에도 같은 메서드를 추가한다. `tests/unim-test-dbus` 에 테스트를 넣는다:
   - 컨텍스트 없음 → false
   - Password 컨텍스트 → false
   - Normal 컨텍스트 → CommitText 시그널 1회

대안 검토: Wayland `zwp_virtual_keyboard`나 `wtype` 같은 키 주입은 쓰지 않는다. 한글 조합과 충돌하고, GNOME에서 막혀 있다. IME 커밋 경로가 정답이다.

### 2.2 unim-voice (새 워크스페이스 멤버)

- 위치: `unim-voice/` (Cargo workspace members에 추가). 바이너리 `unim-voice`.
- 의존성:
  - `transcribe-cpp = { version = "0.4", default-features = false, features = ["vulkan"] }`. macOS용 metal 기본 feature는 끈다.
  - `zbus`: 기존 워크스페이스 버전을 따른다.
  - 오디오 캡처 crate. 후보는 `pipewire` 또는 `cpal`. 기현님 환경은 PipeWire다.
- 상태 머신: `Idle → Recording → Transcribing → Idle`. 녹음 중에 다시 토글하면 정지 후 인식한다.
- D-Bus 서비스 `org.atit.unim.Voice`:
  - `Toggle()`, `Start()`, `Stop()`, `Cancel()`
  - 프로퍼티 `State`
  - 시그널 `StateChanged(state)`, `Result(text)`
  - 인디케이터와 트레이가 `StateChanged`를 구독해서 녹음 중 표시를 띄운다.
- D-Bus auto-activation: popup-service와 같은 방식(`org.atit.unim.PopupService.service`). 첫 호출 때 기동하고 모델은 계속 올려 둔다.
- **예열 필수**: 모델을 로드한 직후 0.5초 무음으로 한 번 돌린다. Vulkan은 첫 실행 때 셰이더 컴파일로 약 9초가 걸린다(실측).
- 모델 경로 탐색 순서:
  1. 설정값
  2. `~/.local/share/unim/models/`
  3. `/usr/share/unim/models/`
  - 모델이 없으면 알림으로 다운로드 방법을 안내한다. 자동 다운로드는 하지 않는다. 할 거면 설정에서 명시적으로 동의받은 경우만.
- 단어목록: 음성 사전 `~/.config/unim/voice-vocabulary.yaml`(YAML 문자열 목록)만 쓴다 — unim 사용자 사전(영어 ATF 화이트리스트)은 섞어도 이득이 없었다(§5.2). 띄어쓰기로 이어 initial_prompt로 넘긴다 — 쉼표로 이으면 whisper가 그 문체를 따라 쉬는 곳마다 쉼표를 찍었다(2026-11-29 실측, 육성 11개: 쉼표 2~3개 → 0개, 낱말 맞은 수 10 → 11). 너무 길면 whisper가 프롬프트를 출력에 섞을 수 있으니 상한을 둔다(예: 200자, 우선순위순).
- 최대 녹음 길이: 30초 정도로 상한을 둔다. whisper 한 창이 30초다. 더 길면 VAD로 쪼개서 이어 붙인다(2차).
- 마이크 점유: 녹음 중일 때만 연다. 상시 대기와 핫워드는 범위 밖이다(ROADMAP ④ 난점).

### 2.3 트리거

- 1차: unim 기존 단축키 체계에 액션 `voice_toggle` 추가. `trigger_action` 이 `"emoji_popup"` 등을 처리하는 match(`service.rs:1631` 부근)에 분기를 더하고 `org.atit.unim.Voice.Toggle` 호출.
  - 기본 키 후보: 기현님은 키 하나 누르기도 비용이 크다 → 단일키(예: 오른쪽 Ctrl 탭 또는 F8) 제안 후 기현님 확인.
- 트레이·인디케이터 메뉴에 "음성 입력" 토글.
- CLI: `unim-cli voice toggle` — Tasker·폰 브리지·스크립트에서 부르기 쉽게.

### 2.4 후처리

- whisper 출력 앞뒤 공백 제거. 숫자는 whisper가 이미 아라비아 숫자로 쓴다(32만 5천 원).
- 2차: 편집 명령 모드("지우기", "쉼표", "줄바꿈")는 ROADMAP ④ (c) — 1차 범위 밖.
- 2차: 알려진 오인식 치환표(유님→unim, 디버스→D-Bus) — 사용자 편집 가능 YAML.

## 3. 단계별 작업 (각 단계 끝에 기현님 확인)

1. **데몬 메서드** `CommitExternalText` + 비밀번호 게이트 + 테스트. `unim-cli` 에 디버그 서브커맨드(`unim-cli commit-text "..."`)를 추가해서 GTK·Qt·터미널·브라우저에서 수동 확인.
2. **unim-voice 최소판**: 파일 입력 → 인식 → 커밋. `--wav path` 옵션.
   - 수용 기준: `~/work/vibevoice-eval/audio/my*.wav` 10개가 CER ≤ 8%(단어목록 포함), 문장당 처리 < 0.5초(Vulkan, 예열 후).
   - 채점: `python3 -I ~/work/vibevoice-eval/results/cer2.py <tsv> ~/work/vibevoice-eval/audio/my_refs.json`
3. **마이크 캡처 + Toggle D-Bus + auto-activation**, 녹음 중 인디케이터 표시.
4. **단축키·트레이·CLI 트리거**, 설정 항목(모델 경로, 백엔드 auto/vulkan/cpu, 단어목록, 최대 길이).
5. **패키징** (2026-11-29 결정·구현, §5.7): **별도 선택 설치 패키지 `unim-voice`**(deb/rpm). 배포 빌드는 Vulkan(GPU) 켬 — `make build-voice`. 모델은 패키지에 넣지 않는다(886MB). 별도 다운로드 스크립트나 안내를 둔다.
6. 2차: 부분 결과 preedit, 편집 명령, 치환표, Windows(TSF) 이식(별도 선택 모듈 — §5.7). transcribe.cpp가 Windows Vulkan을 지원한다.

## 4. 빌드 환경 메모 (gofu에서 확인됨)

- Vulkan 빌드에 `glslc`와 SPIR-V 헤더가 필요하다. gofu에는 `libvulkan-dev`만 있고 `glslc`가 없다.
  - 실험 때는 LunarG SDK를 `~/work/vibevoice-eval/src/vksdk/1.4.363.1/x86_64` 에 풀어서 썼다.
  - `-DVulkan_GLSLC_EXECUTABLE=$SDK/bin/glslc` 와 `-I$SDK/include` 가 필요하다.
  - 빌드 의존성 정식 추가(`glslc`, `spirv-headers`)는 apt 설치라 승인이 필요하다.
  - `transcribe-cpp-sys` 가 CMake로 빌드하므로 환경변수 `VULKAN_SDK=$SDK`와 PATH 설정을 확인할 것.
- 배포판 매트릭스(6종) 빌드 컨테이너에도 위 의존성을 추가해야 한다(`scripts/ci/*`).
- Hermes 셸에서 파이썬을 돌릴 땐 `env -u PYTHONPATH` 가 필요하다(실험 venv 기준. unim 자체엔 해당 없음).

## 5. 결정 사항 (기현님, 2026-11-23)

원칙: **Windows 음성 입력(Win+H)의 단축키·UI를 따른다.** 그 밖의 것은 기현님께 묻는다.

- **단축키 `Super+H`** — 누르면 켜고, 다시 누르거나 `Esc` 로 끈다. GNOME 기본 `Super+H`(창 최소화,
  `org.gnome.desktop.wm.keybindings minimize`)는 해제하고 가져온다. 시스템 설정 변경이라 실제 적용 때 다시 확인받는다.
  Windows 이식(2차) 때는 Win+H 가 OS 소유라 그대로 둔다.
- **UI** — 화면 아래 가운데 작은 마이크 막대(상태: 듣는 중·처리 중). **포커스를 가져가지 않는다**
  (`CommitExternalText` 의 포커스 게이트와 맞물림 — 막대가 포커스를 뺏으면 커밋이 거부된다).
- **종료 방식** — Windows 처럼 말하다 짧게 쉬면 그 구간을 인식해 바로 커밋하고(VAD 구간 분할),
  오래 말이 없으면 저절로 끈다. 쉼 길이·자동 종료 시간은 설정값.
- **모델 배포** — 첫 사용 시 다운로드 **동의창**을 띄우고, 동의하면 내려받는다.
- **CPU 전용 PC** — 지원하되 처음 한 번 "느릴 수 있음" 경고 알림.
- **포커스 게이트** (제안, 기현님 확인 대기) — 포커스가 빠진 칸이면 커밋을 거부한다(직전 창으로 새는 것 방지).
- 1단계 실제 앱 수동 확인(데몬 교체)은 **나중에** — 2단계부터 진행.

### 5.1 환각 방어 (2단계에 포함)

whisper 는 무음·아주 짧은 소리에서 없는 말("시청해 주셔서 감사합니다" 등)을 지어낸다. 쉼마다 바로
커밋하는 방식에서는 그 문장이 대화방에 곧장 들어가므로 두 겹으로 막는다.
- 인식 **전**: 소리 게이트 — 0.3초 미만이거나 RMS 0.005(≈ -46 dBFS) 미만이면 버린다 (`audio::SpeechGate`).
- 인식 **후**: 결과 **전체**가 알려진 환각 문장이면 버린다 (`postprocess::is_hallucination`).
  "감사합니다" 단독도 버린다 — 실제 발화가 사라지는 비용보다 엉뚱한 문장이 들어가는 비용이 크다고 봤다.
- 3단계(VAD 구간 분할) 때 짧은 구간 정확도를 녹음 파일로 따로 잰다 — 6.4% 는 문장 전체 기준이다.
- 인식 **후 ②** (2026-11-27 추가): 결과가 이상해 보이면(`postprocess::suspicion` — 가나·한자·키릴 등 다른 글자,
  쉼표 조각 셋 이상이 단어목록 낱말 그대로, 같은 어절 여섯 번 이상) **단어목록 없이·온도 0** 으로 한 번 더 풀고
  (`Asr::recognize_plain`), 그래도 이상하면 입력하지 않고 `Unrecognized` 시그널 → 막대 "못 알아들었어요 · 다시 말해 주세요".
  까닭: 엔진의 온도 단계 올림(기본 켜짐: 0.2씩, 압축비 2.4·평균 logprob -1.0)은 **모든 단계가 기준을 못 넘으면 마지막
  (온도 1.0) 결과를 그대로 낸다**(`model.cpp` "last-tried tier wins") — 그래서 여러 나라 글과 단어목록 흉내가 섞인 긴 글이
  나왔다. 라틴 글자 비율·말 빠르기는 보지 않는다(기술 용어를 말로 넣고, 기준을 잴 자료가 없음).
  녹음 10개로 옛 판과 결과가 같음(다시 풀기 0번)을 확인.

### 5.2 2단계 실측 (gofu, 육성 10개, 평가와 같은 12단어 프롬프트)

- `transcribe-cpp` 와 `transcribe-cpp-sys` 를 **둘 다 `=0.4.1`** 로 고정한다. 바인딩만 고정하면 -sys 가
  0.4.2 로 풀려 로드 때 "native library version mismatch" 로 실패한다.
- CPU: CER 6.44%, 평균 RTF 0.579 (10초 발화 ≈ 5.8초). 메모리 약 1GB.
- Vulkan: CER 6.44%, 평균 RTF 0.009 (평균 14.8초 문장 ≈ 0.13초). 메모리 약 350MB.
- 단어목록 효과(Vulkan): 목록 없음 14.92% / 사용자 사전(영어 ATF 화이트리스트 91자) 섞음 **15.59%** /
  한국어 고유명사 12개 6.44%. 15.59 vs 14.92 는 10문장 기준 오차 범위라 "이득 없음"으로 본다 → 기본 목록은 **음성 사전 파일만** 쓴다. 정확도는 음성 사전을 채워야 나온다.
  **주의**: 12개 목록은 채점 녹음 10개의 정답 문장에 모두 들어 있는 단어다(2026-11-24 확인, 12/12). 그래서 6.44% 는
  정답을 미리 알려 준 상한에 가깝고, 평소 받아쓰기는 목록 없음(약 15%) 쪽일 수 있다. 채점에 안 쓴 새 녹음으로
  다시 재야 한다(3단계 짧은 구간 측정 때 함께).

### 5.4 3단계 실측 — 쉼 구간 분할 (gofu Vulkan, 육성 10개, 2026-11-24)

- 구현: `unim-voice --serve` = D-Bus `org.atit.unim.Voice`(Toggle·Start·Stop·Cancel, `State`, `StateChanged`·`Level`·`Result`·`Unrecognized`).
  마이크는 녹음 프로그램(`pw-record`→`parecord`→`arecord`) 자식 프로세스 — 빌드 의존성(ALSA·PipeWire 헤더)을
  늘리지 않으려는 것. `UNIM_VOICE_CAPTURE_CMD` 로 가짜 마이크를 꽂을 수 있다(시험용). 말 구간 나누기는 에너지 VAD
  (`vad.rs`: 잡음 바닥 추적 + 시작 3배/유지 2배 이력, 앞 0.3초·뒤 0.2초 여유, 25초 상한, 조용하면 저절로 끔).
- 함정: 이 마이크 녹음은 배경 잡음이 RMS 0.011~0.013 으로 "말 최소 크기"(0.008)보다 크다. 처음 구현은 잡음 바닥을
  말 아닌 틀로만 갱신해서 **모든 틀이 말**로 잡혔다 → 바닥을 판정과 무관하게(내려갈 땐 빨리·올라갈 땐 천천히) 추적.
- 같은 설정 3회 반복 편차: 쉼 0.8초 18.6~19.3% (조각 인식은 실행마다 조금씩 다르다). 통파일은 6.44% 로 매번 같다.
- **조각을 다시 이어 붙여 한 번에 인식하면 5.08%** → VAD 가 말을 잃는 게 아니라, whisper 가 문장 중간에서 잘린 조각을
  못 알아듣는 것이다. 앞 구간 글을 프롬프트 문맥으로 넘기면 오히려 되읊음이 늘어(단어목록 없이 61%) 쓰지 않는다.
- 쉼 길이별(단어목록 있음): 0.8초 — 10개 중 4개가 문장 중간에서 끊김, 약 19% / 1.0초 — 3개 끊김, 13.2% /
  **1.2초 — 끊김 없음, 5.76%** (1.5·2.0초도 같음). → 기본값 **1.2초로 제안**(기현님 확인 대기). 대가: 말을 멈춘 뒤
  커밋까지 1.2초 + 인식 시간. 이 녹음들은 한 문장씩이라 "문장 사이 쉼" 은 검증하지 못한다.
- 환각 방어 두 겹이 분할 실험 내내 한 번도 작동하지 않았다. 소리 게이트 RMS 0.005 가 이 마이크 잡음 바닥(≈0.011)보다
  낮아 아무것도 막지 못한다 — 게이트를 VAD 잡음 바닥 기준으로 바꾸는 걸 다음에 검토.
- L3 e2e: `voice-serve-e2e`(가짜 마이크에 공개 FLEURS 표본) — Toggle → listening → 커밋 → 저절로 끔, gtk3 통과.
- D-Bus 자동 기동: `scripts/org.atit.unim.Voice.service` + `make install-voice`(아직 `install` 에 묶지 않음). 자동 기동 자체는 미실측.
- 실마이크(gofu, 2026-11-24): Vulkan 로드 약 3초, `pw-record` 로 열림, 말 없이 4초 뒤 저절로 끔 — 방 잡음을 말로 잡지 않음.
  꺼진 뒤 `pw-record` 남지 않음. (호스트 데몬이 옛 버전이라 커밋 경로는 미확인 — 데몬 교체 보류 중.)
- 3b 마이크 막대: GNOME 확장 `voice_bar.js` — `StateChanged` 구독, 화면 아래 가운데, `reactive: false`(포커스 안 뺏음),
  unim-voice 이름이 사라지면 숨김. headless GNOME Shell 스모크(`scripts/smoke-gnome-extension.sh`)에 가짜 시그널을 흘려
  표시 경로 실행 확인. **화면 모양은 미확인**(실세션 확인 때). X11·다른 데스크톱용 막대는 아직 없다.

### 5.5 실세션 실발화 (gofu GNOME, 기현님, 2026-11-25)

- 1차(쉼 1.2초): 66초에 커밋 10번, 한 번에 5~11자 — 기현님 말은 문장 안에서도 1.2초 넘게 쉬어 한두 마디씩 잘렸다.
  이름 "서기현" 이 기하니·기한·기원·파워 기현으로, "내 이름은" 이 Instagram·대유는다로 틀렸다(이름이 단어목록에 없었음 +
  맥락 없는 조각).
- 2차(쉼 2초 + 단어목록에 서기현): 136초에 커밋 12번, 대부분 17~48자 — 기현님 평가 "잘 인식하네". → **기본 쉼 2초로.**
- 막대: "잘 보였지만 작아서 안 보였다", 듣는 표시·대기·인식 중·입력함을 직관적으로 — 크게(동그라미 56px·제목 22px) 다시 짜고,
  상태별 색(대기 파랑·말함 빨강·인식 노랑·입력 초록·실패 주황), 소리 막대(`Level` 시그널, 약 0.1초마다), 인식 중 물결,
  입력함 + 들어간 글을 1.8초 보인다. `Result` 시그널에 `committed` 를 더했다(거부면 "입력칸을 눌러 주세요").
- 스모크(`smoke-gnome-extension.sh`)는 Level·Result 도 흘리고, 콜백 안 JS 예외(스택에 확장 경로)를 실패로 잡는다 —
  일부러 넣은 예외를 잡는 것까지 확인.
- 3차(2026-11-27, 재설계 막대·애국가 시험): 막대 "아주 굳". 틀린 말 대부분이 첫소리 치환이라 단어목록에 시험 문장 낱말
  11개를 더했더니(87→143자) 재시험의 한 구간이 여러 나라 글·단어목록 흉내로 무너졌다 → 단어목록을 87자로 되돌리고
  §5.1 인식 후 ② 를 더했다. 시험 문장 낱말을 단어목록에 넣으면 재시험 점수가 부풀므로 하지 않는다.

### 5.3 L3 샌드박스 (docker `unim-l3:base`, 2026-11-23)

`~/.local/share/unim-autotest/l3/run-l3-worktree.sh <작업트리> [앱] [시나리오]` — 작업 트리를 미커밋 포함 그대로
빌드·설치해 Xvfb·격리 세션 버스에서 돌린다(호스트 데몬 무접촉). 시나리오 `tests/harness/scenarios/voice.json`.
잡아낸 결함 두 가지:
- GTK4 는 포커스 없는 입력칸도 `set_cursor_location` → `ReportCursorRect` 를 보내 `last_active` 를 덮어쓴다 →
  포커스 게이트가 거부. 워커가 마지막 FocusIn 컨텍스트(아직 포커스 중)로 대체하도록 고침.
- GTK3·GTK4·XIM 은 `UpdatePreeditText` 시그널을 구독하지 않아, 조합 중 외부 커밋 뒤 조합창("한")이 남았다.
  Qt 는 commit 이벤트가 조합을 대체하는 의미라 정상. GTK 는 `on_commit_text` 에서 **확정 글자가 보이는 조합
  글자와 같을 때만** 조합창을 비우게 고침(이모지·한자 클릭·늦은 Reset 메아리는 기존 동작 그대로).
  XIM 은 **데이터 결함**이었다: 조합창 "한" 이 남고 다른 칸 클릭(Reset) 때 다시 커밋돼 " 음성한" 이 됐다.
  고침(2026-11-23 승인): `third_party/xim` 포크에 순수 추가 패치 0002(`XimConnections::input_contexts_mut`)를
  넣어 살아 있는 IC 를 데몬 컨텍스트 경로로 찾고, 확정 글자 = 조합 글자면 조합창을 지운다. 이때 **확정을 두 번
  연달아 보내면 앱에서 순서가 뒤집힌다** — libX11 은 아직 읽지 않은 XIM_COMMIT 을 목록 앞에 끼워 쌓는다(LIFO,
  `imDefLkup.c` `_XimRegCommitInfo`). 그래서 뒤따르는 외부 글자를 80 ms 까지 기다려 **한 번에** 커밋한다.
  `client_win` 으로 IC 를 찾으면 Xvfb 가 끊긴 클라이언트의 XID 를 다시 내줘 남은 연결과 겹친다(실측).
  L3 xim 전체 23 통과·실패 0.
- 시험 밖 경로: GNOME 확장은 CommitText·UpdatePreeditText 둘 다 처리하고 FocusIn/Out 을 보낸다(코드 확인, 실세션 미확인).
  Wayland 프런트엔드(wlroots)는 CommitText 시그널을 구독하지 않아 **음성 글이 도착하지 않는다** — 미지원.

### 5.6 마이크 막대를 팝업처럼 — 환경별 렌더러 (2026-11-25, 기현님 "기존 한자나 이모지 팝업처럼")

한자·이모지 팝업의 "단일 SoT, 다중 렌더러"(POPUP_SPEC §12.3)를 그대로 따른다. 상태의 출처는 unim-voice 의
D-Bus 시그널(`StateChanged`·`Level`·`Result`·`Unrecognized`) 하나이고, 그리는 곳만 환경별로 나뉜다. 데몬은 거치지 않는다.

| 환경 | 렌더러 | 포커스를 안 뺏는 방법 |
|---|---|---|
| X11 (GNOME·KDE·XFCE 등) | popup-service `popup/voice.rs` (GTK4) | override-redirect + 포커스 불가 창, 바깥 클릭 감시 없음 |
| Wayland — layer-shell 컴포지터(KWin·wlroots) | popup-service `popup/voice.rs` | layer-shell Overlay, `KeyboardMode::None` (기능 `wayland-backend` 빌드 때만) |
| Wayland — GNOME | 확장 `voice_bar.js` | Chrome actor, `reactive: false` |
| Wayland — layer-shell 없음 | 그리지 않음 | 일반 창으로 떨어지면 포커스를 뺏으므로 |

- 확장은 `isWaylandCompositor()` 일 때만 막대를 만든다(PopupView 와 같은 분기) — GNOME X11 에서 막대가 두 개 뜨지 않게.
- popup-service 는 GNOME Wayland(`is_gnome_wayland()`)에서는 시그널을 아예 듣지 않는다.
- popup-service 가 **unim-voice 를 깨우지 않는다**: 시그널은 match rule 로만 받고, 처음 상태는 이름에 주인이 이미 있을 때만
  그 고유 이름으로 `Properties.Get` 한다. 가짜 `org.atit.unim.Voice` 활성 파일을 둔 격리 세션에서 popup-service 를 띄워도
  활성되지 않음을 확인했다.
- 모양·글·색은 확장과 같다(6상태, 결과 1.8초, 28자). 막대 너비는 460 px 로 고정한다 — override-redirect 창은 크기가
  바뀌어도 다시 가운데로 오지 않아서, 긴 입력 글은 말줄임으로 자른다.
- 시험: `scripts/ci/functional-test.sh` 에 `UNIM_POPUP_SERVICE_BIN` 을 주면 세션 안에 popup-service 를 띄우고,
  harness `voice_serve` 가 듣는 동안 막대 창(제목 `unim-voice-bar`)이 보이는지까지 본다. 막대가 뜬 채 글이 들어가면
  포커스를 안 뺏은 것이다.
- 미검증: KWin·wlroots Wayland 실기. 그리고 Wayland 프런트엔드가 CommitText 를 받지 않아 그쪽은 글 입력 자체가 아직 안 된다.
- POPUP_SPEC §12.3.1 에 음성 막대 표를 더했다(기현님 승인 2026-11-26).
- 연산 장치 설정(`engine.voice.backend` = auto|gpu|cpu, 2026-11-29): CPU(Ryzen 5 5600T) CER 3.73% 로 GPU 와 같고 처리 시간은 말한 길이의 평균 0.57배(최대 0.88배, 육성 10개) vs Vulkan(RTX 5060 Ti) 0.010배. GPU 없는 PC 에서도 쓸 만하다고 보고 설정으로 고르게 했다. 동작·GPU 감지(`--list-devices`)는 IME_BEHAVIOR §3.13.

### 5.7 패키징 결정 — 별도 선택 모듈 (2026-11-29, 기현님 "별도의 unim-voice 패키지로 분리해라. 윈도우도 모듈처럼.")

- **Linux**: 바이너리 패키지 `unim-voice`(deb·rpm 각 1개, 배포판 6종 모두)로 분리한다. `unim` 메타 패키지는 끌어오지
  않고 `Suggests` 만 건다. 내용물은 `/usr/bin/unim-voice` 와 D-Bus 서비스 `org.atit.unim.Voice.service`
  (`Exec=/usr/bin/unim-voice --serve`). Depends 는 `unim-common (= 같은 버전)` + 공유 라이브러리(libvulkan1 은 shlibs),
  Recommends 는 Vulkan 드라이버(`mesa-vulkan-drivers | vulkan-icd`).
- **Vulkan 빌드가 배포 기본**: `make build-voice` = `cargo build --release -p unim-voice --features vulkan`.
  GPU 가 없으면 런타임에 CPU 로 내려가므로 한 패키지로 둘 다 된다. 빌드 의존성은 `glslc`·`spirv-headers`·`libvulkan-dev`
  (Fedora/EL: `glslc`·`spirv-headers-devel`·`vulkan-loader-devel`). 일반 `make build` 는 개발 편의상 GPU 없이 함께 빌드하되,
  패키지 빌드(debian/rules·spec)는 워크스페이스 빌드에서 unim-voice 를 빼고(`CARGO_WS_EXTRA="--exclude unim-voice"`)
  Vulkan 으로 따로 빌드한다(whisper.cpp 이중 컴파일 방지).
- **모델은 패키지 밖**(약 886MB): 사용자가 받아 `~/.local/share/unim/models/` 에 둔다.
- **`install.sh`**: 기본은 unim-voice 제외, `--with-voice` 로 포함(이미 설치돼 있으면 업데이트에 함께 올림).
  릴리스 자산 개수 기대치: 레그당 .deb·.rpm 11→12, 팬인 합계 33→36.
- **Windows**: 아직 미구현(코드 이식 없음). 이식 때도 **본 MSI 와 분리된 선택 구성요소**로 낸다 — 별도 MSI 또는 MSI 의
  기본 꺼진 Feature 중 하나(방식은 이식 때 정한다). 현재 windows-msi.yml·WiX 는 unim-voice 를 끌어들이지 않는다(확인함).
