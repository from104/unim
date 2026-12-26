//! `--download-model <id>` 진입점. 받기·진행 줄 프로토콜·종료 코드는 `unim_asr::download` 에 있고,
//! 여기서는 UNIM 사용자 모델 폴더를 정해 넘긴다.

use std::io::{self, Write};
use std::process::ExitCode;

use unim::config::VoiceModel;
use unim::voice_models::{catalog_entry, user_dir};
use unim_asr::download::{download_model, DlError};

pub fn run_cli(id: &str) -> ExitCode {
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let result = match VoiceModel::parse(id).as_ref().and_then(catalog_entry) {
        None => Err(DlError::UnknownModel),
        Some(e) => match user_dir() {
            Some(d) => download_model(e, d, &mut out),
            None => Err(DlError::Io("사용자 데이터 폴더를 알 수 없음".into())),
        },
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let line = e.line();
            if !line.is_empty() {
                let _ = writeln!(out, "{line}").and_then(|()| out.flush());
            }
            ExitCode::from(e.exit_code())
        }
    }
}
