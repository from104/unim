//! 터미널에 보일 글을 다듬는 순수 함수.

/// 터미널 표시 칸 수(동아시아 전각 2칸, 결합·제어 0칸). 외부 크레이트 없이 쓰는 근사값.
fn char_width(c: char) -> usize {
    let u = c as u32;
    if c.is_control() || (0x0300..=0x036F).contains(&u) || u == 0x200B || u == 0x200D {
        return 0;
    }
    let wide = matches!(u,
        0x1100..=0x115F
        | 0x2E80..=0x303E
        | 0x3041..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA960..=0xA97F
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD);
    if wide { 2 } else { 1 }
}

pub fn width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

/// 제어 문자(터미널 이스케이프 포함)를 `�` 로 바꾼다. 탭은 `keep_tab` 일 때만 둔다.
pub fn sanitize(s: &str, keep_tab: bool) -> String {
    s.chars()
        .map(|c| if c.is_control() && !(keep_tab && c == '\t') { '\u{FFFD}' } else { c })
        .collect()
}

/// 첫 줄만 `max` 칸 안으로 줄이고, 잘랐거나 줄이 더 있으면 `…` 를 붙인다.
pub fn preview(s: &str, max: usize) -> String {
    let first = sanitize(s.lines().next().unwrap_or(""), false).replace('\u{FFFD}', " ");
    let mut out = String::new();
    let mut used = 0;
    let fits = width(&first) <= max;
    for c in first.chars() {
        let w = char_width(c);
        if !fits && used + w >= max {
            break;
        }
        used += w;
        out.push(c);
    }
    if !fits || s.lines().nth(1).is_some() {
        out.push('…');
    }
    out
}

/// 칸 너비를 맞춘 표. 마지막 칸은 채우지 않는다.
pub fn table(rows: &[Vec<String>]) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..columns)
        .map(|i| rows.iter().filter_map(|r| r.get(i)).map(|c| width(c)).max().unwrap_or(0))
        .collect();
    let line = |r: &Vec<String>| {
        let mut out = String::new();
        for (i, cell) in r.iter().enumerate() {
            out.push_str(cell);
            if i + 1 < r.len() {
                out.push_str(&" ".repeat(widths[i].saturating_sub(width(cell)) + 2));
            }
        }
        out.trim_end().to_string()
    };
    rows.iter().map(line).collect::<Vec<_>>().join("\n")
}

/// `word` 와 가장 비슷한 후보. 충분히 비슷한 것이 없으면 `None`.
pub fn closest<'a>(word: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    candidates
        .into_iter()
        .map(|c| (strsim::jaro_winkler(word, c), c))
        .filter(|(score, _)| *score > 0.8)
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, c)| c)
}
