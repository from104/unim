//! 한/영 문자열 변환 명령

use rust_i18n::t;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use unim::hangul::composer_with_2bul::HangulComposer2Bul;
use unim::hangul::composer_with_3bul::HangulComposer3Bul;
use unim::keystroke::keyboard_map::KeyboardMap;
use unim::keystroke::keystrokes_to_korean::keystrokes_to_korean;
use unim::typefix::{KorToEng, KoreanSimulator};
use unim::unim_log;
use super::args::{Cli, ConversionMode, EnglishKeyboardMode};

// ─────────────────────────────────────────────────────────────────────────────
// Conversion path
// ─────────────────────────────────────────────────────────────────────────────

pub(super) struct ConvertConfig {
    pub(super) input_files: Vec<String>,
    pub(super) output_file: Option<String>,
    pub(super) korean_layout: String,
    pub(super) english_keyboard_mode: EnglishKeyboardMode,
    pub(super) conversion_mode: ConversionMode,
    pub(super) warnings: Vec<String>,
}

impl ConvertConfig {
    pub(super) fn from_cli(cli: &Cli) -> Self {
        let mut input_files = Vec::new();
        let mut warnings = Vec::new();
        let mut has_stdin_input = false;

        if cli.input_files.is_empty() {
            input_files.push("-".to_string());
        } else {
            for file in &cli.input_files {
                if file == "-" {
                    if has_stdin_input {
                        warnings.push(t!("warning_multiple_stdin").to_string());
                    } else {
                        has_stdin_input = true;
                        input_files.push(file.clone());
                    }
                } else {
                    input_files.push(file.clone());
                }
            }
        }

        let conversion_mode = if cli.decompose {
            ConversionMode::KoreanToEnglish
        } else {
            ConversionMode::EnglishToKorean
        };

        ConvertConfig {
            input_files,
            output_file: cli.output.clone(),
            korean_layout: cli.korean_keyboard.clone(),
            english_keyboard_mode: cli.english_keyboard,
            conversion_mode,
            warnings,
        }
    }
}

pub(super) fn run_convert(config: &ConvertConfig) -> io::Result<()> {
    let mut inputs: Vec<Box<dyn BufRead>> = Vec::new();
    if config.input_files.is_empty() {
        inputs.push(Box::new(io::stdin().lock()));
    } else {
        for file in &config.input_files {
            if file == "-" {
                inputs.push(Box::new(io::stdin().lock()));
            } else {
                let input = File::open(Path::new(file))?;
                inputs.push(Box::new(BufReader::new(input)));
            }
        }
    }

    let mut output: Box<dyn Write> = match &config.output_file {
        Some(file) if file == "-" => Box::new(io::stdout()),
        Some(file) => Box::new(File::create(Path::new(file))?),
        None => Box::new(io::stdout()),
    };

    let en_keymap_name = match config.english_keyboard_mode {
        EnglishKeyboardMode::Qwerty => "en_qwerty",
        EnglishKeyboardMode::Dvorak => "en_dvorak",
        EnglishKeyboardMode::Colemak => "en_colemak",
        EnglishKeyboardMode::ColemakDh => "en_colemak_dh",
        EnglishKeyboardMode::Workman => "en_workman",
    };

    let korean_keymap_name = config.korean_layout.as_str();

    unim_log!(
        "CLI",
        "변환 시작: 영어자판={}, 한글자판={}",
        en_keymap_name,
        korean_keymap_name
    );

    match config.conversion_mode {
        ConversionMode::EnglishToKorean => {
            unim_log!("CLI", "변환 모드: 영어 -> 한글");
            // 예전부터 있던 네 자판은 배열표만으로 바꾼다. 나머지는 갈마들이 같은 자판 규칙이 있어
            // 입력 엔진과 같은 조합 규칙으로 바꾼다.
            let en_json = unim::keystroke::get_keymap_json(en_keymap_name);
            let ko_json = unim::keystroke::get_keymap_json(korean_keymap_name);
            match korean_keymap_name {
                "ko_2bulstd" => process_with_2bul(inputs, &mut output, en_json, ko_json)?,
                "ko_3bul390" | "ko_3bul391" | "ko_3bul_noshift" => process_with_3bul(inputs, &mut output, en_json, ko_json)?,
                _ => {
                    let mut sim = KoreanSimulator::from_layouts(korean_keymap_name, en_keymap_name);
                    process_lines(inputs, &mut output, |line| sim.convert(line))?;
                }
            }
        }
        ConversionMode::KoreanToEnglish => {
            unim_log!("CLI", "변환 모드: 한글 -> 영어");
            let mut converter = KorToEng::new(korean_keymap_name, en_keymap_name);
            process_lines(inputs, &mut output, |line| converter.convert(line))?;
        }
    }

    unim_log!("CLI", "변환 완료");
    Ok(())
}

fn process_lines(
    inputs: Vec<Box<dyn BufRead>>,
    output: &mut Box<dyn Write>,
    mut convert: impl FnMut(&str) -> String,
) -> io::Result<()> {
    for input in inputs {
        for line in input.lines() {
            writeln!(output, "{}", convert(&line?))?;
        }
    }
    Ok(())
}

fn process_with_2bul(
    inputs: Vec<Box<dyn BufRead>>,
    output: &mut Box<dyn Write>,
    en_json: &str,
    ko_json: &str,
) -> io::Result<()> {
    let mut korean_composer = HangulComposer2Bul::new();
    let keyboard_map = KeyboardMap::create_keyboard_map_from_str(en_json, ko_json, false);

    process_lines(inputs, output, |line| keystrokes_to_korean(line, &keyboard_map, &mut korean_composer))
}

fn process_with_3bul(
    inputs: Vec<Box<dyn BufRead>>,
    output: &mut Box<dyn Write>,
    en_json: &str,
    ko_json: &str,
) -> io::Result<()> {
    let mut korean_composer = HangulComposer3Bul::new();
    let keyboard_map = KeyboardMap::create_keyboard_map_from_str(en_json, ko_json, true);

    process_lines(inputs, output, |line| keystrokes_to_korean(line, &keyboard_map, &mut korean_composer))
}
