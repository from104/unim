//! 바로 찾을 수 있게 펼친 사전의 형식. 만드는 쪽만 여기 있고 `build.rs` 와 `dict.rs` 가 함께 쓴다.
//!
//! 숫자는 모두 u32 리틀 엔디언이다. 푸는 일 없이 파일을 메모리에 얹어 여러 프로세스가 함께 읽을 수 있다.
//!
//! ```text
//! FLAT_MAGIC(8) · 글 길이 · 줄 수 · 음별 뜻 수 · 첫 뜻 수
//! 줄 시작 자리[줄 수]
//! (한자, 음, 줄)[음별 뜻 수]   — (한자, 음) 차례
//! (한자, 줄)[첫 뜻 수]         — 한자 차례
//! 글: `한글:한자:뜻\n` 을 한글 차례로 이은 것(UTF-8)
//! ```

use std::collections::BTreeMap;

/// 형식 표시. 형식을 바꾸면 숫자와 `Makefile`·`unim.wxs`·`dict.rs` 의 파일 이름(`hanja-1.dat`)을 함께 올린다.
pub const FLAT_MAGIC: &[u8; 8] = b"UNIMHD01";

/// 한글 차례로 한 줄씩 받아 펼친다.
#[derive(Default)]
pub struct Flat {
    text: String,
    starts: Vec<u32>,
    /// (한자, 음) → 그 뜻이 적힌 첫 단음절 줄. 다음절 후보의 뜻을 글자별로 합성할 때 쓴다.
    by_sound: BTreeMap<(char, char), u32>,
    /// 한자 → 음과 상관없이 뜻과 함께 처음 나오는 단음절 줄. 두음법칙·다독음으로 단어 속 음의 단음절 표제어가 없을 때
    /// 쓴다. 예: `역사:歷史` 의 歷 은 단음절 표제어가 "력"이라 `역:歷` 줄이 없다.
    first: BTreeMap<char, u32>,
}

impl Flat {
    pub fn push(&mut self, hangul: &str, hanja: &str, meaning: &str) {
        let line = number(self.starts.len());
        self.starts.push(number(self.text.len()));
        for part in [hangul, ":", hanja, ":", meaning, "\n"] {
            self.text.push_str(part);
        }
        let mut sounds = hangul.chars();
        if let (Some(sound), None) = (sounds.next(), sounds.next())
            && first_sense(meaning).is_some()
            && let Some(c) = hanja.chars().next()
        {
            self.by_sound.entry((c, sound)).or_insert(line);
            self.first.entry(c).or_insert(line);
        }
    }

    pub fn finish(self) -> Vec<u8> {
        let Self { text, starts, by_sound, first } = self;
        let counts = [text.len(), starts.len(), by_sound.len(), first.len()];
        let size = FLAT_MAGIC.len() + 16 + text.len() + starts.len() * 4 + by_sound.len() * 12 + first.len() * 8;
        let mut out = Vec::with_capacity(size);
        out.extend(FLAT_MAGIC);
        let numbers = counts
            .into_iter()
            .map(number)
            .chain(starts)
            .chain(by_sound.into_iter().flat_map(|((c, sound), line)| [u32::from(c), u32::from(sound), line]))
            .chain(first.into_iter().flat_map(|(c, line)| [u32::from(c), line]));
        out.extend(numbers.flat_map(u32::to_le_bytes));
        out.extend(text.into_bytes());
        out
    }
}

/// 뜻풀이의 첫 항목(쉼표 앞). 비었으면 없음.
pub fn first_sense(meaning: &str) -> Option<&str> {
    meaning.split(',').next().map(str::trim).filter(|s| !s.is_empty())
}

/// 사전은 수 MB 라 32비트를 넘지 않는다.
fn number(at: usize) -> u32 {
    u32::try_from(at).expect("4GB 미만")
}
