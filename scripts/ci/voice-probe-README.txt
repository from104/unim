unim-voice Windows 시험판 (점검용) — 설치가 아닙니다.

1) zip 을 마우스 오른쪽 > "모두 압축 풀기" 로 풉니다.
2) 풀린 폴더 안의 voice-pc-check.cmd 를 두 번 클릭합니다.
   (파란 "Windows의 PC 보호" 창이 뜨면 "추가 정보" > "실행" 을 누릅니다. 그 창이 떴다는 것도 알려 주세요.)
3) 검은 창이 5~15분 돌다가 끝나면 메모장이 열립니다. 모델 약 335MB 를 받습니다
   (받는 곳 %LOCALAPPDATA%\unim\models). 관리자 권한은 필요 없습니다.
4) 같은 폴더의 unim-voice-check-result.txt 를 보내 주세요.

점검 내용: Windows·CPU 정보, 마이크 개인정보 설정, 단축키 후보 5개 충돌 여부, 모델 받기,
공개 표본 3개 받아쓰기 속도(CPU / 자동).

표본 음성: Google FLEURS 한국어 (CC BY 4.0) — voice-probe-samples\fleurs-ko-*.wav

수동으로 쓰려면 (선택): unim-voice.exe --list-devices / --probe-hotkey [조합...] /
--wav 파일.wav --voice-model cohere-transcribe-2.0-nano --backend cpu --tsv
