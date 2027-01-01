//! `convert` — 영문 자판으로 친 글쇠를 한글로, 한글을 글쇠로 바꾼다.

use crate::args::{ConvertArgs, command_names};
use crate::config::english_layout;
use crate::output::{CliError, CliResult, Reply};
use crate::{layout, text};
use rust_i18n::t;
use serde_json::json;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use unim::config::english_layout_keymap_name;
use unim::hangul::composer_with_2bul::HangulComposer2Bul;
use unim::hangul::composer_with_3bul::HangulComposer3Bul;
use unim::hangul::jamo::JamoEnum;
use unim::keystroke::keyboard_map::KeyboardMap;
use unim::keystroke::keystrokes_to_korean::keystrokes_to_korean;
use unim::keystroke::profile::ProfileRegistry;
use unim::keystroke::{english_layout_doc, get_keymap_json, resolve_korean_keymap};
use unim::typefix::{KorToEng, KoreanSimulator};

/// 한 줄을 바꾸는 함수.
type Converter = Box<dyn FnMut(&str) -> String>;

pub fn run(args: &ConvertArgs, json: bool) -> CliResult {
    let in_option = |option: &str, e: CliError| {
        let message = format!("{option}: {}", e.message);
        e.message(message).exit(2)
    };
    let korean = layout::resolve_korean(&args.korean_keyboard).map_err(|e| in_option("--korean-keyboard", e))?;
    let english = english_layout(&args.english_keyboard).map_err(|e| in_option("--english-keyboard", e))?;
    let mut convert = converter(&korean, &english_layout_keymap_name(&english), args.decompose);
    let output = args.output.as_deref().filter(|p| *p != Path::new("-"));

    let mut converted = String::new();
    let mut collect = |line: &str| {
        converted.push_str(line);
        converted.push('\n');
        Ok(())
    };
    if let Some(text) = &args.text {
        each_line(text.as_bytes(), &mut convert, &mut collect).map_err(|e| CliError::io(&e))?;
    } else {
        // 있는지부터 모두 확인한다. 앞 파일을 바꿔 내보낸 뒤에 뒤 파일이 없다고 하지 않게.
        let (inputs, warnings) = open_inputs(&args.files)?;
        let streaming = output.is_none() && !json;
        let mut stdout = io::stdout().lock();
        // 파이프로 이어 쓰거나 사람이 직접 칠 때는 한 줄씩 바로 내보낸다.
        let mut stream = |line: &str| {
            writeln!(stdout, "{line}")?;
            stdout.flush()
        };
        let sink: &mut dyn FnMut(&str) -> io::Result<()> = if streaming { &mut stream } else { &mut collect };
        for (name, input) in inputs {
            match each_line(input, &mut convert, sink) {
                Err(e) if streaming && e.kind() == io::ErrorKind::BrokenPipe => return Ok(Reply::default()),
                r => r.map_err(|e| CliError::new("io_error", format!("{name}: {e}")))?,
            }
        }
        if streaming {
            return Ok(Reply::default().warn(warnings));
        }
        if !warnings.is_empty() {
            return finish(converted, output).map(|r| r.warn(warnings));
        }
    }
    finish(converted, output)
}

fn finish(converted: String, output: Option<&Path>) -> CliResult {
    let Some(path) = output else {
        let text = converted.strip_suffix('\n').unwrap_or(&converted);
        let data = json!({ "text": text });
        return Ok(Reply::raw(converted, data));
    };
    write_output(path, converted.as_bytes())
        .map_err(|e| CliError::new("io_error", format!("{}: {e}", path.display())))?;
    Ok(Reply { data: json!({ "output": path, "lines": converted.lines().count() }), ..Reply::default() })
}

/// 다 바꾼 뒤에 쓴다. 그래서 입력과 출력이 같은 파일이어도 내용을 잃지 않는다.
pub fn write_output(path: &Path, content: &[u8]) -> io::Result<()> {
    // `/dev/null`·`NUL`·이름 있는 파이프는 새 파일로 바꿔치기하지 않고 그대로 쓴다.
    if is_device(path) || path.metadata().is_ok_and(|m| !m.is_file()) {
        return File::options().write(true).open(path)?.write_all(content);
    }
    unim::atomic_io::atomic_write(path, content)
}

/// Windows 의 장치 이름(`NUL`·`CON`)인가. 이런 이름은 `metadata` 로 가릴 수 없고, 절대 경로로 바꾸면 `\\.\` 로 시작한다.
fn is_device(path: &Path) -> bool {
    cfg!(windows) && std::path::absolute(path).is_ok_and(|p| p.to_string_lossy().starts_with(r"\\.\"))
}

type Inputs = Vec<(String, Box<dyn BufRead>)>;

fn open_inputs(files: &[PathBuf]) -> Result<(Inputs, Vec<String>), CliError> {
    let stdin = || -> (String, Box<dyn BufRead>) { ("stdin".into(), Box::new(io::stdin().lock())) };
    if files.is_empty() {
        return Ok((vec![stdin()], Vec::new()));
    }
    let mut inputs: Inputs = Vec::new();
    let mut warnings = Vec::new();
    let mut stdin_used = false;
    for file in files {
        if file != Path::new("-") {
            let opened = File::open(file).map_err(|e| open_error(file, &e))?;
            inputs.push((file.display().to_string(), Box::new(BufReader::new(opened))));
        } else if stdin_used {
            warnings.push(t!("warning_multiple_stdin").to_string());
        } else {
            stdin_used = true;
            inputs.push(stdin());
        }
    }
    Ok((inputs, warnings))
}

/// 없는 파일 이름은 명령 오타(`confg show`)이거나 바꿀 글을 바로 적은 것(`unim-cli dkssud`)일 때가 많다.
fn open_error(file: &Path, e: &io::Error) -> CliError {
    let name = file.display().to_string();
    if e.kind() != io::ErrorKind::NotFound {
        return CliError::new("io_error", format!("{name}: {e}"));
    }
    let commands = command_names();
    let hint = if let Some(near) = text::closest(&name, commands.iter().map(String::as_str)) {
        t!("did_you_mean_command", name = near)
    } else {
        t!("convert_text_hint", text = name)
    };
    CliError::new("file_not_found", t!("file_not_found", file = name)).hint(hint)
}

fn each_line(
    input: impl BufRead,
    convert: &mut Converter,
    sink: &mut dyn FnMut(&str) -> io::Result<()>,
) -> io::Result<()> {
    for line in input.lines() {
        sink(&convert(&line?))?;
    }
    Ok(())
}

/// 배열표만으로 바꾸는 네 자판 말고는 갈마들이 같은 규칙이 있어 입력 엔진의 조합 규칙으로 바꾼다.
fn converter(korean: &str, english: &str, decompose: bool) -> Converter {
    if decompose {
        let mut to_keys = KorToEng::new(korean, english);
        return Box::new(move |line| to_keys.convert(line));
    }
    let symbols = resolve_korean_keymap(korean, english).symbols;
    let map = |three_set| {
        let english = english_layout_doc(&ProfileRegistry::new(), english);
        let korean = serde_json::from_str(get_keymap_json(korean)).unwrap_or_default();
        let mut map = KeyboardMap::create_keyboard_map_from_values(&english, &korean, three_set);
        // 자모가 없는 자리는 입력기처럼 QWERTY 자리의 글자를 낸다.
        for (&typed, &out) in &symbols {
            map.entry(typed).or_insert(JamoEnum::Special(out));
        }
        map
    };
    match korean {
        "ko_2bulstd" => {
            let (map, mut composer) = (map(false), HangulComposer2Bul::new());
            Box::new(move |line| keystrokes_to_korean(line, &map, &mut composer))
        }
        "ko_3bul390" | "ko_3bul391" | "ko_3bul_noshift" => {
            let (map, mut composer) = (map(true), HangulComposer3Bul::new());
            Box::new(move |line| keystrokes_to_korean(line, &map, &mut composer))
        }
        _ => {
            let mut simulator = KoreanSimulator::from_layouts(korean, english);
            Box::new(move |line| simulator.convert(line))
        }
    }
}
