# 음성 입력 중 키 입력 처리 조사 (2026-12-01)

기현님 지시: "음성 인식을 하는 중에 키가 입력이 되면 음성 인식을 취소하는 기능 — 어떤 키에서 취소되어야 하는지 조사."
조사일 2026-12-01. 코드 수정 없음. 신뢰도는 항목마다 표시한다: **[공식]** 제조사 문서, **[사용자]** 포럼·블로그 보고, **[추론]** 조사자 판단.

## 1. 결론

**핵심 발견: 공식 문서에는 "키를 치면 음성이 꺼진다"는 규칙이 어디에도 없다.** Microsoft(Win+H)의 공식 정지 수단은 Win+H 재입력·마이크 버튼·"Stop listening" 음성 명령뿐이다. "타이핑하면 멈춘다"는 서드파티 글(How-To Geek·Windows 10, 마케팅성 블로그 다수)에서만 나오며, 어떤 키인지는 아무도 말하지 않는다. Apple(Apple silicon Mac)은 오히려 **치면서 계속 받아쓰기**를 공식 지원하고, Google Docs 도 커서를 옮겨 고치는 동안 마이크를 끄지 않는다고 적었다. 즉 업계 방향은 "키 = 멈춤"이 아니라 "키와 음성 공존"이다.

**권장 규칙(한 문단):** 기본값은 **"무시(계속 들음)"**를 기준으로 하되, 말한 글이 **엉뚱한 자리에 들어갈 위험이 있는 키**만 멈춘다. 즉 글자·숫자·기호·Space·Backspace/Delete·Enter·Tab·화살표/Home/End/PgUp/PgDn·Ctrl/Alt/Super 조합(단, 음성 토글 자체와 순수 조작 단축키 제외)처럼 **커서 위치나 본문을 바꾸는 키**를 치면 **멈춤**(이미 커밋한 글은 유지, 키는 먹지 않고 앱에 그대로 통과)한다. 수정자 단독(Shift/Ctrl/Alt/Super)·F키·미디어키·한/영·한자키·마우스 이동은 **무시**한다. Esc 는 현행(멈춤=유지) 그대로. 아직 확정되지 않은 마지막 구간(처리 중)은 **버린다(취소)** — 키가 이미 커서를 옮겼으므로 뒤늦게 커밋하면 사용자가 치던 글 사이에 끼어들기 때문이다 **[추론]**. **설정 하나**("음성 중 키를 치면": 멈춤 / 계속 듣기)를 두고 기본은 "멈춤"을 권한다. 말하면서 손으로 고치는 사용자와 실수 입력을 싫어하는 사용자의 선호가 갈리기 때문이다(Apple·Google 은 공존, Win+H 는 정지 보고).

### 권장 표

| 키 분류 | 권장 | 근거 |
|---|---|---|
| 글자 키(한글·영문·숫자·기호) | **멈춤** + 진행 중 구간 버림, 키는 통과 | 사용자가 직접 쓰기 시작함. 이후 음성 글이 끼어들면 안 됨(§3). Win+H 는 타이핑 시 정지한다는 보고 [사용자]; Apple 은 공존이지만 커서 추적 지원이 전제 [공식] |
| Space | **멈춤** (글자 키와 동일) | 본문을 바꾸는 입력. 단, 음성 결과의 "공백 자동 삽입"과 충돌하니 Space 도 같은 취급 [추론] |
| Backspace / Delete | **멈춤** | 방금 말한 글을 고치려는 동작이 대부분. 계속 들으면 고친 자리 뒤에 음성이 또 붙는다 [추론]. 공존 쪽이면 "무시" 설정 허용 |
| Enter | **멈춤** | 문장·메시지 종료 신호. Dragon·Win+H 모두 Enter 는 음성 명령으로도 제공 [공식] 하지만 물리 Enter 는 대화 전송 등 맥락 전환 |
| Tab | **멈춤** | 필드 이동 = 커서 맥락 변경 [추론] |
| 화살표·Home/End·PgUp/Dn | **멈춤** | 커서 이동. Google Docs 는 이동해도 마이크를 안 끈다 [공식]이지만, 우리는 커서를 모르는 IME 라 이어서 커밋하면 위치가 틀어진다 [추론] |
| Esc | **멈춤(말한 글 유지)** — 현행 유지 | Apple 공식: Esc 로 종료 [공식]. 현행 규칙과 일치. 주의: Win+H 에서 Esc 가 방금 말한 글을 지운다는 사용자 보고가 있어 "Win+H 와 같은 UX"라는 현재 문구는 정확하지 않다(§2.1) |
| 수정자 단독(Shift·Ctrl·Alt·Super 누름/뗌) | **무시** | 글자 키 없이 눌림만으로 커서·본문이 안 바뀐다. 실수 접촉이 많은 키 [추론] |
| 수정자 조합 — 편집(Ctrl+C/V/X/Z/A 등) | **멈춤**(Ctrl+C 는 무시도 가능) | 붙여넣기·실행취소는 본문을 바꾼다 [추론]. Win+H 의 Ctrl+Z 는 음성 인식 결과 되돌리기로 쓰인다 [공식] |
| 수정자 조합 — 창 전환(Alt+Tab, Super 등) | **멈춤** | 포커스가 바뀌면 커밋 대상 앱이 달라진다. Google Docs 는 탭 포커스를 잃으면 마이크가 꺼진다는 보고 [사용자]. 창 전환은 이미 포커스 이탈 처리에서 걸러질 가능성이 높음 |
| 한/영·한자 키 | **무시** | 입력 모드 전환은 본문을 바꾸지 않는다. 한자 키는 팝업 → 팝업 동작이 우선(현행 Esc 와 같이) [추론] |
| F1~F12 | **무시** | 앱 단축키(F5 새로고침 등)지만 커서·본문 불변 [추론] |
| 미디어·볼륨 키 | **무시** | 앱과 무관, 음성 인식과 무관 [추론]. 단 볼륨 키로 마이크 입력이 바뀌지는 않음 |
| 음성 토글 단축키(Super+Shift+A) | **현행**(토글) | 정지 수단. Win+H·Mac 단축키·마이크 키 모두 같은 키로 끈다 [공식] |
| 마우스 클릭 | **멈춤** | Win+H 는 창을 클릭하면 멈춘다는 보고 [사용자]. 단 Apple·Google Docs 는 계속 [공식]. 마우스 이동·휠은 무시 |

> 표의 "멈춤"은 모두 **키를 소비하지 않고 앱에 그대로 전달**하고, 멈춤과 **동시에** 진행 중 구간을 버린다. Esc 만 현행대로 키를 소비한다(§3).

## 2. 제품별 조사

### 2.1 Windows 11 음성 입력 (Win+H) — 가장 중요

- **공식 문서가 말하는 정지 수단**: "Say a voice typing command like 'Stop listening'", 음성 입력 메뉴의 마이크 버튼. 지원 문서에는 키 입력이 정지 조건이라는 문장이 없다. 켜기 Win+H, 메뉴 탐색 Win+Alt+H.
  - https://support.microsoft.com/en-us/windows/use-voice-typing-to-talk-instead-of-type-on-your-pc-fec94565-c4bd-329d-e59a-af033fa5689f
  - 같은 문서의 명령 표: "Delete that / Erase that / Ignore that"(방금 결과 삭제), "Undo that / Revert", "Press Enter / Backspace / Tab"(음성으로 키 전달). 음성으로 하는 Enter·Backspace·Tab 이 있으니 **물리 키도 같은 뜻의 편집 키**로 보는 게 자연스럽다 [추론].
- **Ctrl+Z**: Fluid dictation 이 자동 교정한 문장을 Ctrl+Z 로 원문 복원(같은 문서). Ctrl+Z 가 음성 도구의 일부로 공식화돼 있다.
- **타이핑 시 정지(보고)**: How-To Geek(Windows 10 기준) "Windows will also stop listening after you start typing with your keyboard." https://www.howtogeek.com/331072/how-to-use-voice-dictation-on-windows-10/ — 어떤 키인지는 불명. Windows 11 에 대해서는 마케팅성 블로그 두 곳이 "클릭하거나 타이핑하면 멈춘다, 의도된 동작"이라 쓴다(https://www.yaps.ai/blog/windows-voice-typing-keeps-stopping , https://genie007.com/voice-typing-keeps-stopping-fix/). 두 곳 다 경쟁 제품 홍보 글이고 Microsoft 확인이 없어 **신뢰도 낮음**. Windows 11 Win+H 가 실제 어떤 키에서 꺼지는지는 **실기(VM) 확인이 필요**하다.
- **Esc 와 말한 글**: ElevenForum 글 "Win+H Voice Typing erases the screen when you hit escape (and other actions)" 의 검색 요약에 따르면, 방금 인식돼 아직 밑줄·연한 색으로 표시되는 **미확정 구간**일 때 Esc·클릭을 하면 그 글이 지워지고, 확정(글자 색이 정상으로 바뀐 뒤)되면 안 지워진다. 다른 글(https://www.elevenforum.com/t/how-to-stop-the-voice-to-text-from-deleting-what-i-just-spoke-after-i-stop-the-input-recording.36812/)은 마이크의 X 버튼·Esc 가 방금 말한 문장을 지운다, Win+H 로 끄면 보존된다는 답을 소개한다. **두 페이지 모두 이 환경에서 403 으로 직접 열지 못했고 검색 결과 요약으로만 확인했다.**
  - https://www.elevenforum.com/t/windows-11-win-h-voice-typing-erases-the-screen-when-you-hit-escape-and-other-actions.29968/
  - 시사점: Win+H 의 Esc 는 "취소(미확정 구간 버림)"에 가깝고, Win+H 재입력은 "멈춤(유지)"이다. **UNIM 의 현재 설명 "Win+H 와 같은 UX"는 Esc 에 대해서는 반대다.** 문서 문구 정정을 권한다.
- **Voice Access(Windows 11 접근성 기능)**: Win+H 와 별개. 음성으로 키를 누르는 명령("Press Tab three times", "Press Escape")을 갖고, Win+H 를 누르면 "Voice access 로 입력도 된다"는 안내가 나온다. 물리 키보드를 치면 어떻게 되는지는 문서에 없음.
  - https://support.microsoft.com/en-US/Accessibility/windows/voice-access/use-the-keyboard-with-voice
  - https://support.microsoft.com/en-us/accessibility/windows/voice-access/voice-access-frequently-asked-questions-faqs

### 2.2 macOS 받아쓰기

- Apple silicon Mac: "you can still use the keyboard while you speak; there's no need to stop dictation. The cursor stops highlighting and pulsing while you type, and then resumes after you stop typing." 즉 **치는 동안 일시 정지, 멈추면 재개**. 정지 수단: "press the Escape key, the Microphone key (if available), or the Dictation keyboard shortcut", 30초간 말이 없으면 자동 종료. 모호한 글은 파란 밑줄이고 "You can also type or dictate the correct text."
  - https://support.apple.com/guide/mac-help/mh40584
- 사용자 보고: "Dictation Interruption Issue on Mac When Using Keyboard", M1 Max·macOS 13.4 에서 키를 누르면 받아쓰기가 중단된다. 열리지 않아(502) 본문은 못 읽었고 검색 요약만 근거다. 공식 문서와 다르게 동작하는 사례.
  - https://discussions-jp-prz.apple.com/thread/255316496
- 구형(Intel·Enhanced Dictation 없는 버전): 편집을 시작하면 세션이 멈춘다고 되어 있었다(검색 요약; 원문 미확인).
- **iPhone**: 정지 수단은 버튼 탭, "Stop dictation", 30초 침묵. https://support.apple.com/guide/iphone/dictate-text-iph2c0651d2/ios

### 2.3 Google

- Google Docs 음성 입력: "you can move your cursor to the mistake and fix it without turning off the microphone. After you correct the mistake, move the cursor back to where you want to continue." https://support.google.com/docs/answer/4492226?hl=en — 커서 이동과 고치기에 마이크가 안 꺼진다. 다만 마이크는 탭이 포커스일 때만 듣는다는 블로그 보고(https://genie007.com/voice-typing-keeps-stopping-fix/, 신뢰도 낮음).
- Gboard: 검색 요약상 정지 수단은 마이크 탭·키보드 닫기·"Stop"(해당 지원 페이지는 이 환경에서 404 로 직접 확인 못함). 터치 키보드라 물리 키 규칙은 해당 없음.

### 2.4 Dragon

- 키보드와 섞어 쓰기: 지원 앱에서는 키보드·마우스로 고쳐도 되지만 비지원 앱에서는 Dragon 이 커서를 잃어 "unpredictable behavior", "try not to use your keyboard or mouse to add or edit text while dictating". 키가 마이크를 끄지는 않는다(마이크 끄기는 버튼·"Microphone off"·단축키). https://www.nuance.com/products/help/dragon/dragon-for-mac6/enx/Content/Dictating/Talk_Type.html
- **시사점**: 커서를 모르는 입력 후크에서 키와 음성을 섞으면 위치가 틀어진다. UNIM 은 IME 라 커서를 모른다 → 키 입력 후 계속 듣는 방식은 위험하다 [추론].

### 2.5 리눅스 도구

- nerd-dictation: begin / end / cancel / suspend / resume 5개 명령. `end`(유지)와 `cancel`(버림)이 분리돼 있고, 키 입력 감지는 없다(외부 단축키에 바인딩). https://github.com/ideasman42/nerd-dictation
- voxtype: 진행 중 녹음·전사를 **글 출력 없이 취소**하는 `cancel_key`(예시 Escape) 설정. whisrs: `whisrs cancel`(Super+Shift+D 예시), hyprwhspr: Escape 에 cancel 바인딩 예시. (검색 요약; 원문 일부 미열람) https://www.mintlify.com/peteonrails/voxtype/guides/basic-usage , https://docs.rs/crate/whisrs/latest
- 일반적인 리눅스 흐름: "Esc = **취소(버림)**, 토글 = 멈춤(유지)". UNIM 은 Esc = 멈춤(유지) 이라 이쪽과 반대다. 이 차이는 의도라면 문서에 이유를 남겨 두자.
- parley(macOS/Windows 받아쓰기 앱, 이슈 #559): Esc 로 취소하면 아무것도 붙여 넣지 않고 5초 **Undo**(나중에 클립보드로 복구). 이유: "a stray Esc would throw away a long dictation" 때문에 되살릴 길을 둔다. 또 Esc 는 녹음 중일 때만 가로채고 "At every other moment, Esc belongs to the app in front." https://github.com/pathorsAI/parley/issues/559 — **UNIM 현행 설계(듣는 중에만 Esc 소비)와 같은 원칙.**

## 3. 멈춤 vs 취소, 키 통과

- **이미 커밋된 글은 되돌리지 않는 게 보통**이다(Win+H·Apple·Google·Dragon 모두 정지는 되돌리기 없음). 되돌리기는 별도 Undo/Revert 명령(Win+H "Undo that", Ctrl+Z)이다.
- **미확정 구간**은 제품마다 갈린다. Win+H 에서는 Esc·클릭이 미확정 구간을 지운다는 보고 [사용자], 리눅스 도구는 cancel 이 진행 중 구간을 버린다 [공식 문서·요약]. 멈춤(Win+H 재입력/음성 명령)은 보존한다.
- UNIM 은 2초 쉬면 그 구간을 인식해 바로 커밋하므로 취소할 "미확정 글"의 크기는 최대 약 2초 분량 + 인식 시간이다. 글자 키에 맞춰 이 구간을 커밋하면 사용자가 이미 몇 글자 쳤을 때 그 앞에 음성 글이 끼어들 수 있다 → **키로 멈출 때는 버린다**(잃는 글은 아주 짧음) [추론]. 대안은 "키를 막고 마무리 커밋 후 통과"인데 입력 지연이 생겨 타이핑 흐름을 해친다.
- **키 통과**: 조사한 어떤 제품도 "타이핑 키를 먹는다"고 하지 않는다. Esc 만 음성 정지 키라 소비하는 것이 Apple(Esc 종료)과 일치. 글자·편집 키는 반드시 통과시켜야 사용자가 치던 글이 끊기지 않는다.
- **Esc 소비는 듣는 중에만**(현행 IME_BEHAVIOR §3.13 과 같다. parley 도 같은 원칙).

## 4. 열린 문제 / 실기 확인 필요

1. Windows 11 Win+H 가 실제로 어떤 키에서 꺼지고, 이미 말한 글·미확정 구간이 어떻게 되는지는 **VM 실측 필요**(win11 게스트 있음). 공식 문서는 침묵.
2. ElevenForum 두 글은 직접 열지 못함 — 원문 확인 시 §2.1 의 Esc 서술을 수정할 것.
3. 진행 중 구간 버리기는 `Voice.Cancel`(있음)로 구현 가능한지, "멈춤 후 Cancel 순서"로 마지막 구간 레이스가 안 생기는지는 코드 확인 필요(이번 조사 범위 밖, 코드는 열람만).
4. Esc 가 Win+H 에서는 취소에 가깝다는 보고와 UNIM 의 "Esc = 유지"의 차이를 유지할지(우리는 되돌릴 방법이 없어 "유지"가 안전, parley 사례와 같은 논거).

## 5. 출처

- Microsoft, Use voice typing: https://support.microsoft.com/en-us/windows/use-voice-typing-to-talk-instead-of-type-on-your-pc-fec94565-c4bd-329d-e59a-af033fa5689f
- Microsoft, Voice access keyboard: https://support.microsoft.com/en-US/Accessibility/windows/voice-access/use-the-keyboard-with-voice
- Microsoft, Voice access FAQ: https://support.microsoft.com/en-us/accessibility/windows/voice-access/voice-access-frequently-asked-questions-faqs
- How-To Geek (Windows 10): https://www.howtogeek.com/331072/how-to-use-voice-dictation-on-windows-10/
- ElevenForum (미열람, 검색 요약): https://www.elevenforum.com/t/windows-11-win-h-voice-typing-erases-the-screen-when-you-hit-escape-and-other-actions.29968/ , https://www.elevenforum.com/t/how-to-stop-the-voice-to-text-from-deleting-what-i-just-spoke-after-i-stop-the-input-recording.36812/
- Yaps / Genie007 (경쟁사 블로그, 신뢰도 낮음): https://www.yaps.ai/blog/windows-voice-typing-keeps-stopping , https://genie007.com/voice-typing-keeps-stopping-fix/
- Apple, Mac Dictation: https://support.apple.com/guide/mac-help/mh40584
- Apple, iPhone Dictation: https://support.apple.com/guide/iphone/dictate-text-iph2c0651d2/ios
- Apple Community(미열람): https://discussions-jp-prz.apple.com/thread/255316496
- Google Docs voice typing: https://support.google.com/docs/answer/4492226?hl=en
- Nuance Dragon, Mixing dictation with typing: https://www.nuance.com/products/help/dragon/dragon-for-mac6/enx/Content/Dictating/Talk_Type.html
- nerd-dictation: https://github.com/ideasman42/nerd-dictation
- voxtype: https://www.mintlify.com/peteonrails/voxtype/guides/basic-usage
- whisrs: https://docs.rs/crate/whisrs/latest
- parley #559: https://github.com/pathorsAI/parley/issues/559
