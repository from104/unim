# 온디바이스 한국어 ASR 모델 광범위 조사 (2026-11-30)

조사 시점: 2026-11-30. 모든 수치는 아래 출처(Hugging Face 모델 카드·GitHub·arXiv)를 이번 세션에서 직접 읽은 것이다. 확인하지 못한 항목은 "미확인"으로 적었다. 모델을 내려받거나 실행하지 않았다(조사 전용). 비교 기준은 기현님이 gofu에서 잰 육성 10문장 정규화 CER(whisper-large-v3-turbo Q8_0 14.9%, 단어목록 시 6.4%, 띄어쓰기 단어목록 3.73%)이다.

## 0. 요약

### 결론
- **whisper-turbo "계열"을 버릴 이유는 없고, 가중치만 한국어/구음장애 파인튠으로 바꿔 시험할 가치가 크다.** 같은 아키텍처라 런타임·hotword(initial prompt) 경로가 그대로 유지된다.
- 단일 신모델로 whisper-turbo 를 대체할 만한 것은 이번 조사에서 확인되지 않았다. 일반 한국어 정확도가 좋은 신작은 대부분 (a) 우리 런타임에 없거나, (b) VRAM 에 안 들어가거나(Nemotron 30B), (c) 정확도가 whisper 보다 낮거나(Nemotron streaming 0.6B, Voxtral Realtime), (d) 언어 지정이 안 된다(Voxtral Realtime, VibeVoice).
- **가장 눈에 띄는 발견: `PL-HFT` 가 2026-11-17~18 에 AI-Hub 구음장애 음성 + 일반 음성으로 whisper-large-v3-turbo / Qwen3-ASR-0.6B / Nemotron streaming / Omnilingual 에 LoRA 를 건 한국어 구음장애 모델 8종을 공개했다.** 화자 분리 test 에서 구음장애 CER 이 whisper-turbo 4.45%→0.59%, Qwen3-ASR-0.6B 4.26%→0.79% 로 내려갔다(자체 보고, 읽기 대본 위주). 기현님 사용 목적에 가장 직접적이다.

### 추천 후보와 시험 순서 (육성 10문장 세트로 동일 조건 비교)

| 순위 | 후보 | 왜 | 바로 쓸 수 있나 |
|---|---|---|---|
| 1 | `PL-HFT/whisper-large-v3-turbo-ko-dysarthria` (MIT, fp16 1.6GB) | 현 기본 모델과 같은 구조. 구음장애 CER 4.45→0.59%, 일반 발화 1.89→1.53%, 외부 강의 14.82→11.69%. initial prompt(단어목록) 경로 유지 | safetensors 만 공개. whisper 변환기로 GGUF Q8_0 변환 필요(미검증). 런타임 변경 없음 |
| 2 | `TeamUNIVA/qwen3_asr_1.7b_ko` (Apache-2.0) | 공개 한국어 비교(kocer)에서 KsponSpeech 6.1/6.5%로 whisper-large-v3 11.1/11.9% 보다 크게 낮다. 같은 Qwen3-ASR 구조라 runtime 이 이미 지원 | GGUF 없음 → 변환 필요. 단, Thaki 파인튠이 기현님 목소리에서 base 보다 나빴던 전례(18.6 vs 16.6)가 있어 공개 벤치 이득이 육성으로 옮겨지는지 확인 필요 |
| 3 | `PL-HFT/qwen3-asr-0.6b-ko-dysarthria` (Apache-2.0, 0.6B) | 가장 빠르고 작음. 구음장애 4.26→0.79%. 단 Qwen 계열은 단어목록이 거의 안 먹힌 기존 관찰이 있음 | `-hf` 형식(transformers) 체크포인트라 기존 GGUF 변환 경로와 텐서 이름이 다를 수 있음(미확인) |
| 4 | `BuzzASR/korean` (MIT, whisper-large-v3 기반 1.54B) | FLEURS/CommonVoice 에서 whisper-large-v3 대비 CER 개선(4.61 vs 5.72, 자체 보고). 그러나 KsponSpeech 는 9.6~10.1 로 Qwen 파인튠보다 못하고 전화 음성은 base 보다 안 낫다. turbo(디코더 4층)가 아니라 large-v3(32층)라 느림 | safetensors 3.09GB, GGUF 변환 필요. 카드가 beam search(num_beams=5)를 권장 |
| 5 | `nvidia/nemotron-3.5-asr-streaming-0.6b` GGUF (스트리밍 필요 시만) | 진짜 스트리밍(80ms~1.12s 청크), GGUF 가 이미 있고 transcribe.cpp 가 지원. 한국어 FLEURS CER 7.1~7.6%로 정확도는 whisper/Qwen 보다 낮음, hotword 없음 | 가장 바로 쓸 수 있음(Q8_0 751MB). 0.4.1 에서 동작 여부는 확인 필요(문서는 main 기준) |

그 밖에 시험 가치가 있는 것: `Fun-ASR-MLT-Nano-2512`(800M, hotword 지원, GGUF 있음, 한국어 수치 미확인), `SenseVoiceSmall`(234M 급, Zeroth 2.4% 로 읽기 음성은 강하나 자유 발화 KsponSpeech 13.4%, hotword 없음). 지켜볼 것: `Nemotron-3.5-Transcribe-30B-A4B`(한국어 FLEURS CER 2.78% 로 이번 조사 최고지만 16GB VRAM 에 안 들어가고 runtime 미지원).

### "5회 발화 → 1~5분 LoRA" 계획에 대한 경고 (4장 상세)
유일하게 확인된 단일 화자 구음장애 적응 연구(독일어, 2026-06)는 **1.4시간** 데이터에서 WER 128%→15.8% 를 얻었고, **LoRA(r=8)는 전체 파인튠보다 15~39% 상대 열세**였다. 5회 발화는 그보다 수백 배 적다. 따라서 "사용자 발화 5회 LoRA"만으로는 큰 개선을 기대하기 어렵고, **구음장애 사전 적응된 베이스(PL-HFT) + 사용 중 쌓이는 교정 데이터**가 현실적인 경로다.

---

## 1. 비교표

CER 은 모두 낮을수록 좋다. 서로 다른 정규화·데이터를 쓴 수치는 직접 비교하지 말 것. "kocer" 표는 독립 평가자(Choi Kwan-u)가 같은 조건으로 7개 설정을 잰 것이라 모델 간 비교에 가장 쓸 만하다.

### 1-1. 한국어 공통 비교 (kocer 0.5.x, 한국어 읽기·표기 차이를 오류로 세지 않는 CER %)
| 모델 | Zeroth | FLEURS-ko | CommonVoice-ko | KsponSpeech(clean/other) | 전화(AI-Hub HR) |
|---|---|---|---|---|---|
| TeamUNIVA/qwen3_asr_1.7b_ko | 2.32 | 4.19 | 5.97 | 6.08 / 6.46 | 5.69 |
| Qwen/Qwen3-ASR-1.7B | 2.90 | 4.25 | 6.61 | 8.69 / 8.57 | 10.69 |
| BuzzASR/korean | 3.08 | 4.28 | 3.88 | 10.06 / 9.29 | 5.31 |
| openai/whisper-large-v3 | 2.90 | 4.24 | 5.80 | 11.06 / 11.85 | 4.97 |
| SenseVoiceSmall | 2.40 | 6.81 | 9.68 | 13.26 / 13.77 | 21.29 |

출처: https://github.com/Choi-kwan-u/kocer (README 표, benchmarks/results/tables2.md·kspon_tables.md, 2026-11 확인). 주의: Zeroth 는 학습·평가 문장이 겹쳐(Thaki 카드 감사 항목) 변별력이 낮고, whisper-large-v3-turbo·Nemotron·Voxtral·Fun-ASR 는 이 표에 없다.

### 1-2. 모델 전수
라이선스 표기는 HF 카드/API 기준. "런타임" 열의 "t.cpp"는 transcribe.cpp(main README, 2026-11-29 확인; 최신 릴리스 v0.5.2, 기현님은 0.4.1).

| 모델 (공개일) | 크기 | 라이선스 | 한국어 성능 (출처 수치) | 스트리밍 | hotword/문맥 | 구두점·띄어쓰기 | 파인튠 레시피 | 런타임·GGUF·Windows |
|---|---|---|---|---|---|---|---|---|
| **whisper-large-v3-turbo** (2024-10) | 809M | MIT | 육성 14.9%(기현님 실측). kocer 표에 turbo 는 없음 | 공식 아님(30초 창) | initial prompt(실측 효과 큼) | 출력함 | HF Transformers+PEFT 널리 알려짐 | t.cpp·whisper.cpp GGUF·CT2·ONNX. Windows 가능 |
| **PL-HFT/whisper-large-v3-turbo-ko-dysarthria** (2026-11-17) | ≈809M(fp16 1.62GB) | MIT(+AI-Hub 약관) | 구음장애 test CER 4.45→**0.59**, 일반 1.89→1.53, 외부 강의 14.82→11.69(자체, 화자 분리 split) | 위와 동일 | 위와 동일 | 위와 동일 | LoRA r=64, 1 epoch, A100 10h, 학습 514h | safetensors 만. GGUF 변환 필요 |
| **BuzzASR/korean** (2026-09-08) | 1.54B | MIT | FLEURS 5.16·CV25 4.24(raw, 자체). kocer 위 표 | 아니오 | initial prompt 가능(미확인) | 출력함 | 논문 arXiv:2609.09554(Findings of EMNLP 2026) | CT2·MLX 변환본 있음. GGUF 없음 |
| **Qwen3-ASR-1.7B / 0.6B** (2026-01) | 2.35B(1.7B 판)·0.78B(0.6B) | Apache-2.0 | 위 kocer 표. 기현님 육성 16.6% | **vLLM 백엔드만**(타임스탬프·배치 불가) | 기현님 실측 거의 무효(공식 문서에서 문맥 기능은 이번에 확인 못함) | 출력함 | 공식 SFT 스크립트(JSONL, 단일/멀티 GPU) | t.cpp(Q8_0 2.19GB / 0.6B 850MB)·ONNX int8·CoreML. Windows 가능 |
| **TeamUNIVA/qwen3_asr_1.7b_ko** (2026-10-12) | 2.35B | Apache-2.0 | 위 kocer 표. 자체 CER 한국어 합계 4.83%(base 6.86%) | 위와 동일 | 위와 동일 | 위와 동일 | 위와 동일 | GGUF 없음, 변환 필요 |
| **PL-HFT/qwen3-asr-0.6b-ko-dysarthria** (2026-11-17) | 0.78B | Apache-2.0 | 구음장애 4.26→**0.79**, 일반 4.63→1.97, 외부 강의 12.23→13.11(소폭 악화) | 위와 동일 | 위와 동일 | 위와 동일 | LoRA r=64 | `Qwen3-ASR-0.6B-hf` 기반이라 변환 경로 확인 필요 |
| ThakiCloud/Thaki-ASR-KO-1.7B | 1.7B | Apache-2.0 | 기현님 실측 18.6% | 위와 동일 | 위와 동일 | 위와 동일 | Qwen3 SFT | 평가 완료 |
| Singlate-ASR-Korean-LongDistance-1.7B (2026-11-24) | 1.79B | **CC-BY-NC-4.0** | 원거리·소음에서 base 대비 20~61% 오류 감소(자체). 한영 2개국어로 어휘 축소 | 위와 동일 | 위와 동일 | - | LoRA(RTX 5090 약 121h) | 비상업 → 배포 부적합 |
| **nvidia/nemotron-3.5-asr-streaming-0.6b** (2026-05-15) | 0.64B | OpenMDW-1.1 | FLEURS-ko CER 7.12(1.12s)~7.59(80ms), 자동 언어감지 7.30~8.31 | **네이티브**(캐시 인식 FastConformer-RNNT, 80ms~1.12s) | 없음 | 출력함(PnC) | NeMo(8개 locale 은 파인튠 전제) | t.cpp 지원, GGUF(handy-computer) Q8_0 751MB·Q4_K_M 496MB, ONNX int4도 있음 |
| PL-HFT/nemotron-3.5-asr-streaming-0.6b-ko-dysarthria | 0.64B | other(NVIDIA 조건 상속) | 합산 CER 7.11→6.82, 구음장애 7.42→7.22(**LoRA 효과 미미**) | 동일 | 없음 | - | LoRA | - |
| **nvidia/NVIDIA-Nemotron-3.5-Transcribe-30B-A4B** (2026-10-07) | 총 33.7B, 활성 ≈4.3B | OpenMDW-1.1 | FLEURS-ko CER **2.78**(40개 언어 중 한국어 "Leading") | 아니오(오프라인, 최대 1시간) | **문맥 프롬프트 지원**(contextual transcription) | 출력함 | NeMo | GGUF 있음(IQ4_NL 20.35GB + 인코더 1.67GB, NVFP4 22.8GB). **16GB VRAM 불가**. t.cpp 미지원. 카드에 "RTX 5090: GGML, 네이티브 Windows" 언급 |
| **Voxtral-Mini-4B-Realtime-2602** (2026-01-21) | 4.43B | Apache-2.0 | FLEURS-ko **WER** 15.74(480ms), 14.90(960ms), 19.81(160ms). 한국어가 13개 언어 중 가장 약한 편(오프라인 Voxtral Mini Transcribe 2.0 은 12.29) | 네이티브(지연 240ms~2.4s) | 없음 | - | 공개 레시피 미확인 | t.cpp 지원(Q8_0 4.73GB, Q4_K_M 2.83GB). **언어 자동 감지 전용**(t.cpp 문서) → 언어 지정 불가 |
| **Fun-ASR-MLT-Nano-2512** (2025-12-15) | 800M | Apache-2.0 (GGUF 저장소는 "other" 표기) | 한국어 포함 31개 언어. 한국어 수치 **미확인** | 카드 태그에 streaming(미검증) | **hotwords 인자 지원**, ITN | - | FunASR 레시피 | t.cpp 지원, GGUF Q8_0 891MB·Q4_K_M 557MB |
| **SenseVoiceSmall** (2024-07) | ≈234M급 | FunASR 모델 라이선스(미확인) | 위 kocer 표 | 아니오 | 없음 | ITN 선택 | FunASR | t.cpp·ONNX·litert. 매우 빠름 |
| Cohere Transcribe 03-2026 | 2.07B | Apache-2.0 | 기현님 실측 21.4% | 아니오 | - | - | - | 평가 완료 |
| Reson8/Rumble-2-Flash (2026-10-14) | 0.51B(Qwen3-ASR-0.6B 기반) | Apache-2.0 | 한국어 수치 미공개(리더보드 다국어 표는 de/es/fr/it/nl/pt/hi/zh 만) | 미확인 | 미확인 | - | - | 커뮤니티 GGUF 다수(2026-11). 한국어 품질은 직접 시험해야 함 |
| Edge0/ARK-ASR-3B (2026-06-22) | 4.06B | Apache-2.0 | 한국어 지원 표기만, 수치 미확인 | - | - | - | custom_code | vLLM. GGUF 없음 |
| Edge0/Audio8-ASR-0.1B (2026-07-10) | 0.32B | CC-BY-NC-4.0 | 한국어 지원 표기만 | - | decode-time logit 부스팅 hotword | - | - | 비상업 → 부적합 |
| microsoft/VibeVoice-ASR (2026-01-21) | 8.7B | MIT | 한국어 지원, 수치 미확인. 기현님 시험: 언어 지정 불가로 탈락 | Streaming-1.5B/7B 변형 있음(2026-09, 미조사) | **hotword 지원** | 구조화 출력 | 공식 finetuning 디렉터리 | 큼. t.cpp 미지원 |
| Meta Omnilingual ASR v2 | 300M~7B | Apache-2.0 | 한국어 수치 미확인. PL-HFT 구음장애 LoRA 의 base(1B CTC)는 구음장애 test CER 11.76%로 whisper 보다 훨씬 나쁨 | 아니오(40초 제한) | - | - | fairseq2 레시피 | fairseq2 전용, GGUF 없음 → 비추천 |
| Moonshine-base-ko | 소형 | other | 기현님 실측 47.1% | - | - | - | - | 평가 완료, 탈락 |
| NVIDIA Canary-1b-v2, Parakeet-tdt-0.6b-v3, IBM Granite Speech 4.1 | - | - | 모델 카드에 "Korean" 문자열 0회 → 한국어 미지원으로 판단 | - | - | - | - | t.cpp 지원이나 한국어에는 해당 없음 |

미조사/미확인(이번 세션에서 카드를 읽지 못함): Kyutai STT, Meta MMS, SeamlessM4T v2(알려지기로 비상업 라이선스), Phi-4-multimodal, Gemma 계열 오디오, FireRedASR, Dolphin, 국내 기업 공개 모델. HF 에서 `kakao`/`naver clova`/`upstage`/`SKT` 로 ASR 모델을 검색했으나 결과 0건이었다. 한국어 특화 공개 가중치는 위 파인튠(TeamUNIVA·Thaki·BuzzASR·Singlate·PL-HFT)과 wav2vec2 계열 구형(2022~2024)이 전부였다.

## 2. 리더보드 현황
- **Open ASR Leaderboard**(https://huggingface.co/spaces/hf-audio/open_asr_leaderboard, 스페이스 최종 수정 2026-11-26, 릴리스 v1.16.1/2026-11-18, 논문 arXiv:2510.06961): 영어 트랙 + 다국어 트랙. Rumble-2-Flash 카드가 보여준 다국어 트랙 언어는 독일어·스페인어·프랑스어·이탈리아어·네덜란드어·포르투갈어·힌디어·중국어뿐이다. **한국어 트랙은 확인되지 않았다.** Nemotron-3.5-Transcribe 카드도 "7개 언어 평균"이라 한국어를 포함하지 않는다.
- 통합 한국어 리더보드는 찾지 못했다(검색 2회). 사실상의 비교 자료는 kocer 저장소의 독립 벤치마크(위 1-1)와 각 모델 카드의 자체 수치뿐이다. 모델 카드 수치는 정규화 방식이 달라 서로 비교할 수 없다(kocer 는 이 문제를 풀려고 만든 도구).

## 3. 런타임 비용
- **transcribe.cpp(현 엔진)**: README(main) 지원 계열에 whisper·Qwen3-ASR(0.6B/1.7B)·Cohere·Fun-ASR-Nano(+MLT)·SenseVoice Small·Nemotron 3.5 ASR Streaming·Voxtral(2507)/Realtime(2602)·Moonshine·Granite·Canary·Parakeet 등이 있다. 릴리스는 v0.4.1(10-22) 이후 v0.4.2(11-12), v0.5.0~v0.5.2(11-26~29)로 빠르게 올라가고 있으나 릴리스 노트는 비어 있다(본문 21바이트). 모델별 도입 버전은 확인하지 못했으므로 **Nemotron·Fun-ASR·Voxtral 은 0.4.1 에서 동작하는지 실행해 봐야 한다.**
- 파인튠 체크포인트의 GGUF 변환: 문서는 "미리 빌드된 GGUF 는 `handy-computer/<variant>-gguf`, 아니면 upstream 체크포인트에서 변환(변형별 문서의 reproduction 절)"이라고만 한다. 같은 구조의 파인튠(whisper·Qwen3-ASR)은 변환될 가능성이 높다고 보지만 **검증하지 않았다**(기현님은 Thaki 로 이미 Qwen 파인튠을 돌려 봤으므로 그 절차를 재사용할 수 있다).
- 다른 런타임: Qwen3-ASR 의 스트리밍·문맥 기능은 공식적으로 vLLM 백엔드 전제(Windows 네이티브 부적합). Nemotron-3.5-Transcribe 는 vLLM(Windows 는 WSL2)·GGML. Omnilingual·VibeVoice 는 PyTorch 전용. sherpa-onnx 는 이번에 조사하지 않았다(ONNX 변환본은 Nemotron streaming int4·Voxtral·Qwen3-ASR int8·SenseVoice 에 커뮤니티판이 있음).
- 성능(속도): 비교 가능한 RTF/VRAM 실측은 확보하지 못했다. 참고로 transcribe.cpp 문서 기준 Qwen3-ASR Q8_0 은 0.6B 850MB·1.7B 2.19GB, Voxtral Realtime Q8_0 4.73GB, Nemotron streaming Q8_0 751MB. 회사 PC(Windows, 내장 GPU)에서는 0.6B 급(Nemotron streaming, Qwen3-ASR-0.6B, SenseVoice)이 현실적이고 turbo/1.7B 는 Vulkan 내장 GPU 에서 느릴 수 있다(미측정).

## 4. 구음장애(뇌병변) 발화

### 4-1. 데이터셋 (한국어)
- **AI-Hub "구음장애 음성인식 데이터"**, dataSetSn=608, https://www.aihub.or.kr/aihubdata/data/view.do?currMenu=115&topMenu=100&dataSetSn=608 (2026-11 직접 확인). 구축 2021, 갱신 2025-03. "구음장애 환자 1,200명, 총 5,000~5,250시간 원시데이터"에서 정제한 발화. wav + JSON(전사). 질환 분류(뇌졸중·퇴행성 뇌질환·말초성 뇌신경장애·기타)와 중증도(경·중·고도). 다운로드 약 1,792회. 로그인 필요. 영리 이용 가능 여부는 이용정책을 직접 확인해야 하며(다른 AI-Hub 데이터는 "사용 사실 명시, 재배포 불가"가 일반적이라는 공공데이터포털 안내가 있음), 이 데이터셋의 약관은 읽지 못했다.
- **AI-Hub "구음장애인 명령어" 음성**, dataSetSn=71434, 구축 2022(갱신 2023-11): 뇌경색·뇌출혈·루게릭·청각장애 대상, 13개 주제 명령어. 같은 페이지에 "내국인만 신청 가능" 표기.
- PL-HFT 카드는 이 데이터를 "AI-Hub 013"으로 부른다(번호 체계가 달라 608 과 같은 데이터인지는 확인하지 못했다). 카드에 따르면 VAD+정렬 후 283.86시간·161,911 세그먼트이며 **장애 유형별로는 후두장애 57.9%, 언어청각장애 22.3%, 뇌신경장애 19.7%(56시간)**이다. 기현님의 뇌병변(사지마비) 구음과 가장 가까운 것은 "뇌신경장애" 부분뿐이고 분량이 작다. 대부분 읽기 대본이다(대본 중복 때문에 미공개 문장 CER 은 3.16%로 높다).
- 한국어 구음장애 데이터를 쓴 학술 사례(검색으로만 확인, 본문은 읽지 못함): ACK 2024 논문(AI-Hub 구음장애 데이터로 Whisper 계열 학습 후 CER 비교), 한국인공지능학회 2024 초록 A-P-19. 수치는 확인하지 못했다.

### 4-2. 공개 모델 — PL-HFT (2026-11-17~18, https://huggingface.co/PL-HFT)
- 같은 데이터(구음장애 + AI-Hub 109 일반 음성, 화자 분리: train 1,090명 / test 130명, 총 642시간)로 LoRA(r=64, alpha=128, 1 epoch, 5,020 step, A100 1장)를 건 병합 체크포인트와 LoRA 어댑터 8종: whisper-large-v3-turbo(MIT), qwen3-asr-0.6b(Apache-2.0), nemotron-3.5-asr-streaming-0.6b(other), omniasr-ctc-1b-v2(Apache-2.0).
- 결과(구음장애 test CER, base→튜닝): whisper-turbo 4.45→**0.59**, Qwen3-ASR-0.6B 4.26→**0.79**, Omnilingual 11.76→4.30(합산 test), Nemotron streaming 7.42→7.22(LoRA 가 거의 안 먹힘). 일반 발화도 whisper 1.89→1.53, Qwen 4.63→1.97 로 좋아졌고 외부 강의 음성은 whisper 14.82→11.69(개선), Qwen 12.23→13.11(소폭 악화).
- **읽을 때 주의**: 전부 자체 보고이고 독립 재현이 없다. 평가 데이터가 학습과 같은 코퍼스(읽기 대본 위주)다. "단일 도메인 구음장애 학습은 일반 화자에서 심하게 망가진다(catastrophic forgetting), 일반 음성과 섞어 학습해서 해결했다"는 점은 우리 적응 설계에 그대로 적용된다(적응 시 일반 발화를 섞을 것). 기현님의 목소리(뇌병변 사지마비)에서의 성능은 알 수 없다.

### 4-3. 화자 적응 연구
- Huber·Kernahan·Waibel, "Adapting Foundation ASR Models to Dysarthric Speech: A Case Study", arXiv:2606.31722(2026-06-30), https://arxiv.org/abs/2606.31722. **독일어** 단일 화자(PML 로 인한 구음장애), whisper-large-v3 기준. base WER 128.4%/109.7%(사실상 사용 불가) → 전체 파인튠: **1.4시간 → 15.8%**, 22.5시간 → 10.7%/16.1%, 전부(교정 8.8시간 포함) → 9.7%/7.8%. **LoRA(r=8)는 같은 데이터에서 15~39% 상대 열세, Qwen3-ASR-1.7B 도 whisper 보다 나빴다.** 모바일 앱에서 사용자 교정을 수집해 재학습하는 폐루프를 제안.
- 한국어 소량 데이터 Whisper 적응(자폐 스펙트럼, Interspeech 2025 park25g): LoRA·어댑터가 full FT 보다 CER 이 좋았다는 검색 요약이 있으나 PDF 본문을 읽지 못해 **미검증**이며, 구음장애가 아니다.
- 영어 구음장애 LoRA(SAP 챌린지, arXiv:2505.12991): AdaLoRA 가 full FT·표준 LoRA 보다 WER 약 22~23% 상대 개선(합성 데이터 사용). 검색 요약만 확인.

### 4-4. 우리 계획에 주는 시사점
1. 5회 발화(대략 수십 초~수 분)는 위 연구의 최소 규모(1.4시간)보다 훨씬 작다. 큰 개선은 기대하지 말고, **hotword(단어목록)가 이미 14.9→6.4→3.73% 를 만들었다는 점**을 적응의 1차 수단으로 유지한다.
2. 베이스를 구음장애 사전적응 모델(PL-HFT)로 바꾸는 것이 5회 LoRA 보다 훨씬 큰 변화일 가능성이 높다. 그 위에 사용자 교정을 누적해 주기적으로 재적응하는 구조가 문헌과 맞는다.
3. 아키텍처 선택: 구음장애 적응에서 whisper 가 Qwen3-ASR 보다 낫다는 결과(Huber)와 whisper 의 initial-prompt hotword 가 이미 효과가 입증된 점이 겹쳐, **whisper-turbo 계열 유지가 합리적**이다.
4. LoRA 가 약한 영역이 있다(Huber 의 r=8, PL-HFT 의 Nemotron). 사용자 적응 단계에서는 rank 를 올리거나 일부 층 전체 학습을 비교 실험할 것.

## 5. 모델 카탈로그(voice-models.json, plan §5.10)에 넣을 때 필요한 정보

`x-linked-etag` = LFS sha256(HEAD 요청으로 2026-11-30 확인).

### 5-1. 바로 받을 수 있는 GGUF(이미 변환됨)
| family | 파일 | 크기(바이트) | sha256 | 출처 |
|---|---|---|---|---|
| nemotron-streaming | nemotron-3.5-asr-streaming-0.6b-Q8_0.gguf | 751,094,240 | b94545b313b3223fda7b2857a52681da813935c2127643d1e9ff0c23d988089c | https://huggingface.co/handy-computer/nemotron-3.5-asr-streaming-0.6b-gguf/resolve/main/nemotron-3.5-asr-streaming-0.6b-Q8_0.gguf |
| nemotron-streaming | …-Q4_K_M.gguf | 495,831,520 | 41c99fa5fb6f3d35f68e79adc3e755eca2232a8d921178bd647b71194792b8fd | 같은 저장소 |
| qwen3-asr | Qwen3-ASR-1.7B-Q8_0.gguf | 2,185,030,624 | 9a0d81792dfea2d5f278b8a63deb3ea6e02139ce42c2301f32ea19c4f77526b7 | https://huggingface.co/handy-computer/Qwen3-ASR-1.7B-gguf |
| qwen3-asr | Qwen3-ASR-1.7B-Q4_K_M.gguf | 1,319,830,496 | b7afe3674f653fa84f712ed2440353c6e7cf7f93697fef76b05a26538b24844e | 같은 저장소 |
| qwen3-asr | Qwen3-ASR-0.6B-Q8_0.gguf | 850,423,456 | f081b2d5e23bd669d92cc331d722a8a0681943b8e6f34b48996fd5c319b5acd8 | https://huggingface.co/handy-computer/Qwen3-ASR-0.6B-gguf |
| fun-asr | Fun-ASR-MLT-Nano-2512-Q8_0.gguf | 891,271,392 | 419d350b220d5a1d398740ec1511c8ea751517f2157043a73a399b76b60f21e4 | https://huggingface.co/handy-computer/Fun-ASR-MLT-Nano-2512-gguf (라이선스 필드 "other", 상류 Apache-2.0 확인 필요) |
| fun-asr | …-Q4_K_M.gguf | 556,975,328 | 38c40bbaaf72f683acc8ac0ca2d37c6d34c5afecd475223b98285a16d1c01a7a | 같은 저장소 |
| voxtral-realtime | Voxtral-Mini-4B-Realtime-2602-Q4_K_M.gguf | 2,830,493,984 | 39dc1f65539373a406edea7490505822d77c12edff521744678717eef4da4723 | https://huggingface.co/handy-computer/Voxtral-Mini-4B-Realtime-2602-gguf (언어 지정 불가 → 비추천) |

### 5-2. GGUF 가 없어 우리가 변환·호스팅해야 하는 후보(원본 safetensors)
| 후보 | 파일 | 크기 | sha256 | 라이선스 |
|---|---|---|---|---|
| PL-HFT/whisper-large-v3-turbo-ko-dysarthria (rev 636b9b6a) | model.safetensors | 1,617,824,864 | 6fe0b2da3fd1774c3d52a243d18997dbfe2ce9da78af91ba0f9d8fc6c803d89c | MIT + AI-Hub 약관 |
| PL-HFT/qwen3-asr-0.6b-ko-dysarthria (rev 46ba25a8) | model.safetensors | 1,564,928,088 | 97b4770c35388ed676c798a1770f418c432d4e68626694028439edaf29b43ddf | Apache-2.0 + AI-Hub 약관 |
| TeamUNIVA/qwen3_asr_1.7b_ko (rev a8b74852) | model.safetensors | 4,698,521,600 | eceffd53d29eba47f68da83c3c5efb312c356ceea1721b8b5129e6e1f43e49dc | Apache-2.0 |
| BuzzASR/korean (rev ee4634aa) | model.safetensors | 3,087,130,976 | 4c0fa65d0f7693db234cb53a7186b368ce62e0aa357be4d3b20a8152c7e0679c | MIT |

카탈로그에는 변환 후 GGUF 의 크기·sha256 을 다시 기록해야 한다(위 값은 원본). `family` 값 제안: `whisper`, `qwen3-asr`, `nemotron-streaming`, `fun-asr`, `voxtral-realtime`(모두 transcribe.cpp 계열명과 일치).

데이터 약관 주의: PL-HFT 모델은 AI-Hub 데이터로 학습되었다. AI-Hub 일반 약관은 "파생 모델의 영리 활용은 가능, 데이터 사용 사실 명시, 데이터 재배포 금지"로 안내되지만(다른 데이터셋 페이지 기준 공공데이터포털 요약) 구음장애 데이터셋의 실제 약관은 읽지 못했다. 가중치를 UNIM 이 직접 호스팅·배포하기 전에 약관과 모델 카드의 라이선스 조건을 사람이 확인해야 한다.

## 6. 다음 단계 제안 (사실 확인 후 결정)
1. PL-HFT whisper-turbo 병합본을 whisper 변환기로 GGUF Q8_0 변환 → 기존 육성 10문장 + 단어목록 3조건으로 CER 측정(기본 모델 대비). 변환이 안 되면 기록.
2. TeamUNIVA qwen3_asr_1.7b_ko 변환·측정(Thaki 때와 같은 절차).
3. transcribe.cpp 를 v0.5.2 로 올려 Nemotron streaming / Fun-ASR-MLT 를 같은 10문장으로 측정(스트리밍 부분결과가 필요하면 Nemotron 이 유일한 현실적 후보).
4. 적응 설계는 "구음장애 사전적응 베이스 + 일반 발화 혼합 + 사용자 교정 누적" 쪽으로 계획을 재검토.

## 7. 주요 출처
- kocer 독립 벤치마크: https://github.com/Choi-kwan-u/kocer (확인 2026-11-30)
- Nemotron streaming 카드: https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b (2026-05-15, 최종 수정 2026-09-10)
- Nemotron-3.5-Transcribe 카드: https://huggingface.co/nvidia/NVIDIA-Nemotron-3.5-Transcribe-30B-A4B (2026-10-07; 결과 기준일 2026-10-12)
- Voxtral Realtime 카드: https://huggingface.co/mistralai/Voxtral-Mini-4B-Realtime-2602 (2026-01-21)
- Qwen3-ASR: https://huggingface.co/Qwen/Qwen3-ASR-1.7B , https://github.com/QwenLM/Qwen3-ASR (2026-01-28)
- TeamUNIVA: https://huggingface.co/TeamUNIVA/qwen3_asr_1.7b_ko (2026-10-12)
- BuzzASR: https://huggingface.co/BuzzASR/korean (2026-09-08), 논문 arXiv:2609.09554
- Thaki: https://huggingface.co/ThakiCloud/Thaki-ASR-KO-1.7B ; Singlate: https://huggingface.co/Singlate/Singlate-ASR-Korean-LongDistance-1.7B (2026-11-24)
- Fun-ASR-MLT-Nano: https://huggingface.co/FunAudioLLM/Fun-ASR-MLT-Nano-2512 (2025-12-15)
- Rumble-2-Flash: https://huggingface.co/Reson8/Rumble-2-Flash (2026-10-14); ARK-ASR: https://huggingface.co/Edge0/ARK-ASR-3B ; Audio8: https://huggingface.co/Edge0/Audio8-ASR-0.1B
- VibeVoice-ASR: https://huggingface.co/microsoft/VibeVoice-ASR ; Omnilingual: https://github.com/facebookresearch/omnilingual-asr
- transcribe.cpp: https://github.com/handy-computer/transcribe.cpp (v0.5.2, 2026-11-29), https://huggingface.co/handy-computer
- Open ASR Leaderboard: https://huggingface.co/spaces/hf-audio/open_asr_leaderboard , arXiv:2510.06961
- 구음장애: PL-HFT https://huggingface.co/PL-HFT (2026-11-17~18); AI-Hub 608 / 71434 (위 링크); Huber et al. arXiv:2606.31722; arXiv:2505.12991; Interspeech 2025 park25g https://www.isca-archive.org/interspeech_2025/park25g_interspeech.pdf

## 실측 — 추천 1·3번 (2026-11-30, gofu, 기현님 육성 10문장, 글은 보지 않고 CER 만)

| 모델 | CER 단어목록 | CER 목록 없음 |
|---|---|---|
| whisper-large-v3-turbo Q8_0 (지금 기본) | **3.73%** | 14.92% |
| PL-HFT/whisper-large-v3-turbo-ko-dysarthria Q8_0 | 10.85% | 16.27% |
| Qwen3-ASR-1.7B Q8_0 (기준) | 13.90% | 16.61% |
| PL-HFT/qwen3-asr-0.6b-ko-dysarthria Q8_0 | 25.08% | 26.44% |

- 두 구음장애 파인튠 모두 기현님 목소리에서는 **기본 모델보다 나빴다**. whisper 파인튠은 단어목록 효과도 줄었다(14.9→3.7 vs 16.3→10.9).
  공개 데이터의 구음장애 유형(후두장애 위주)이 기현님 발화와 달라 보인다. 카탈로그에 넣지 않는다.
- 한계: 10문장, 낭독, 단어목록 낱말이 채점 문장에 들어 있어 단어목록 쪽에 유리하다.
- ⚠️ Qwen 0.6B 구음장애판 수치는 **확정 아님**: transformers 원형 배치라 변환기가 받지 않아 손으로 바꿔 끼웠다(이름 바꿈·config 감쌈·
  기본 모델 토크나이저). 원래 방식(파이썬)과 비교 검증은 하지 않았다. 10문장 중 4개가 0~6.7% 라 가중치 대응은 맞아 보이나,
  절반 넘게 틀린 3문장은 대화 틀(chat template) 차이일 수 있다. 다만 변환이 완벽해도 기본 whisper(3.73%)를 넘기 어려워 보여 다시 재지 않았다.
- **실사용 소감(2026-12-01, 기현님)**: 실제로 말해 보니 whisper 구음장애판(단어목록 켬)이 **기본 모델보다 더 잘 알아듣는다**고 하심 —
  낭독 10문장 CER 과 반대. 낭독·단어목록 낱말 포함 시험의 한계로 보인다. 이 모델은 문장 끝 띄어쓰기·마침표를 남기지 않아
  자동 띄어쓰기(9757e77)가 필요했다. 카탈로그 후보로 다시 검토(배포 전 AI Hub 학습 데이터 약관 확인 필요).
