// 번들 번역 문맥 보정 — build.rs(include!)와 단위 테스트(#[path])가 함께 쓴다.
//
// Slint 1.12~1.19 의 `@tr("…")` 는 문맥(msgctxt)을 지정하지 않으면 **그 문자열이 든
// 최상위 컴포넌트·전역 이름**을 문맥으로 삼는다. 번들 번역은 (문맥, msgid) 로
// 정확히 찾으므로, msgctxt 없는 .po 항목은 하나도 매칭되지 않아 영어 화면이
// 통째로 한국어로 남았다(0.5.0 까지의 결함, 2026-12-15 확인).
//
// .po 는 사람이 고치기 쉽게 msgctxt 없이 유지하고, 빌드 때 이 모듈이 .slint 를
// 읽어 msgid 별로 쓰인 컴포넌트를 모은 뒤 항목을 문맥마다 복제한 사본을 만든다.

use std::collections::{BTreeMap, BTreeSet};

/// `@tr` 문자열을 두는 .slint 파일들(`ui/` 아래). 여기 없는 파일의 문자열은 영어 번역에서 빠진다.
pub const TR_SOURCES: [&str; 4] = ["settings.slint", "parts.slint", "strings.slint", "snippet_add.slint"];

/// Slint 문자열 리터럴 본문(따옴표 안)을 실제 문자열로 푼다.
fn unescape_slint(raw: &str) -> String {
    let mut out = String::new();
    let mut it = raw.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(o) => out.push(o), // \" \\ \{ 등은 그 글자 그대로
            None => out.push('\\'),
        }
    }
    out
}

/// .slint 소스에서 `@tr("…")` 원문을 컴포넌트(문맥)별로 모은다.
/// 반환: msgid → 그 msgid 를 쓰는 문맥 이름 집합.
#[must_use]
pub fn collect_tr_contexts(slint_src: &str) -> BTreeMap<String, BTreeSet<String>> {
    let mut map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut context = String::new();
    for line in slint_src.lines() {
        // 최상위 선언은 들여쓰기 없이 시작한다: `[export] component|global 이름`.
        if !line.starts_with([' ', '\t']) {
            let mut words = line.split_whitespace();
            let mut w = words.next();
            if w == Some("export") {
                w = words.next();
            }
            if matches!(w, Some("component" | "global"))
                && let Some(name) = words.next() {
                    context = name.trim_end_matches('{').to_string();
                }
        }
        let mut rest = line;
        while let Some(pos) = rest.find("@tr(") {
            rest = &rest[pos + 4..];
            let Some(q) = rest.find('"') else { break };
            let body = &rest[q + 1..];
            let mut end = None;
            let mut escaped = false;
            for (i, c) in body.char_indices() {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == '"' {
                    end = Some(i);
                    break;
                }
            }
            let Some(end) = end else { break };
            map.entry(unescape_slint(&body[..end]))
                .or_default()
                .insert(context.clone());
            rest = &body[end + 1..];
        }
    }
    map
}

/// .po 의 따옴표 문자열 본문을 실제 문자열로 푼다.
fn unescape_po(raw: &str) -> String {
    unescape_slint(raw)
}

/// .po 항목 하나: msgid·msgstr 원문 줄(따옴표 포함)을 그대로 보관해 다시 쓴다.
pub struct PoEntry {
    pub msgid: String,
    pub raw_msgid: Vec<String>,
    pub raw_msgstr: Vec<String>,
}

/// 머리 항목(msgid "")과 본 항목들을 나눠 돌려준다. 주석 줄은 버린다.
#[must_use]
pub fn parse_po(src: &str) -> (Vec<String>, Vec<PoEntry>) {
    let mut header = Vec::new();
    let mut entries = Vec::new();
    let mut cur_id: Vec<String> = Vec::new();
    let mut cur_str: Vec<String> = Vec::new();
    let mut in_str = false;
    let flush = |id: &mut Vec<String>, st: &mut Vec<String>, header: &mut Vec<String>, entries: &mut Vec<PoEntry>| {
        if id.is_empty() {
            return;
        }
        let msgid: String = id
            .iter()
            .map(|l| unescape_po(l.trim().trim_start_matches("msgid").trim().trim_matches('"')))
            .collect();
        if msgid.is_empty() {
            header.append(id);
            header.append(st);
        } else {
            entries.push(PoEntry { msgid, raw_msgid: std::mem::take(id), raw_msgstr: std::mem::take(st) });
        }
    };
    for line in src.lines() {
        let t = line.trim();
        if t.starts_with("msgid ") {
            flush(&mut cur_id, &mut cur_str, &mut header, &mut entries);
            cur_id.push(line.to_string());
            in_str = false;
        } else if t.starts_with("msgstr") {
            cur_str.push(line.to_string());
            in_str = true;
        } else if t.starts_with('"') {
            if in_str {
                cur_str.push(line.to_string());
            } else {
                cur_id.push(line.to_string());
            }
        }
    }
    flush(&mut cur_id, &mut cur_str, &mut header, &mut entries);
    (header, entries)
}

/// msgctxt 없는 .po 를 문맥별 복제본으로 바꾼다. .slint 에 없는 msgid 는 버린다.
#[must_use]
pub fn contextualize_po(po_src: &str, contexts: &BTreeMap<String, BTreeSet<String>>) -> String {
    use std::fmt::Write as _;
    let (header, entries) = parse_po(po_src);
    let mut out = header.join("\n");
    out.push_str("\n\n");
    for e in &entries {
        let Some(ctxs) = contexts.get(&e.msgid) else { continue };
        for ctx in ctxs {
            let _ = writeln!(out, "msgctxt \"{ctx}\"");
            for l in &e.raw_msgid {
                out.push_str(l);
                out.push('\n');
            }
            for l in &e.raw_msgstr {
                out.push_str(l);
                out.push('\n');
            }
            out.push('\n');
        }
    }
    out
}
