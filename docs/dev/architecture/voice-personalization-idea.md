# 음성 입력 개인화 — 몇 번 말하고 몇 분 학습해 반영하기 (아이디어, 착수 전)

> 상태: **아이디어 정리만.** 기현님 지시(2026-11-26) "이 아이디어는 잘 정리해서 저장하고 이후 개발로 이어가고,
> 지금은 음성 입력에 집중하자". 음성 입력 본편(`voice-input-plan.md`) 4단계까지 끝난 뒤 착수 여부를 다시 묻는다.

## 1. 목표

인식이 안 되는 단어·문장을 기현님이 **다섯 번 이상 말하면**, **1~5분 학습**으로 다음 받아쓰기부터 반영된다.

- 온디바이스 전용 — 녹음·학습·결과 모두 gofu 안. 클라우드 ASR·외부 전송 금지(본편 규칙 그대로).
- 기현님 육성 녹음과 **그것으로 학습한 어댑터·모델도 개인정보**다. 저장소 커밋·Plaza·외부 전송 금지.
  저장 위치는 저장소 밖(예: `~/work/vibevoice-eval/audio/`, 어댑터는 `~/.local/share/unim/voice-adapters/`).
- 녹음마다 정답 글을 치는 부담이 없어야 한다 — 문장 목록을 한 번 적고, 도구가 문장을 보여 주면 읽기만 한다.

## 2. 현재 기반 (2026-11-25 확인)

| 항목 | 값 |
|---|---|
| 모델 | `whisper-large-v3-turbo-Q8_0.gguf` (`~/.local/share/unim/models/`) |
| 추론 엔진 | transcribe.cpp (`transcribe-cpp`/`-sys` 0.4.2 크레이트), Vulkan |
| GPU | RTX 5060 Ti 16 GB (Blackwell) |
| CUDA | 13.1 툴킷 설치됨 (`/usr/local/cuda`, nvcc·cuBLAS·NVRTC 있음, PATH 에는 없음) |
| PyTorch | 없음 |
| 어댑터 런타임 지원 | **없음** — transcribe.cpp·whisper.cpp 소스에 LoRA 로드 기능 없음 |

## 3. 설계 — 어댑터를 진실로, 합친 모델은 사본으로

1. **학습**: whisper 원본(Hugging Face 가중치)의 attention 선형층(q·k·v·o, 인코더+디코더)에 LoRA(rank 16 안팎).
   맨 앞 합성곱층까지 역전파할 필요가 없다.
2. **반영 — "올릴 때 섞기"(A안, 추천)**: unim-voice(Rust)가 모델을 올리기 전에 원본 GGUF + 어댑터를 섞어
   `/dev/shm` 에 쓰고 그걸 transcribe.cpp 로 올린다. 엔진 무수정.
   - Q8_0 은 32개 블록 int8 + f16 배율 — 풀기·더하기(W + B·A×scale)·다시 묶기가 단순하다.
   - 대상 가중치 약 160개 × rank 16 → 수 초(추정). 메모리 일시 +0.9 GB.
   - 가중치 이름 대응은 transcribe.cpp `scripts/convert-whisper.py` 의 매핑을 따른다.
3. **B안(대안)**: transcribe.cpp 를 갈래 쳐 `src/transcribe-load-common.cpp` 의 가중치 업로드 반복문
   (720~790행 근처, 텐서마다 읽어 `ggml_backend_tensor_set`)에서 직접 섞는다. 효과 같고, 업스트림 갱신 때마다 재적용 부담.
4. 켜기·끄기·되돌리기 = 설정의 어댑터 경로를 넣고 빼기. 어댑터 여러 판 보관 가능.
   **설정을 추가하면 엔진·GUI·CLI 3지점 싱크** 지킨다.

## 4. 학습 프레임워크 — Rust 우선

| 후보 | 판단 |
|---|---|
| **candle** (Hugging Face) | **추천.** 순수 Rust, CUDA, `candle-transformers` 에 whisper 구현, 역전파·AdamW, `candle-lora`. `unim-voice train` 으로 제품에 넣을 수 있다(Python 은 deb 로 못 낸다) |
| burn | 학습 체계 가장 좋음, CUDA·wgpu(Vulkan). whisper 구현을 옮겨야 함 — candle 이 막힐 때 대안 |
| tch-rs | libtorch 2 GB 필요 — 사실상 PyTorch |
| PyTorch + PEFT | 효과 확인은 가장 빠름(하루 빠름). 제품 탑재 불가 |

확인할 위험: candle 의 cudarc 가 CUDA 13·Blackwell(sm_120)을 지원하는지, 16 GB 에 맞는 배치 크기.

## 5. 주의

- **문장당 5회는 적다** — 그 문장만 외우고 다른 말이 나빠질 수 있다(망각). 대책: 평소 녹음 섞기, 낮은 rank·짧은 학습,
  **학습에 안 쓴 녹음으로 전후 오류율 비교 후 나빠지면 버림**을 고리에 넣는다.
- 평소 말투 30~60분을 모으는 화자 적응이 효과가 더 크다(비전형 발화 개인화 연구, 예: Google Project Euphonia).
- 학습 없이 바로 되는 보완책: 교정 사전("틀린 결과 → 바른 글" 후처리), 단어목록(`voice-vocabulary.yaml`, 이미 있음).

## 6. 착수 순서 (승인 후)

1. 저장소 밖 실험 폴더 `~/work/vibevoice-eval/train-rs/` 에서 candle CUDA 빌드 확인.
2. 기존 육성 녹음으로 LoRA 1~5분 학습 → 학습에 안 쓴 녹음으로 오류율 전후 비교.
3. 효과 있으면 unim-voice 에 녹음 도구·`train` 명령·올릴 때 섞기 + 설정 3지점 싱크.
4. 효과 없으면 엔진 작업 중단, 녹음 확대 또는 교정 사전으로.

필요한 내려받기: crates.io 크레이트, Hugging Face 원본 모델(약 1.6 GB). 시스템 설치 없음.
