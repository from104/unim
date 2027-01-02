//! 키보드 위젯 공용 헬퍼 — 셀 통계(`KeyStat`)와 라벨 조회(`cell_label_at`).
//!
//! 실제 키보드 위젯은 각 앱이 그린다(Slint). 옛 GTK 위젯은 `gtk` 기능의 `keyboard_view`.
//! 이 모듈은 그 위젯과 typing-practice 통계 코어가 함께 쓰는 작은 값 타입·헬퍼만 둔다.

use unim::keystroke::profile::LayoutRows;

/// 한 셀의 시도/오타 통계 — 히트맵 입력.
#[derive(Debug, Default, Clone, Copy)]
pub struct KeyStat {
    pub attempts: u32,
    pub errors: u32,
}

impl KeyStat {
    #[must_use]
    pub fn ratio(&self) -> f64 {
        if self.attempts == 0 {
            0.0
        } else {
            f64::from(self.errors) / f64::from(self.attempts)
        }
    }
}

/// `LayoutRows`의 한 행에서 col 인덱스의 라벨을 가져온다 (없으면 빈 문자열).
#[must_use]
pub fn cell_label_at(rows: &LayoutRows, row: u8, col: u8) -> &str {
    let row_slice: &Vec<String> = match row {
        0 => &rows.row1,
        1 => &rows.row2,
        2 => &rows.row3,
        3 => &rows.row4,
        _ => return "",
    };
    row_slice.get(col as usize).map_or("", std::string::String::as_str)
}

/// QWERTY 기준 ASCII 키 → (row, col) 매핑.
/// 숫자열 끝(index 13)에 backslash(`\`/`|`) 가 저장된다 (UNIM 키맵 데이터 규약).
#[must_use]
pub fn qwerty_position(byte: u8) -> Option<(u8, u8)> {
    const ROW0: &[u8] = b"`1234567890-=\\";
    const ROW1: &[u8] = b"qwertyuiop[]";
    const ROW2: &[u8] = b"asdfghjkl;'";
    const ROW3: &[u8] = b"zxcvbnm,./";
    let b = byte.to_ascii_lowercase();
    if let Some(i) = ROW0.iter().position(|&c| c == b) {
        return Some((0, u8::try_from(i).unwrap_or(u8::MAX)));
    }
    if let Some(i) = ROW1.iter().position(|&c| c == b) {
        return Some((1, u8::try_from(i).unwrap_or(u8::MAX)));
    }
    if let Some(i) = ROW2.iter().position(|&c| c == b) {
        return Some((2, u8::try_from(i).unwrap_or(u8::MAX)));
    }
    if let Some(i) = ROW3.iter().position(|&c| c == b) {
        return Some((3, u8::try_from(i).unwrap_or(u8::MAX)));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keystat_ratio_zero_attempts() {
        let s = KeyStat::default();
        assert_eq!(s.ratio(), 0.0);
    }

    #[test]
    fn keystat_ratio_half() {
        let s = KeyStat {
            attempts: 4,
            errors: 2,
        };
        assert!((s.ratio() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn cell_label_at_returns_empty_for_oob() {
        let rows = LayoutRows {
            row1: vec!["a".into(), "b".into()],
            row2: vec![],
            row3: vec![],
            row4: vec![],
        };
        assert_eq!(cell_label_at(&rows, 0, 0), "a");
        assert_eq!(cell_label_at(&rows, 0, 1), "b");
        assert_eq!(cell_label_at(&rows, 0, 5), "");
        assert_eq!(cell_label_at(&rows, 7, 0), "");
    }
}
