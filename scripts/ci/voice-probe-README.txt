unim-voice Windows 시험판 (S0 탐침) — 압축을 풀고 PowerShell 에서 실행한다.
설치가 아니다. 이 폴더 밖에는 아무것도 쓰지 않는다.

1) 그래픽 장치 확인 (Vulkan 이 잡히는지)
     .\unim-voice.exe --list-devices
   "gpu<탭>종류<탭>이름" 줄이 나오면 GPU 를 쓸 수 있다. 빈 출력이면 CPU 로만 돈다.

2) 모델 받기 (약 335MB, 한 번만)
   Hugging Face "handy-computer/cohere-transcribe-2.0-nano-gguf" 의
   cohere-transcribe-2.0-nano-Q4_K_M.gguf 를 받아 아래 둘 중 한 곳에 둔다.
     %LOCALAPPDATA%\unim\models\
     또는 이 폴더의 models\
   (다른 곳에 두면 --model 로 경로를 준다.)

3) 파일 받아쓰기 (16 kHz 모노 wav)
     .\unim-voice.exe --wav sample.wav
     .\unim-voice.exe --wav sample.wav --model D:\models\cohere-transcribe-2.0-nano-Q4_K_M.gguf
     .\unim-voice.exe --wav sample.wav --backend cpu     # CPU 만
     .\unim-voice.exe --wav sample.wav --backend vulkan  # GPU 만
     .\unim-voice.exe --wav sample.wav --tsv             # 파일, 처리속도(RTF), 결과
   결과는 화면에만 나온다(어디에도 입력되지 않는다). RTF 가 1 보다 작으면 말한 길이보다 빠르다.
   실제로 어느 장치로 돌았는지는 "준비됨 (backend=…)" 줄에 나온다.

4) 전역 단축키 시험 (Ctrl+Alt+Space)
     .\unim-voice.exe --probe-hotkey
   등록에 성공하면 OK, 다른 프로그램이 이미 쓰고 있으면 FAIL code=1409 가 나온다. 시험 뒤 바로 해제한다.

알려 줄 것: 위 1)~4) 출력, 처리 시간, 백신(Defender) 반응, 실행이 아예 안 될 때의 오류 창 문구.
녹음은 공개 표본이나 본인 것만 쓴다.
