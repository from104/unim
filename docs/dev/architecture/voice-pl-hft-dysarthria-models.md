# PL-HFT 구음장애 음성 인식 모델 — 사용 조건과 고지 문구

2026-12-10 PL-HFT 팀(Hugging Face 조직 `PL-HFT`)이 UNIM 의 문의(2026-12-07)에 회신해 정리한 내용이다.
UNIM 에 넣을 때 이 문서의 조건과 문구를 그대로 따른다. 과제는 `docs/ROADMAP.md` 「구음장애 인식 모델(PL-HFT) 연동」.

## 공식 GGUF 저장소

각 저장소에 Q8_0 · Q6_K · Q5_0 · Q4_K_M, `LICENSE`, `SHA256SUMS` 가 들어 있다.

| 모델 | 저장소 | 라이선스 | 변환 기준 | 비고 |
|---|---|---|---|---|
| Qwen3-ASR-0.6B 구음장애판 | https://huggingface.co/PL-HFT/Qwen3-ASR-0.6B-ko-dysarthria-GGUF | Apache-2.0 (원저작 Qwen/Qwen3-ASR-0.6B-hf, Alibaba Qwen Team) | transcribe.cpp `5700f127` | 권장 Q6_K(690.4 MB, 균형)·Q5_0(558.7 MB, 최소)·Q8_0(850.4 MB). 작은 표본에서 Q4_K_M 은 Q5_0 보다 오류율이 높았다 |
| Whisper-large-v3-turbo 구음장애판 | https://huggingface.co/PL-HFT/whisper-large-v3-turbo-ko-dysarthria-GGUF | MIT (원저작 openai/whisper-large-v3-turbo, OpenAI) | transcribe.cpp `fcdf11c` | 내부 90+90 발화에서 Q8_0·Q6_K·Q5_0 모두 F16 과 같은 WER |

전체 컬렉션(Merged·LoRA·GGUF 10종): https://huggingface.co/collections/PL-HFT/korean-dysarthria-speech-recognition-asr

## 허용된 연동 방식

- **앱 안에서 직접 내려받기 — 허용·권장.** 설치 패키지에 모델을 넣지 않는다. 출처·라이선스를 보여 주고 사용자 동의를 받은 뒤
  PL-HFT 공식 저장소에서 사용자 PC 로 바로 받아 로컬(CPU/GPU)에서 추론한다. 받은 뒤 저장소의 `SHA256SUMS` 로 검증한다.
- **2차 저작물(모델·변환 가중치)** 은 정식 데이터명·aihub.or.kr 출처 표기와 기반 모델 라이선스를 지키면 영리·비영리 모두
  활용·공개·재배포할 수 있다. 가중치에는 원천 음성·전사·화자 정보가 없으므로 **해외 사용자도 제한 없이** 받을 수 있다.
- 학습 데이터: AI Hub "구음장애 음성인식 데이터"(013, dataSetSn=608)·"자유대화 음성(일반남여)"(dataSetSn=109).
  CC 가 아니라 AI 허브 데이터 이용정책이 적용된다: https://aihub.or.kr/intrcn/guid/usagepolicy.do?currMenu=151&topMenu=105

## 지킬 것

- 라이선스: Qwen 판은 Apache-2.0 사본(또는 링크)·원저작권·PL-HFT 출처 유지, 변환·수정하면 변경 사실 명시.
  Whisper 판은 OpenAI 원저작권·PL-HFT 출처·MIT 허가 및 무보증(AS-IS) 고지 유지.
- **원천 데이터 재배포 금지**: AI 허브 원천 오디오·전사문·단순 가공 데이터를 공개·공유·재배포하지 않는다.
- **임상·진단 단독 사용 금지**: 받아쓰기·전사 보조·연구용이다. 동의창·문서에 이 점을 밝힌다.
- 추론 규약: 16 kHz 모노, 29.5초 이하 한국어 발화. Qwen3-ASR 은 언어 힌트 `-l ko` 를 반드시 준다.
- 우리가 **따로 변환한 파일을 직접 재배포**하는 경우에만: ① 기반 `LICENSE` 동봉 ② 원본 PL-HFT 저장소 주소·커밋(또는 SHA-256)과
  변환 방식 명시 ③ 아래 AI 허브 정식 데이터명·aihub.or.kr 출처 고지. (기본 방침은 공식 저장소에서 바로 받기라 해당 없음)

## 정식 고지 문구 (앱·다운로드 동의창·README) — 그대로 쓴다

영문 병기 문구는 각 모델 카드 7번 섹션에 같은 내용으로 있다.

**Qwen3-ASR-0.6B GGUF 사용 시**

> [음성인식 모델 및 학습 데이터 출처 고지]
> - 사용 모델: PL-HFT/Qwen3-ASR-0.6B-ko-dysarthria-GGUF (https://huggingface.co/PL-HFT/Qwen3-ASR-0.6B-ko-dysarthria-GGUF)
> - 기반 모델 및 라이선스: Qwen/Qwen3-ASR-0.6B-hf (Copyright Alibaba Qwen Team) 기반 파생 모델로 Apache License 2.0에 따라 배포됩니다.
> - 학습 데이터 출처: 본 모델은 과학기술정보통신부의 재원으로 한국지능정보사회진흥원(NIA)의 지원을 받아 구축된 AI 허브(aihub.or.kr)의 "구음장애 음성인식 데이터" 및 "자유대화 음성(일반남여)"를 활용하여 학습된 2차 저작물입니다. 원천 데이터에 대한 일체의 권리는 데이터 구축 수행기관·참여기관 및 한국지능정보사회진흥원에 있으며, 본 모델에는 원천 음성·전사 데이터가 포함되어 있지 않습니다.

**Whisper-large-v3-turbo GGUF 사용 시**

> [음성인식 모델 및 학습 데이터 출처 고지]
> - 사용 모델: PL-HFT/whisper-large-v3-turbo-ko-dysarthria-GGUF (https://huggingface.co/PL-HFT/whisper-large-v3-turbo-ko-dysarthria-GGUF)
> - 기반 모델 및 라이선스: openai/whisper-large-v3-turbo (Copyright (c) 2022 OpenAI) 기반 파생 모델로 MIT 라이선스에 따라 배포됩니다.
> - 학습 데이터 출처: 본 모델은 과학기술정보통신부의 재원으로 한국지능정보사회진흥원(NIA)의 지원을 받아 구축된 AI 허브(aihub.or.kr)의 "구음장애 음성인식 데이터" 및 "자유대화 음성(일반남여)"를 활용하여 학습된 2차 저작물입니다. 원천 데이터에 대한 일체의 권리는 데이터 구축 수행기관·참여기관 및 한국지능정보사회진흥원에 있으며, 본 모델에는 원천 음성·전사 데이터가 포함되어 있지 않습니다.
