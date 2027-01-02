//! 한자 사전 모듈
//!
//! libhangul의 hanja.txt 사전을 검색하는 기능을 제공합니다.
//! 사전은 빌드할 때 줄여서(`build.rs`) 바이너리에 넣고, 처음 찾을 때 한 번 풉니다.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::OnceLock;

/// 줄인 한자 사전(형식은 `build.rs` 의 `pack`)
static PACKED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/hanja.bin"));

/// 한자 항목
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HanjaEntry {
    /// 한글 발음 (검색 키)
    pub hangul: String,
    /// 한자 문자열 (한자 + 혼합 문자 포함 가능)
    pub hanja: String,
    /// 뜻풀이
    pub meaning: String,
}

impl HanjaEntry {
    /// 한자의 첫 번째 문자를 반환합니다.
    /// 순수 한자 문자가 필요한 경우 사용합니다.
    #[must_use]
    pub fn first_hanja_char(&self) -> Option<char> {
        self.hanja.chars().next()
    }
}

/// 푼 사전. 항목마다 문자열을 따로 잡지 않고 한 덩어리 글과 줄 시작 자리만 둔다(항목이 30만 개다).
struct Table {
    /// `한글:한자:뜻\n` 을 한글 차례로 이은 글
    text: String,
    /// 줄마다 시작 자리
    starts: Vec<u32>,
    /// (한자, 음) → 그 뜻이 적힌 단음절 줄. 다음절 후보의 뜻을 글자별로 합성할 때 쓴다.
    char_meaning: HashMap<(char, char), u32>,
    /// 한자 단독 → 그 한자가 뜻과 함께 처음 나오는 단음절 줄.
    ///
    /// 두음법칙·다독음으로 단어 속 음의 단음절 표제어가 없을 때 쓴다.
    /// 예: `역사:歷史` 의 歷 은 단음절 표제어가 "력"이라 `역:歷` 줄이 없다.
    first_meaning: HashMap<char, u32>,
}

impl Table {
    fn unpack() -> Self {
        let mut rest = PACKED;
        let [hangul, hanja, meaning] = std::array::from_fn(|_| unpack_column(&mut rest));
        let mut text = String::with_capacity(hangul.len() * 2 + hanja.len() + meaning.len());
        let mut starts = Vec::with_capacity(hanja.len() / 8);
        let mut char_meaning = HashMap::new();
        let mut first_meaning = HashMap::new();
        let mut key = String::new();
        for ((hangul, hanja), meaning) in hangul.lines().zip(hanja.lines()).zip(meaning.lines()) {
            let mut tail = hangul.chars();
            let shared = tail.next().map_or(0, |n| n as usize - 1);
            let keep = key.char_indices().nth(shared).map_or(key.len(), |(at, _)| at);
            key.truncate(keep);
            key.push_str(tail.as_str());

            let line = index(starts.len());
            starts.push(index(text.len()));
            for part in [&key, ":", hanja, ":", meaning, "\n"] {
                text.push_str(part);
            }
            if let Some(sound) = single_char(&key)
                && first_sense(meaning).is_some()
                && let Some(c) = hanja.chars().next()
            {
                char_meaning.entry((c, sound)).or_insert(line);
                first_meaning.entry(c).or_insert(line);
            }
        }
        text.shrink_to_fit();
        starts.shrink_to_fit();
        char_meaning.shrink_to_fit();
        first_meaning.shrink_to_fit();
        Self { text, starts, char_meaning, first_meaning }
    }

    /// 줄 하나를 (한글, 한자, 뜻)으로 나눈다.
    fn line(&self, line: usize) -> (&str, &str, &str) {
        let tail = &self.text[self.starts[line] as usize..];
        let whole = tail.split_once('\n').map_or(tail, |(whole, _)| whole);
        let (hangul, tail) = whole.split_once(':').unwrap_or((whole, ""));
        let (hanja, meaning) = tail.split_once(':').unwrap_or((tail, ""));
        (hangul, hanja, meaning)
    }

    /// 한글 발음이 같은 줄들
    fn find(&self, hangul: &str) -> Range<usize> {
        let key = |start: u32| {
            let tail = &self.text[start as usize..];
            tail.split_once(':').map_or(tail, |(key, _)| key)
        };
        let from = self.starts.partition_point(|&s| key(s) < hangul);
        let len = self.starts[from..].partition_point(|&s| key(s) == hangul);
        from..from + len
    }

    /// 한자 한 글자의 뜻(첫 항목). `any_sound` 면 그 음의 표제어가 없을 때 음을 가리지 않고 찾는다.
    fn meaning_of(&self, hanja: char, hangul: char, any_sound: bool) -> Option<&str> {
        let line = self
            .char_meaning
            .get(&(hanja, hangul))
            .or_else(|| any_sound.then(|| self.first_meaning.get(&hanja)).flatten())?;
        first_sense(self.line(*line as usize).2)
    }
}

/// `build.rs` 가 적은 칸 하나를 풀고 `rest` 를 다음 칸으로 옮긴다.
fn unpack_column(rest: &mut &[u8]) -> String {
    let mut take = |n: usize| {
        let (head, tail) = rest.split_at(n);
        *rest = tail;
        head
    };
    let mut len = || u32::from_le_bytes(take(4).try_into().expect("4바이트")) as usize;
    let (raw, packed) = (len(), len());
    let bytes = miniz_oxide::inflate::decompress_to_vec_with_limit(take(packed), raw).expect("hanja.bin 형식");
    let units = bytes.as_chunks().0.iter().map(|&unit| u16::from_le_bytes(unit));
    char::decode_utf16(units).map(|c| c.expect("hanja.bin 글자")).collect()
}

/// 표는 자리를 32비트로 적는다. 사전은 수 MB 라 넘지 않는다.
fn index(at: usize) -> u32 {
    u32::try_from(at).expect("4GB 미만")
}

fn single_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    chars.next().filter(|_| chars.next().is_none())
}

/// 뜻풀이의 첫 항목(쉼표 앞). 비었으면 없음.
fn first_sense(meaning: &str) -> Option<&str> {
    meaning.split(',').next().map(str::trim).filter(|s| !s.is_empty())
}

/// 한자 사전
///
/// 한글 발음을 키로 한자 후보 목록을 검색합니다.
/// 만드는 비용은 없고, 처음 찾을 때 프로세스에서 한 번만 사전을 풉니다.
#[derive(Default)]
pub struct HanjaDictionary;

impl HanjaDictionary {
    /// 새 한자 사전을 생성합니다.
    #[must_use]
    pub fn new() -> Self {
        Self
    }

    fn table() -> &'static Table {
        static TABLE: OnceLock<Table> = OnceLock::new();
        TABLE.get_or_init(Table::unpack)
    }

    /// 한글 발음으로 한자를 검색합니다.
    ///
    /// # 인자
    ///
    /// * `hangul` - 검색할 한글 발음 (예: "가", "한")
    ///
    /// # 반환
    ///
    /// 해당 발음의 한자 후보 목록. 없으면 빈 벡터.
    /// 결과는 빈도순 (사전 내 순서)으로 정렬되어 있습니다.
    #[must_use]
    pub fn search(&self, hangul: &str) -> Vec<HanjaEntry> {
        let table = Self::table();
        table
            .find(hangul)
            .map(|line| {
                let (hangul, hanja, meaning) = table.line(line);
                HanjaEntry {
                    hangul: hangul.to_string(),
                    hanja: hanja.to_string(),
                    meaning: meaning.to_string(),
                }
            })
            .collect()
    }

    /// 사전에 해당 한글 발음의 항목이 있는지 확인합니다.
    ///
    /// 선택 영역(대상②) 판정처럼 후보 목록 자체는 필요 없고
    /// 존재 여부만 필요할 때 `search` 대신 쓴다.
    #[must_use]
    pub fn contains(&self, hangul: &str) -> bool {
        !Self::table().find(hangul).is_empty()
    }

    /// 한글 음절의 마지막 문자로 한자를 검색합니다.
    ///
    /// preedit 문자열에서 마지막 음절만 추출하여 검색합니다.
    ///
    /// # 인자
    ///
    /// * `text` - 입력 텍스트 (예: "대한민국" → "국"으로 검색)
    ///
    /// # 반환
    ///
    /// (검색된 음절, 한자 후보 목록) 튜플. 음절이 없거나 결과가 없으면 None.
    #[must_use]
    pub fn search_last_syllable(&self, text: &str) -> Option<(String, Vec<HanjaEntry>)> {
        let last_char = text.chars().last()?;
        let key = last_char.to_string();
        let results = self.search(&key);
        if results.is_empty() {
            None
        } else {
            Some((key, results))
        }
    }

    /// 후보 팝업에 표시할 뜻을 계산합니다.
    ///
    /// 원본 뜻(`entry.meaning`)이 있고 표제어(`entry.hangul`)와 다르면 그대로 쓴다.
    /// 다음절 항목은 뜻이 비어 있거나 표제어를 되풀이하는 경우가 많아(예: `국가:國家:`)
    /// 그 경우 글자별 뜻을 단음절 표제어에서 찾아 `" · "` 로 이어 붙인다.
    /// 거기 없는 글자(두음법칙·다독음)는 음을 가리지 않은 뜻(한자 단독,
    /// 첫 등장 뜻)으로 대신해 빈칸을 남기지 않는다.
    ///
    /// 단, 폴백은 **다음절에만** 쓴다. 단음절은 그 글자 자체가 표제어라 폴백이
    /// 곧 다른 음의 뜻이 된다(예: `가:价:` → '착할 개'). 뜻이 빈 단음절은 빈 채로 둔다.
    #[must_use]
    pub fn display_meaning(&self, entry: &HanjaEntry) -> String {
        if !entry.meaning.is_empty() && entry.meaning != entry.hangul {
            return entry.meaning.clone();
        }

        let hangul_chars: Vec<char> = entry.hangul.chars().collect();
        let hanja_chars: Vec<char> = entry.hanja.chars().collect();
        if hangul_chars.is_empty() || hangul_chars.len() != hanja_chars.len() {
            // 글자 수가 어긋나면(혼합 문자 등) 합성 불가 — 원본 그대로 반환
            return entry.meaning.clone();
        }

        let table = Self::table();
        let allow_fallback = hangul_chars.len() > 1;
        hangul_chars
            .into_iter()
            .zip(hanja_chars)
            .filter_map(|(h, c)| table.meaning_of(c, h, allow_fallback))
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// 사전에 포함된 총 항목 수를 반환합니다.
    #[must_use]
    pub fn entry_count(&self) -> usize {
        Self::table().starts.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dictionary_load() {
        let dict = HanjaDictionary::new();
        // 사전이 비어있지 않은지 확인
        assert!(dict.entry_count() > 0, "사전이 비어 있음");
    }

    /// 줄여 넣은 사전이 원문과 한 항목도 다르지 않아야 한다.
    #[test]
    fn packed_dictionary_matches_source() {
        let mut expected: HashMap<&str, Vec<(&str, &str)>> = HashMap::new();
        let mut count = 0;
        for line in include_str!("../data/hanja.txt").lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let parts: Vec<&str> = line.splitn(3, ':').collect();
            expected.entry(parts[0]).or_default().push((parts[1], parts[2]));
            count += 1;
        }
        let dict = HanjaDictionary::new();
        assert_eq!(dict.entry_count(), count);
        for (hangul, want) in expected {
            let found = dict.search(hangul);
            let got: Vec<_> = found.iter().map(|e| (e.hanja.as_str(), e.meaning.as_str())).collect();
            assert_eq!(got, want, "{hangul}");
            assert!(found.iter().all(|e| e.hangul == hangul));
        }
    }

    #[test]
    fn missing_words_find_nothing() {
        let dict = HanjaDictionary::new();
        for word in ["", "a", "ㄱ", "힣힣힣", "가나다라마"] {
            assert!(!dict.contains(word), "{word}");
            assert!(dict.search(word).is_empty(), "{word}");
        }
    }

    /// libhangul 최신 사전에서 가져온 낱말.
    #[test]
    fn words_synced_from_libhangul() {
        let dict = HanjaDictionary::new();
        for (hangul, hanja) in [
            ("범용", "汎用"),
            ("범용전자계산기", "汎用電子計算機"),
            ("희토류광물", "稀土類鑛物"),
            ("희토류코발트자석", "稀土類코발트磁石"),
        ] {
            let found = dict.search(hangul);
            assert!(found.iter().any(|e| e.hanja == hanja), "{hangul}");
        }
    }

    #[test]
    fn test_search_last_syllable() {
        let dict = HanjaDictionary::new();

        // "대한민국" → "국"으로 검색
        let result = dict.search_last_syllable("대한민국");
        assert!(result.is_some());

        let (syllable, entries) = result.unwrap();
        assert_eq!(syllable, "국");
        assert_ne!(entries, [] as [crate::hanja::dict::HanjaEntry; 0]);
    }
}
