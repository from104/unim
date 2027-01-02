# unim-hangul

한글 입력 라이브러리. 글쇠를 받아 조합 중인 글자와 확정된 글자를 낸다. UNIM 의 조합기와 자판이 여기에 있고, 이 폴더만으로 쓸 수 있다.

```rust
use unim_hangul::HangulInput;

let mut input = HangulInput::new("ko_2bulstd").unwrap();
for key in "gksrmf".chars() {
    input.press(key);
}
assert_eq!(input.take_commit(), "한");
assert_eq!(input.preedit(), "글");
```

## libhangul 과 견준 기능

| libhangul | unim-hangul |
| --- | --- |
| `hangul_ic_new`, `hangul_ic_select_keyboard` | `HangulInput::new` |
| `hangul_ic_process` | `HangulInput::press` |
| `hangul_ic_backspace`, `_flush`, `_reset`, `_is_empty` | 같은 이름의 메서드 |
| `hangul_ic_get_preedit_string`, `_commit_string` | `preedit`, `take_commit` |
| `hangul_ic_has_choseong` 등 | `HangulInput::context` 의 `is_only_cho_filled` 등 |
| `hangul_ic_set_option` | `InputOptions`, 자판의 규칙 세트 |
| `hangul_keyboard_new_from_file`, 자판 목록 | `ProfileRegistry`(JSON 자판 명세, 상속, 검사) |
| `hangul_is_syllable` 등 글자 판별 | `hangul::char::HangulCharExt` |
| `hangul_syllable_to_jamo`, `hangul_jamos_to_syllables` | `text::syllables_to_jamos`, `text::jamos_to_syllables` |
| `hangul_jamo_to_cjamo`, `hangul_syllable_iterator_next` | `text::jamo_to_compat`, `text::syllables` |
| `hanja_table_*` | 없음. `unim` 크레이트의 `hanja` |
| 옛한글 자판, 로마자 자판 | 없음 |
| C API | 없음. 입력기 전체의 C API 는 `unim-capi` |

libhangul 에 없는 것: 모아치기, 갈마들이 자판, 모음 끌어오기, 숫자패드 자판(천지인·나랏글·스카이).

## 기능 `unim`

UNIM 안에서만 켠다. 개발 로그를 남기고 `~/.config/unim/layouts` 의 사용자 자판을 읽는다. 끄면 의존성은 serde 둘뿐이고, 파일과 환경 변수를 스스로 읽지 않는다. 사용자 자판 폴더가 필요하면 `ProfileRegistry::with_user_dir` 로 준다.

## 비교 시험

`tests/libhangul.rs` 는 두벌식·세벌식 390·최종에서 글쇠열 3천여 개를 글쇠마다 libhangul 0.2.0 의 결과와 비교한다. 일부러 다르게 둔 곳은 시험 안에 적었다. 자료는 `tools/gen_libhangul_golden.py` 로 다시 만든다.
