//! 한자 사전(`src/data/hanja.txt`)을 줄여 `OUT_DIR/hanja.bin` 으로 담는다.
//!
//! 원문은 6.5MB 라 엔진을 쓰는 실행 파일마다 그만큼 커진다. 세 칸(한글·한자·뜻)을 따로 모아 압축하면 2MB 쯤이다.
//! 푸는 쪽은 `src/hanja/dict.rs` 의 `Table::unpack`.
//!
//! 배포 빌드(`hanja-file` 기능)는 사전을 바이너리에 넣지 않고 파일로 깐다. 그 파일을 `UNIM_HANJA_OUT` 자리에 적는다.
//! Linux 는 줄인 것 그대로, Windows 는 여러 앱이 메모리를 나눠 쓰도록 펼친 것(`src/hanja/format.rs`)이다.

#[path = "src/hanja/format.rs"]
mod format;

use std::path::Path;

const SOURCE: &str = "src/data/hanja.txt";

/// 형식 표시. 형식을 바꾸면 숫자를 올린다(`src/hanja/dict.rs` 의 `MAGIC` 과 같아야 한다).
const MAGIC: &[u8; 8] = b"UNIMHJ01";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={SOURCE}");
    println!("cargo:rerun-if-changed=src/hanja/format.rs");
    let text = std::fs::read_to_string(SOURCE).expect("hanja.txt 읽기");
    let out = std::env::var_os("OUT_DIR").expect("OUT_DIR");
    let packed = pack(&text);
    std::fs::write(Path::new(&out).join("hanja.bin"), &packed).expect("hanja.bin 쓰기");

    println!("cargo:rerun-if-env-changed=UNIM_HANJA_OUT");
    if std::env::var_os("CARGO_FEATURE_HANJA_FILE").is_some()
        && let Some(file) = std::env::var_os("UNIM_HANJA_OUT").filter(|file| !file.is_empty())
    {
        let file = Path::new(&file);
        std::fs::create_dir_all(file.parent().expect("파일 자리")).expect("사전 폴더 만들기");
        let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
        let data = if windows { flatten(&text) } else { packed };
        std::fs::write(file, data).expect("배포용 hanja.bin 쓰기");
    }
}

fn flatten(text: &str) -> Vec<u8> {
    let mut flat = format::Flat::default();
    for (hangul, hanja, meaning) in entries(text) {
        flat.push(hangul, hanja, meaning);
    }
    flat.finish()
}

/// 사전의 (한글, 한자, 뜻). 빈 줄과 설명 줄은 뺀다.
fn entries(text: &str) -> impl Iterator<Item = (&str, &str, &str)> {
    text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')).filter_map(|line| {
        let mut parts = line.splitn(3, ':');
        let mut next = || parts.next().unwrap_or_default();
        let (hangul, hanja, meaning) = (next(), next(), next());
        (!hangul.is_empty() && !hanja.is_empty()).then_some((hangul, hanja, meaning))
    })
}

/// `MAGIC` 뒤에 칸마다 `푼 길이(u32) · 압축 길이(u32) · 압축한 글` 을 이어 적는다. 글은 UTF-16LE 이고 항목 사이는 줄바꿈이다.
/// 한글 칸은 앞 항목과 겹치는 앞글자 수(+1)를 첫 글자로 적고 나머지만 적는다.
fn pack(text: &str) -> Vec<u8> {
    let mut columns = [String::new(), String::new(), String::new()];
    let mut previous = "";
    for (hangul, hanja, meaning) in entries(text) {
        // 찾기가 이분 탐색이라 차례가 어긋나면 낱말이 사라진다.
        assert!(previous <= hangul, "hanja.txt 는 한글 차례여야 한다: {previous} 뒤에 {hangul}");
        // 줄바꿈(10)과 겹치지 않게 8글자까지만 센다.
        let shared = previous.chars().zip(hangul.chars()).take_while(|(a, b)| a == b).count().min(8);
        let mark = char::from(u8::try_from(shared + 1).expect("작은 수"));
        columns[0].push(mark);
        columns[0].extend(hangul.chars().skip(shared));
        columns[1].push_str(hanja);
        columns[2].push_str(meaning);
        for column in &mut columns {
            column.push('\n');
        }
        previous = hangul;
    }

    let mut out = MAGIC.to_vec();
    for column in &columns {
        let raw: Vec<u8> = column.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let packed = miniz_oxide::deflate::compress_to_vec(&raw, 9);
        for len in [raw.len(), packed.len()] {
            out.extend(u32::try_from(len).expect("4GB 미만").to_le_bytes());
        }
        out.extend(packed);
    }
    out
}
