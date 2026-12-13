# UNIM 음성 입력 — 음성인식(ASR) 엔진·모델 평가 보고서

- 작성일: 2026-11-09 (실험 2026-11-08, gofu)
- 작성: 헤라(Hermes 운영 보좌) — 실제 개발은 Claude Code 담당
- 관련: `ROADMAP.md` ④ 음성 입력, 구현 계획 `docs/dev/architecture/voice-input-plan.md`
- 원자료: `~/work/vibevoice-eval/` (gofu 로컬, 저장소 밖)
  - `RESULTS.md` — 1~6차 실험 전체 기록·재실행 명령
  - `results/*.tsv` — 모델별 인식 원문 (파일명 \t RTF \t 텍스트)
  - `results/cer2.py` — 채점기, `results/run_tc.sh` — transcribe.cpp 일괄 실행
  - `audio/my*.wav`, `audio/my_refs.json` — 기현님 육성 10문장과 정답 (⚠ 개인 음성, 저장소에 커밋 금지)

## 1. 결론

| 항목 | 결정 |
|---|---|
| 추론 엔진 | **transcribe.cpp** (handy-computer, MIT, ggml 기반 C/C++ + 공식 Rust 바인딩 `transcribe-cpp`) |
| 기본 모델 | **whisper-large-v3-turbo Q8_0 GGUF** (`handy-computer/whisper-large-v3-turbo-gguf`, 886MB) |
| 가속 | Vulkan (NVIDIA·AMD·Intel 공통) → 없으면 CPU 자동 전환 |
| 언어 | `language = "ko"` 고정 (자동판별 금지 — §4 참고) |
| 단어목록 | whisper `initial_prompt` 로 전달 (효과 큼: CER 14.9% → 6.4%) |
| 탈락 | VibeVoice 전 계열, Qwen3-ASR(원본·한국어 SFT), Cohere Transcribe, Moonshine-ko |

엔진과 모델을 분리해 두었으므로, 더 나은 모델이 나오면 **같은 녹음으로 재측정 후 GGUF 파일만 교체**한다.

## 2. 평가 방법

- 하드웨어: gofu — AMD Ryzen 5 5600T(6C/12T), RAM 60GB, RTX 5060 Ti 16GB
- 데이터
  - 공개 기준선: Google FLEURS ko_kr test 10문장(낭독체). **스모크 테스트용일 뿐, 모델 선택 근거로 쓰지 않음** — VibeVoice가 여기서 6.7%였으나 실사용 음성에서 무너졌다.
  - **실사용: 기현님 육성 10문장** (9~18초, 16kHz mono, pw-record). 숫자·한영 혼용(GitHub, D-Bus, ZFS)·고유명사(가치이룸센터, 파워싸커, 헤라)·구어체 어미를 섞어 설계.
- 지표: 정규화 CER — 숫자 그룹 쉼표 제거 → 아라비아 숫자를 한자어 읽기로 변환 → 구두점·공백 제거 → 소문자. ("325,000원" = "삼십이만 오천 원")
- 속도: RTF(처리시간 ÷ 음성 길이). transcribe.cpp 수치는 encode+decode만(모델 로딩·첫 실행 셰이더 컴파일 제외, 예열 1회).
- 단어목록: `가치이룸센터, 운영위원회, 헤라, cube, ZFS, unim, D-Bus, GitHub, pull request, 파워싸커, 자립생활센터, 키보드`
  - ⚠ 테스트 문장 속 단어를 그대로 넣었으므로 "단어목록 적용" 수치는 낙관적이다. 실사용에선 사용자 사전으로 같은 효과를 노린다.

## 3. 결과 — 기현님 육성 10문장

### 3.1 transcribe.cpp, Vulkan, Q8_0 (최종 후보 비교)

| 모델 | CER | 단어목록 적용 | RTF | 비고 |
|---|---|---|---|---|
| **whisper-large-v3-turbo** | 14.9% | **6.4%** (`--initial-prompt`) | 0.011 | 채택 |
| Qwen3-ASR-1.7B | 16.6% | 14.2% (`--vocabulary`) | 0.017 | 단어목록이 거의 안 먹힘 |
| Thaki-ASR-KO-1.7B (Qwen3 한국어 SFT) | 18.6% | 16.3% | 0.018 | 원본보다 나쁨 |
| Cohere Transcribe 03-2026 | 21.4% | 미지원 | 0.026 | 일상어도 틀림(회의비→개의 비) |
| Moonshine-base-ko | 47.1% | 미지원 | 0.030 | 사용 불가 |

### 3.2 엔진별 whisper-large-v3-turbo (단어목록 적용, 같은 채점기)

| 엔진 / 장치 | CER | 10초 발화당 처리 | 메모리 |
|---|---|---|---|
| faster-whisper, CUDA fp16 | 4.75% | ~0.2초 | — (NVIDIA 전용) |
| transcribe.cpp, Vulkan Q8_0 | 6.4% | ~0.1초 | 미측정 |
| whisper.cpp, Vulkan (ggml f16) | 8.1% | ~0.9초(로딩 포함), encode 73ms | RAM 0.6GB + VRAM 1.9GB |
| whisper.cpp, CPU 8스레드 | 8.1% | ~8.6초 | RAM 1.8GB |
| faster-whisper, CPU int8 8스레드 | 9.2% | ~4.9초 | — |

- faster-whisper(CTranslate2)가 가장 정확하나 GPU 가속이 **NVIDIA 전용**이고 파이썬 환경(~5.5GB)이 필요 → 배포 대상으로 부적합.
- CPU 전용 PC에서는 10초 발화에 5~9초 대기. 실용 한계선이므로 CPU 모드는 "동작은 함" 수준으로 본다. (transcribe.cpp CPU 수치는 미측정 — 구현 시 측정 필요)
- 4스레드와 8스레드 속도 차이 거의 없음(faster-whisper CPU 기준).

### 3.3 whisper 잔여 오류 (단어목록 적용 후)

- unim → 유님, D-Bus → 디버스/매서드, 자립 → 자유, 입력 → 인력, 키보드 → 큐보드(whisper.cpp만)
- 백업 → backup (단어목록에 영문이 많으면 영문으로 끌려감)
- "운영위원회 회의" → "운영위원회" (중복 어절 누락)
- Qwen3는 자립생활센터·입력수단·"운영위원회 회의"를 맞혔다 → 장기적으로 앙상블/재채점 후보.

## 4. 탈락 사유 — VibeVoice (Microsoft)

| 모델 | FLEURS CER | 육성 CER | 언어 힌트 주입 후 |
|---|---|---|---|
| VibeVoice-ASR-BitNet (VibeASR.cpp, CPU) | 6.7% | 112.5% | 82.0% |
| VibeVoice-ASR-Streaming-1.5B (GPU bf16, VRAM 5.3GB) | 14.7% | 428.8% | 69.2% |

- **언어 고정 옵션이 없다**(모델 카드: "requires no explicit language setting"). 기현님 음성에서 언어 판별이 무너져 베트남어·영어·중국어·힌디어 문장을 생성, Streaming은 무한반복("el chong ×N").
- 유일한 통로인 `context_info`/`--context`에 "The audio is spoken in Korean…"을 넣으면 외국어는 대부분 사라지나, 청취 자체가 틀린다(가치이룸센터→같이 이룬 센서, 자립생활센터→평행자유차갈선사).
- 원본 7B(17GB BF16)는 회의록(화자분리·타임스탬프) 용도로 받아쓰기엔 과함. 출력에 `Speaker 0:`, `[Silence]` 태그가 붙고 띄어쓰기가 사라진다.
- 남은 수단(출력 토큰 제한, 기현님 음성 파인튜닝)은 비용 대비 whisper보다 이득이 없다.

## 5. 기타 조사했으나 제외

- Voxtral Mini 4B Realtime(Mistral): 스트리밍 480ms 지연이 강점이나 공개 한국어 WER 15.7%.
- NVIDIA Parakeet·Canary: 한국어 미지원. IBM Granite Speech·Qwen3-Omni-30B: 과대·한국어 정보 부족.
- whisper-large-v3-turbo 한국어 파인튜닝판(ghost613 등): zeroth 데이터로만 학습 — 미측정, 후속 후보.

## 6. 재현

```bash
cd ~/work/vibevoice-eval
export PAT='audio/my*.wav'
results/run_tc.sh models/tc/whisper-large-v3-turbo-Q8_0.gguf --backend vulkan \
  --initial-prompt "가치이룸센터, 운영위원회, 헤라, cube, ZFS, unim, D-Bus, GitHub, pull request, 파워싸커, 자립생활센터, 키보드" \
  > results/out.tsv
python3 -I results/cer2.py results/out.tsv audio/my_refs.json
```

transcribe.cpp 빌드(시스템 apt 없이): LunarG Vulkan SDK tarball을 풀어 `-DTRANSCRIBE_VULKAN=ON -DVulkan_GLSLC_EXECUTABLE=$SDK/bin/glslc -DCMAKE_CXX_FLAGS=-I$SDK/include`. 양자화 도구는 `-DTRANSCRIBE_BUILD_TOOLS=ON`. 검증 커밋: transcribe.cpp `5700f12`(2026-10-27).
