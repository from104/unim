//! 한자 사전 모듈
//!
//! libhangul의 hanja.txt 사전을 검색하는 기능을 제공합니다.
//! 사전은 빌드할 때 줄여서(`build.rs`) 바이너리에 넣고, 처음 찾을 때 한 번 펼칩니다.
//! 배포 빌드(`hanja-file`)는 넣는 대신 함께 까는 파일 하나를 읽습니다. Linux 는 줄인 파일을 펼치고,
//! 앱마다 입력기 DLL 이 올라가는 Windows 는 펼쳐 둔 파일을 메모리에 얹어 모든 앱이 한 벌을 나눠 씁니다.

use super::format::{FLAT_MAGIC, Flat, first_sense};
use std::ops::{Deref, Range};
use std::sync::OnceLock;

/// 줄인 사전의 형식 표시(`build.rs` 의 `MAGIC`). 업그레이드 전부터 떠 있던 프로그램이 새 형식의 파일을 읽는 일을 막는다.
const MAGIC: &[u8] = b"UNIMHJ01";

/// 사전을 읽는다.
#[cfg(not(feature = "hanja-file"))]
fn load() -> Option<Table> {
    Table::unpack(include_bytes!(concat!(env!("OUT_DIR"), "/hanja.bin")))
}

/// 사전을 읽는다. 실행 파일 곁의 `lib/unim` 을 먼저 보고, 없으면 빌드할 때 정한 자리를 본다
/// (앱 안에서 도는 C 라이브러리는 실행 파일이 남의 것이다).
#[cfg(all(not(windows), feature = "hanja-file"))]
fn load() -> Option<Table> {
    let beside = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.parent()?.join("lib/unim/hanja.bin")));
    let fixed = option_env!("UNIM_SHARED_DIR").map(|dir| std::path::Path::new(dir).join("hanja.bin"));
    beside.into_iter().chain(fixed).find_map(|file| Table::unpack(&std::fs::read(file).ok()?))
}

/// 사전을 읽는다. 이 코드가 든 DLL·EXE 와 같은 폴더에 깔린다.
#[cfg(all(windows, feature = "hanja-file"))]
fn load() -> Option<Table> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_DELETE: u32 = 4;

    struct Mapped {
        map: memmap2::Mmap,
        /// 얹어 둔 동안 남이 쓰지 못하게 쥐고 있는다.
        _file: std::fs::File,
    }

    impl Deref for Mapped {
        type Target = [u8];
        fn deref(&self) -> &[u8] {
            &self.map
        }
    }

    // 쓰기는 나누지 않는다. 읽는 중에 내용이 바뀌면 안 된다. 지우기(이름 바꾸기)는 업그레이드가 한다.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .open(module_dir()?.join("hanja-1.dat"))
        .ok()?;
    // SAFETY: 설치 폴더의 파일은 관리자만 바꿀 수 있고, 설치 프로그램은 고쳐 쓰지 않고 새 파일로 바꾼다. 쓰기를 막는 핸들도 매핑과 함께 산다.
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    Table::open(Box::new(Mapped { map, _file: file }))
}

/// 이 코드가 든 DLL·EXE 의 폴더. TSF DLL 안에서는 실행 파일이 남의 앱이라 `current_exe` 를 쓸 수 없다.
#[cfg(all(windows, feature = "hanja-file"))]
fn module_dir() -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
        GetModuleHandleExW,
    };

    static HERE: u8 = 0;
    let mut module = HMODULE::default();
    let mut path = [0; 1024];
    // SAFETY: 주소는 이 모듈의 것이고 참조 수를 바꾸지 않는다. 버퍼 길이는 슬라이스가 전한다.
    let len = unsafe {
        let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        GetModuleHandleExW(flags, windows::core::PCWSTR((&raw const HERE).cast()), &raw mut module).ok()?;
        GetModuleFileNameW(Some(module), &mut path) as usize
    };
    // 가득 찼으면 잘린 경로다.
    let file = std::path::PathBuf::from(std::ffi::OsString::from_wide(path.get(..len).filter(|p| p.len() < 1024)?));
    Some(file.parent()?.to_path_buf())
}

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

/// 펼친 사전(형식은 `format.rs`).
///
/// 남의 앱 안에서 도는 코드이고 Windows 에서는 패닉이 그 앱을 끝낸다. 파일이 깨졌어도 자리를 넘겨 읽지 않고 빈 값을 낸다.
struct Table {
    data: Box<dyn Deref<Target = [u8]> + Send + Sync>,
    /// 줄 시작 자리
    starts: Range<usize>,
    /// (한자, 음, 줄)
    by_sound: Range<usize>,
    /// (한자, 줄)
    first: Range<usize>,
    /// 글
    text: Range<usize>,
}

impl Table {
    /// 머리말과 길이를 확인한다. 형식이 다르거나 잘렸으면 없음.
    fn open(data: Box<dyn Deref<Target = [u8]> + Send + Sync>) -> Option<Self> {
        let counts = data.strip_prefix(FLAT_MAGIC)?.as_chunks::<4>().0.get(..4)?;
        let [text, lines, by_sound, first] = [0, 1, 2, 3].map(|i| u32::from_le_bytes(counts[i]) as usize);
        let mut at = FLAT_MAGIC.len() + 16;
        let mut part = |count: usize, size: usize| {
            let from = at;
            at = at.checked_add(count.checked_mul(size)?)?;
            Some(from..at)
        };
        let (starts, by_sound, first, text) = (part(lines, 4)?, part(by_sound, 12)?, part(first, 8)?, part(text, 1)?);
        (text.end == data.len()).then_some(Self { data, starts, by_sound, first, text })
    }

    /// 줄인 사전을 펼친다. 형식이 다르거나 깨졌으면 없음.
    #[cfg_attr(all(windows, feature = "hanja-file", not(test)), expect(dead_code, reason = "펼쳐 둔 파일을 읽는다"))]
    fn unpack(packed: &[u8]) -> Option<Self> {
        let mut rest = packed.strip_prefix(MAGIC)?;
        let mut column = || unpack_column(&mut rest);
        let (hangul, hanja, meaning) = (column()?, column()?, column()?);
        // 한글 칸은 앞 줄과 겹치는 앞글자 수(+1)로 시작한다.
        let mut key = String::new();
        let mut flat = Flat::default();
        for ((line, hanja), meaning) in hangul.lines().zip(hanja.lines()).zip(meaning.lines()) {
            let mut tail = line.chars();
            let shared = tail.next().map_or(0, |n| (n as usize).saturating_sub(1));
            let keep = key.char_indices().nth(shared).map_or(key.len(), |(at, _)| at);
            key.truncate(keep);
            key.push_str(tail.as_str());
            flat.push(&key, hanja, meaning);
        }
        drop((hangul, hanja, meaning));
        Self::open(Box::new(flat.finish()))
    }

    fn part(&self, part: &Range<usize>) -> &[u8] {
        self.data.get(part.clone()).unwrap_or_default()
    }

    /// 줄 시작 자리들
    fn starts(&self) -> &[[u8; 4]] {
        self.part(&self.starts).as_chunks().0
    }

    /// `start` 부터 줄바꿈까지
    fn whole(&self, start: [u8; 4]) -> &[u8] {
        let tail = self.part(&self.text).get(u32::from_le_bytes(start) as usize..).unwrap_or_default();
        tail.split(|&b| b == b'\n').next().unwrap_or_default()
    }

    /// 줄 하나를 (한글, 한자, 뜻)으로 나눈다.
    fn line(&self, line: usize) -> (&str, &str, &str) {
        let whole = self.starts().get(line).map_or(&[][..], |&start| self.whole(start));
        let mut parts = std::str::from_utf8(whole).unwrap_or_default().splitn(3, ':');
        let mut next = || parts.next().unwrap_or_default();
        (next(), next(), next())
    }

    /// 한글 발음이 같은 줄들
    fn find(&self, hangul: &str) -> Range<usize> {
        // UTF-8 은 바이트 차례가 글자 차례와 같다.
        let key = |start: [u8; 4]| self.whole(start).split(|&b| b == b':').next().unwrap_or_default();
        let starts = self.starts();
        let from = starts.partition_point(|&s| key(s) < hangul.as_bytes());
        let len = starts[from..].partition_point(|&s| key(s) == hangul.as_bytes());
        from..from + len
    }

    /// 한자 한 글자의 뜻(첫 항목). `any_sound` 면 그 음의 표제어가 없을 때 음을 가리지 않고 찾는다.
    fn meaning_of(&self, hanja: char, hangul: char, any_sound: bool) -> Option<&str> {
        let number = |bytes: [u8; 4]| u32::from_le_bytes(bytes);
        let (hanja, hangul) = (u32::from(hanja), u32::from(hangul));
        let by_sound = self.part(&self.by_sound).as_chunks::<4>().0.as_chunks::<3>().0;
        let first = self.part(&self.first).as_chunks::<4>().0.as_chunks::<2>().0;
        let exact = by_sound
            .binary_search_by(|&[c, sound, _]| number(c).cmp(&hanja).then(number(sound).cmp(&hangul)))
            .map(|at| by_sound[at][2]);
        let any = || {
            first.binary_search_by(|&[c, _]| number(c).cmp(&hanja)).ok().map(|at| first[at][1])
        };
        let line = exact.ok().or_else(|| any_sound.then(any).flatten())?;
        first_sense(self.line(number(line) as usize).2)
    }
}

/// `build.rs` 가 적은 칸 하나를 풀고 `rest` 를 다음 칸으로 옮긴다.
fn unpack_column(rest: &mut &[u8]) -> Option<String> {
    let mut take = |n: usize| {
        let (head, tail) = rest.split_at_checked(n)?;
        *rest = tail;
        Some(head)
    };
    let mut len = || Some(u32::from_le_bytes(take(4)?.try_into().ok()?) as usize);
    let (raw, packed) = (len()?, len()?);
    let bytes = miniz_oxide::inflate::decompress_to_vec_with_limit(take(packed)?, raw).ok()?;
    let units = bytes.as_chunks().0.iter().map(|&unit| u16::from_le_bytes(unit));
    char::decode_utf16(units).collect::<Result<_, _>>().ok()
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

    fn table() -> Option<&'static Table> {
        static TABLE: OnceLock<Table> = OnceLock::new();
        if let Some(table) = TABLE.get() {
            return Some(table);
        }
        // 실패는 굳히지 않는다. 꾸러미를 바꾸는 동안 잠깐 없었을 수 있다.
        let Some(table) = load() else {
            crate::unim_log!("HANJA", "한자 사전을 읽지 못해 후보를 내지 않는다");
            return None;
        };
        Some(TABLE.get_or_init(|| table))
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
        let Some(table) = Self::table() else { return Vec::new() };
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
        Self::table().is_some_and(|table| !table.find(hangul).is_empty())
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

        let Some(table) = Self::table() else { return entry.meaning.clone() };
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
        Self::table().map_or(0, |table| table.starts().len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const PACKED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/hanja.bin"));

    #[test]
    fn broken_dictionary_is_refused() {
        assert!(Table::unpack(PACKED).is_some());
        assert!(Table::unpack(&[]).is_none());
        for cut in [7, 8, 11, 15, 100, PACKED.len() / 2, PACKED.len() - 1] {
            assert!(Table::unpack(&PACKED[..cut]).is_none(), "{cut}바이트에서 잘린 파일");
        }
        let mut other = PACKED.to_vec();
        other[7] = b'2';
        assert!(Table::unpack(&other).is_none(), "다른 형식");
    }

    /// 펼친 파일이 잘렸으면 거절하고, 속이 깨졌으면 틀린 답을 낼 수는 있어도 멈추지 않는다.
    #[test]
    fn broken_flat_file_never_panics() {
        let mut flat = Flat::default();
        for (hangul, hanja, meaning) in [("가", "家", "집"), ("가가", "家家", ""), ("국", "國", "나라, 국가")] {
            flat.push(hangul, hanja, meaning);
        }
        let good = flat.finish();
        for cut in 0..good.len() {
            assert!(Table::open(Box::new(good[..cut].to_vec())).is_none(), "{cut}바이트에서 잘린 파일");
        }
        for at in 0..good.len() {
            for value in [0, 0x0a, 0x3a, 0x7f, 0x80, 0xff] {
                let mut bad = good.clone();
                bad[at] = value;
                let Some(table) = Table::open(Box::new(bad)) else { continue };
                for key in ["", "가", "가가", "국", "힣"] {
                    for line in table.find(key) {
                        let _ = table.line(line);
                    }
                }
                let _ = (table.meaning_of('國', '국', true), table.meaning_of('家', '국', true));
            }
        }
    }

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
