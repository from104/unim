# UNIM 디자인 토큰

타자 연습, 키맵 스튜디오, 설정 앱이 함께 쓰는 디자인 값입니다.
캔버스 디자인(UNIM 타자 연습 리디자인)에서 실제로 쓴 값을 모았습니다.
앱마다 값이 조금씩 갈린 곳은 **기준값**을 정하고, 표 아래 "정리할 차이"에 따로 적었습니다.

- 기준 테마: 다크 / 라이트 두 벌
- 단위: px (Slint에서는 `px` 그대로 사용)
- 이름 규칙: `분류-이름` (예: `color-bg`, `radius-card`)

---

## 1. 색상

### 1.1 바탕과 면

| 토큰 | 다크 | 라이트 | 쓰임 |
|---|---|---|---|
| `color-bg` | `#0F1115` | `#F5F6F8` | 창 바탕 |
| `color-surface` | `#16181D` | `#FFFFFF` | 카드, 대화상자, 팝업 |
| `color-raised` | `#1F2228` | `#ECEEF2` | 세그먼트 바탕, 보조 버튼, 선택된 메뉴, 칩 |
| `color-field` | `#1B1E24` | `#FFFFFF` | 입력칸, 선택칸, 수정자 키 |
| `color-key` | `#21242B` | `#F5F6F8` | 키보드 일반 키 |
| `color-key-mod` | `#1B1E24` | `#ECEEF2` | Shift, Tab 등 수정자 키 |
| `color-off` | `#3A3F4A` | `#C9CDD5` | 꺼진 스위치 바탕 |

### 1.2 선

| 토큰 | 다크 | 라이트 | 쓰임 |
|---|---|---|---|
| `color-line` | `rgba(255,255,255,.07)` | `rgba(16,24,40,.08)` | 카드 테두리, 행 구분선 |
| `color-line-strong` | `rgba(255,255,255,.16)` | `rgba(16,24,40,.18)` | 입력칸 테두리, 대화상자 테두리, 점선 추가 버튼 |
| `color-key-line` | `rgba(255,255,255,.06)` | `rgba(16,24,40,.08)` | 키캡 테두리 |

### 1.3 글자

| 토큰 | 다크 | 라이트 | 쓰임 |
|---|---|---|---|
| `color-text` | `#E8EAEF` | `#161922` | 본문 |
| `color-text-dim` | `#8C93A3` | `#5D6473` | 설명, 보조 글, 표 머리 |
| `color-on-accent` | `#FFFFFF` | `#FFFFFF` | 강조 버튼 위 글자 |

### 1.4 강조와 상태

| 토큰 | 다크 | 라이트 | 쓰임 |
|---|---|---|---|
| `color-accent` | `#6EA6FF` | `#2563EB` | 강조 글자, 선택 표시, 포커스 테두리 |
| `color-accent-bg` | `#3B82F6` | `#2563EB` | 주 버튼, 켜진 스위치, 슬라이더 채움 |
| `color-accent-soft` | `rgba(110,166,255,.16)` | `rgba(37,99,235,.10)` | 선택된 행, 강조 칩 바탕, 포커스 링 |
| `color-ok` | `#4ADE9A` | `#15803D` | 성공, 설치됨, 확정 |
| `color-ok-bg` | `#16A34A` | `#16A34A` | 성공 점·배지 바탕 |
| `color-warn` | `#E8C04A` | `#A16207` | 경고 글자, 임시 상태 |
| `color-warn-soft` | `rgba(232,192,74,.12)` | `rgba(161,98,7,.09)` | 경고 배너 바탕 |
| `color-warn-line` | `rgba(232,192,74,.45)` | `rgba(161,98,7,.45)` | "버리고 계속" 같은 경고 테두리 버튼 |
| `color-error` | `#FF8F66` | `#C2410C` | 오타, 위험 글자 |
| `color-error-bg` | `#E5603A` | `#C2410C` | 삭제 버튼 바탕 |
| `color-error-soft` | `rgba(255,143,102,.16)` | `rgba(234,88,12,.12)` | 오타 칸, 삭제 아이콘 바탕 |

### 1.5 겹침 (대화상자·알림)

| 토큰 | 다크 | 라이트 | 쓰임 |
|---|---|---|---|
| `color-scrim` | `rgba(5,7,10,.62)` | `rgba(16,24,40,.38)` | 모달 뒤 어둡게 |
| `color-scrim-light` | `rgba(5,7,10,.25)` | `rgba(16,24,40,.12)` | 파일 선택 대기 같은 가벼운 막 |
| `color-toast-bg` | `#E8EAEF` | `#161922` | 알림(토스트) 바탕 — 테마와 반대 색 |
| `color-toast-text` | `#16181D` | `#F5F6F8` | 알림 글자 |
| `color-toast-accent` | `#2563EB` | `#8DB8FF` | 알림 안 "되돌리기" |

### 1.6 편집 대상 분류 색 (5가지)

자판 글자처럼 **편집 대상인 요소에만** 씁니다. 버튼, 제목, 일반 글에는 쓰지 않습니다.

| 토큰 | 분류 | 다크 | 라이트 |
|---|---|---|---|
| `color-cat-cho` | 초성 | `#6EA6FF` | `#2563EB` |
| `color-cat-jung` | 중성 | `#3DD6A3` | `#047857` |
| `color-cat-jong` | 종성 | `#E8C04A` | `#A16207` |
| `color-cat-en` | 영문 | `#D59BE0` | `#A21CAF` |
| `color-cat-sym` | 숫자·기호 | `#A3AAB8` | `#5B6472` |

- 키캡은 2×2 격자입니다. 왼쪽 위·아래는 영문(Shift/기본), 오른쪽 위·아래는 한글입니다.
- 종성은 받침처럼 보이도록 오른쪽 아래 칸보다 조금 더 아래에 놓습니다.
- 오타 히트맵은 `color-error`를 투명도 5단계로 씁니다.

---

## 2. 글꼴

| 토큰 | 값 | 쓰임 |
|---|---|---|
| `font-sans` | `Noto Sans KR`, system-ui | 모든 UI 글 |
| `font-mono` | `JetBrains Mono` | 단축키, 식별자, 파일 경로, 규칙 ID, 앱 패턴 |

| 토큰 | 크기 / 굵기 | 쓰임 |
|---|---|---|
| `text-display` | 48–56 / 700 | 분당 타수 큰 숫자 |
| `text-practice-current` | 24 / 500 | 타자 연습 현재 줄 (최대) |
| `text-practice-other` | 17 / 400 | 타자 연습 다른 줄 |
| `text-page-title` | 20 / 700 | 설정 페이지 제목 |
| `text-dialog-title` | 16 / 700 | 대화상자 제목 |
| `text-app-title` | 14 / 700 | 머리줄 앱 이름 |
| `text-body` | 14 / 500 | 설정 행 제목 (보통) |
| `text-body-sm` | 13 / 500 | 촘촘한 행 제목, 버튼, 표 칸 |
| `text-section` | 13 / 700 | 카드 제목 |
| `text-caption` | 12 / 400 | 설명, 보조 글 |
| `text-micro` | 11 / 600–700 | 메뉴 묶음 제목, 칩, 표 머리 |

---

## 3. 간격과 크기

### 3.1 간격

| 토큰 | 값 |
|---|---|
| `space-1` | 4 |
| `space-2` | 8 |
| `space-3` | 12 |
| `space-4` | 16 |
| `space-5` | 20 |
| `space-6` | 24 |

- 창 안쪽 여백: 설정 본문 `18 22 22`, 타자 연습·스튜디오 카드 사이 16
- 카드 안 행 좌우 여백: 16
- 카드끼리 간격: 14 (설정), 16 (타자 연습)

### 3.2 고정 크기

| 토큰 | 값 | 쓰임 |
|---|---|---|
| `size-header` | 56 | 세 앱 공통 머리줄 높이 |
| `size-app-icon` | 28 | 머리줄 앱 아이콘 |
| `size-nav-width` | 196 | 설정 왼쪽 메뉴 폭 |
| `size-nav-item` | 34 | 설정 메뉴 한 줄 |
| `size-row` | 56 | 설정 행 (보통) |
| `size-row-compact` | 44 | 설정 행 (촘촘) |
| `size-table-row` | 40 | 표 한 줄 |
| `size-control` | 36 | 선택칸, 입력칸, 검색칸 |
| `size-button` | 44 | 대화상자 버튼, 타자 연습 버튼 |
| `size-button-md` | 40 | 설정 대화상자 버튼 |
| `size-button-sm` | 34 | 행 안 버튼, 표 아래 버튼 |
| `size-switch` | 44 × 26 (손잡이 20) | 스위치 |
| `size-checkbox` | 18 | 표 선택 상자 |
| `size-seg-item` | 30 | 세그먼트 버튼 한 칸 |

### 3.3 창 크기

| 앱 | 크기 |
|---|---|
| 타자 연습 | 968 × 756, 테두리 없음 |
| 타자 연습 꺼짐 안내 | 560 × 600 |
| 키맵 스튜디오 | 1024 × 720 기본, 크기 조절 가능 |
| 설정 / 설치 마법사 | 760 × 640 기본 (최소 620 × 600) |

### 3.4 키보드

| 토큰 | 값 |
|---|---|
| `kbd-width` | 창 폭에 맞춤 (타자 연습 892) |
| `kbd-unit` | 폭 ÷ 15 (타자 연습 892 / 15) |
| `kbd-key-radius` | 9 |

---

## 4. 모서리

| 토큰 | 값 | 쓰임 |
|---|---|---|
| `radius-xs` | 6 | 작은 칩, kbd 표시 |
| `radius-sm` | 8 | 세그먼트 안 버튼, 메뉴 행 |
| `radius-md` | 9–10 | 입력칸, 선택칸, 작은 버튼, 키캡 |
| `radius-lg` | 12 | 큰 버튼, 경고 배너 |
| `radius-card` | 14–16 | 카드 |
| `radius-dialog` | 16–18 | 대화상자 |
| `radius-pill` | 999 | 배지, 상태 칩 |

---

## 5. 그림자

| 토큰 | 다크 | 라이트 |
|---|---|---|
| `shadow-card` | 없음 | `0 1px 2px rgba(16,24,40,.04), 0 8px 24px rgba(16,24,40,.05)` |
| `shadow-raised` | `0 1px 2px rgba(0,0,0,.4)` | `0 1px 2px rgba(16,24,40,.12)` |
| `shadow-popup` | `0 18px 48px rgba(0,0,0,.4)` | 같음 |
| `shadow-dialog` | `0 24px 60px rgba(0,0,0,.55)` | `0 24px 60px rgba(16,24,40,.25)` |
| `shadow-toast` | `0 10px 30px rgba(0,0,0,.35)` | 같음 |

`shadow-raised`는 세그먼트에서 선택된 칸, 탭에서 선택된 탭에 씁니다.
`focus-ring`은 `1.5px solid color-accent` 테두리와 `0 0 0 3px color-accent-soft` 바깥 링을 함께 씁니다.

---

## 6. 컴포넌트 규칙

- **머리줄**: 56 높이 한 줄. 왼쪽에 앱 아이콘 + 앱 이름, 가운데 탭, 오른쪽에 도구 버튼. 아래에 `color-line` 1px.
- **설정 행**: 제목과 설명은 왼쪽에 묶고, 조절 도구(스위치·선택칸·세그먼트)는 오른쪽 끝에 붙입니다. 행 사이는 `color-line`.
- **세그먼트**: 바탕 `color-raised`, 안쪽 여백 3. 선택된 칸은 `color-surface` + `shadow-raised`.
- **스위치**: 켜짐 `color-accent-bg`, 꺼짐 `color-off`. 손잡이는 흰색.
- **대화상자**: 바탕 `color-surface`, 테두리 `color-line-strong`. 버튼은 오른쪽 아래, 취소(`color-raised`) 다음에 주 버튼(`color-accent-bg`). 위험한 동작은 주 버튼을 `color-error-bg`로.
- **알림(토스트)**: 창 아래 가운데. 테마와 반대 색. 되돌릴 수 있으면 "되돌리기" 버튼과 남은 초를 붙입니다.
- **배너**: 경고는 `color-warn-soft` 바탕 + `color-warn` 글자. 안내는 `color-accent-soft` + `color-accent`.

---

## 7. 정리할 차이

디자인 파일 사이에 값이 조금씩 다릅니다. 코드에 넣을 때 위 기준값 하나로 맞추세요.

| 항목 | 지금 쓰인 값 | 기준값 |
|---|---|---|
| `color-line` 다크 | `.07` (카드), `.08` (대화상자) | `.07` |
| `color-line` 라이트 | `.08`, `.09` | `.08` |
| `color-raised` 라이트 | `#ECEEF2`, `#F1F3F6` (대화상자) | `#ECEEF2` |
| `color-accent-soft` 다크 | `.14`, `.16` | `.16` |
| `color-accent-soft` 라이트 | `.10`, `.12` | `.10` |
| `color-error-bg` 다크 | `#DC4A1A` (타자 연습), `#E5603A` (설정) | `#E5603A` |
| `color-toast-bg` | 타자 연습은 `#2A2E36`(다크)·`#1F2228`(라이트), 스튜디오·설정은 반대 색 | 반대 색 |
| `radius-card` | 14 (설정), 16 (타자 연습·스튜디오) | 16 |
| `radius-dialog` | 16 (설정), 18 (스튜디오) | 18 |

---

## 8. Slint로 옮길 때

타자 연습의 `ui/app.slint`에는 이미 `Theme` 전역이 있습니다. 같은 이름으로 나머지 두 앱에도 넣으면 됩니다.

```slint
export global Theme {
    in-out property <bool> dark: true;

    out property <color> bg:          dark ? #0f1115 : #f5f6f8;
    out property <color> surface:     dark ? #16181d : #ffffff;
    out property <color> raised:      dark ? #1f2228 : #eceef2;
    out property <color> field:       dark ? #1b1e24 : #ffffff;
    out property <color> line:        dark ? #ffffff12 : #10182814;   // .07 / .08
    out property <color> line-strong: dark ? #ffffff29 : #1018282e;   // .16 / .18
    out property <color> text:        dark ? #e8eaef : #161922;
    out property <color> text-dim:    dark ? #8c93a3 : #5d6473;
    out property <color> accent:      dark ? #6ea6ff : #2563eb;
    out property <color> accent-bg:   dark ? #3b82f6 : #2563eb;
    out property <color> accent-soft: dark ? #6ea6ff29 : #2563eb1a;   // .16 / .10
    out property <color> ok:          dark ? #4ade9a : #15803d;
    out property <color> warn:        dark ? #e8c04a : #a16207;
    out property <color> error:       dark ? #ff8f66 : #c2410c;

    // 편집 대상 분류 색
    out property <color> cat-cho:  dark ? #6ea6ff : #2563eb;
    out property <color> cat-jung: dark ? #3dd6a3 : #047857;
    out property <color> cat-jong: dark ? #e8c04a : #a16207;
    out property <color> cat-en:   dark ? #d59be0 : #a21caf;
    out property <color> cat-sym:  dark ? #a3aab8 : #5b6472;

    out property <length> header-height: 56px;
    out property <length> radius-card: 16px;
    out property <length> radius-dialog: 18px;
}
```

- 투명도가 있는 색은 Slint의 `#rrggbbaa` 형식으로 적었습니다.
- 설정 앱은 지금 std 위젯의 `Palette`를 따라갑니다. 다크·라이트 판단을 `Palette.color-scheme == ColorScheme.dark`로 한 다음 `Theme.dark`에 넣으면 됩니다.
- 분류 색에 역할 번호(1 초성, 2 중성, 3 종성, 4 영문, 5 숫자·기호)를 붙이면 `keyboard.rs`의 `jamo_display()`가 돌려주는 값과 바로 이어집니다. 지금 코드는 0–3까지만 있습니다.

## 화면 키보드

화면 키보드와 숫자패드 팝업은 글쇠가 화면의 거의 전부라 위의 표면 색 대신 자기 색을 쓴다(`crates/apps/unim-osk-common/ui/cell.slint` 의 `Skin`). 강조색과 글자색은 위의 토큰과 같은 값이고, 세벌식의 첫소리·가운뎃소리·받침은 `cat-cho`·`cat-jung`·`cat-jong` 을 그대로 쓴다.

| 이름 | 쓰는 곳 | 밝게 | 어둡게 | 고대비 |
| --- | --- | --- | --- | --- |
| `body` | 창 바탕 | `#e3e7ee` | `#1a1d23` | `#000000` |
| `key` | 글자 글쇠 | `#ffffff` | `#3b404b` | `#000000` + 흰 테두리 |
| `fn` | 기능 글쇠 | `#ced5e1` | `#282c35` | `#000000` + 흰 테두리 |
| `go`, `pressed` | Enter, 누른 글쇠 | `#2563eb` | `#2f6fe4` | 누르면 `#ffff00` |
| `on` | 켜진 것, 지금 모드 | `#2563eb` | `#8db8ff` | `#ffff00` |
| `ink` | 가운데 글자 | `#161922` | `#f1f3f7` | `#ffffff` |
| `dim` | 귀퉁이 글자 | `#5d6473` | `#b4bbc8` | `#ffffff` |
| `trough` | 판 고르개·설정 값의 홈 | `#d0d7e3` | `#101216` | `#000000` + 흰 테두리 |
| `card` | 설정 줄의 바탕 | `#ffffff` | `#282c35` | `#000000` + 흰 테두리 |

- 글자키 한 칸을 48로 볼 때 글쇠 사이는 6, 모서리는 8, 가운데 글자는 한글 20·영문 18, 귀퉁이 글자는 11이다.
- 켜짐은 색만으로 알리지 않는다. 테두리나 「한 번」「잠금」 같은 글자를 함께 쓴다.
- 팝업은 바탕만 비치고 글자는 비치지 않는다. 고대비에서는 비치지 않는다.
