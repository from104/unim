//! 명령 결과와 출력 형식.
//!
//! `--json` 이면 표준 출력에 JSON 객체 하나만 낸다: 성공은 `{"ok":true,"data":…,"warnings":[…]}`,
//! 실패는 `{"ok":false,"error":{"code","message",…},"warnings":[…]}`. `ok` 는 종료 코드 0 과 같은 뜻이다.
//! `code` 는 언어와 무관한 고정 이름이다(목록은 `SPEC.md`).

use crate::text;
use rust_i18n::t;
use serde_json::{Map, Value, json};
use std::io::{self, Write};
use std::ops::{Deref, DerefMut};
use std::process::ExitCode;

pub type CliResult = Result<Reply, CliError>;

/// 성공한 명령의 결과.
#[derive(Debug, Default)]
pub struct Reply {
    /// 사람이 읽을 문장. 비면 아무것도 찍지 않는다.
    pub text: String,
    /// `--json` 의 `data`.
    pub data: Value,
    pub warnings: Vec<String>,
    /// 끝에 줄바꿈을 붙이지 않는다(내용을 그대로 내보내는 명령).
    pub raw: bool,
}

impl Reply {
    pub fn new(text: impl Into<String>, data: Value) -> Self {
        Self { text: text.into(), data, ..Self::default() }
    }

    pub fn raw(text: impl Into<String>, data: Value) -> Self {
        Self { raw: true, ..Self::new(text, data) }
    }

    pub fn warn(mut self, warnings: Vec<String>) -> Self {
        self.warnings.extend(warnings);
        self
    }
}

/// 실패한 명령의 결과. `Result` 를 가볍게 하려고 내용은 따로 둔다.
#[derive(Debug)]
pub struct CliError(Box<Failure>);

#[derive(Debug)]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
    /// 해 볼 수 있는 다음 행동.
    pub hint: Option<String>,
    /// 받을 수 있는 값.
    pub allowed: Vec<String>,
    /// 일부만 성공했을 때의 결과 등.
    pub data: Value,
    /// 실패하기 전에 이미 된 일(사람용).
    pub done: String,
    pub warnings: Vec<String>,
    pub exit: u8,
}

impl CliError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self(Box::new(Failure {
            code,
            message: message.into(),
            hint: None,
            allowed: Vec::new(),
            data: Value::Null,
            done: String::new(),
            warnings: Vec::new(),
            exit: 1,
        }))
    }

    pub fn message(mut self, message: impl Into<String>) -> Self {
        self.message = message.into();
        self
    }

    pub fn warnings(mut self, warnings: Vec<String>) -> Self {
        self.warnings = warnings;
        self
    }

    /// 실패했지만 이미 된 일.
    pub fn done(mut self, done: String) -> Self {
        self.done = done;
        self
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn allowed(mut self, allowed: Vec<String>) -> Self {
        self.allowed = allowed;
        self
    }

    pub fn data(mut self, data: Value) -> Self {
        self.data = data;
        self
    }

    pub fn exit(mut self, exit: u8) -> Self {
        self.exit = exit;
        self
    }

    pub fn io(e: &io::Error) -> Self {
        Self::new("io_error", e.to_string())
    }
}

impl Deref for CliError {
    type Target = Failure;

    fn deref(&self) -> &Failure {
        &self.0
    }
}

impl DerefMut for CliError {
    fn deref_mut(&mut self) -> &mut Failure {
        &mut self.0
    }
}

/// 여러 대상을 한 번에 다루는 명령의 결과를 모은다. 된 것은 저장하고, 안 된 것이 있으면 실패로 끝낸다.
#[derive(Default)]
pub struct Batch {
    results: Vec<Value>,
    done: Vec<String>,
    failed: Vec<String>,
    first_code: Option<&'static str>,
}

impl Batch {
    pub fn ok(&mut self, item: &str, text: String) {
        self.results.push(json!({ "item": item, "ok": true }));
        self.done.push(text);
    }

    pub fn fail(&mut self, item: &str, code: &'static str, text: String) {
        self.results.push(json!({ "item": item, "ok": false, "code": code, "message": text }));
        self.failed.push(text);
        self.first_code.get_or_insert(code);
    }

    pub fn changed(&self) -> bool {
        !self.done.is_empty()
    }

    pub fn finish(self) -> CliResult {
        let data = json!({ "results": self.results });
        let done = self.done.join("\n");
        let Some(first) = self.first_code else {
            return Ok(Reply::new(done, data));
        };
        let code = if done.is_empty() { first } else { "partial_failure" };
        Err(CliError::new(code, self.failed.join("\n")).data(data).done(done))
    }
}

/// 결과를 찍고 종료 코드를 돌려준다.
pub fn emit(result: &CliResult, json: bool) -> ExitCode {
    let exit = result.as_ref().map_or_else(|e| e.exit, |_| 0);
    let written = if json { write_json(result) } else { write_text(result) };
    match written {
        // 받는 쪽이 먼저 닫은 것(`| head`)은 실패가 아니다.
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => {
            let _ = writeln!(io::stderr(), "{}: {e}", t!("error_label"));
            ExitCode::FAILURE
        }
        _ => ExitCode::from(exit),
    }
}

fn write_json(result: &CliResult) -> io::Result<()> {
    let body = match result {
        Ok(r) => json!({ "ok": true, "data": r.data, "warnings": r.warnings }),
        Err(e) => {
            let mut error = Map::new();
            error.insert("code".into(), e.code.into());
            error.insert("message".into(), e.message.clone().into());
            if let Some(h) = &e.hint {
                error.insert("hint".into(), h.clone().into());
            }
            if !e.allowed.is_empty() {
                error.insert("allowed".into(), e.allowed.clone().into());
            }
            let mut body = json!({ "ok": false, "error": error, "warnings": e.warnings });
            if !e.data.is_null() {
                body["data"] = e.data.clone();
            }
            body
        }
    };
    let mut out = io::stdout().lock();
    writeln!(out, "{body}")?;
    out.flush()
}

/// 파일·인자에서 온 글에 든 터미널 제어 문자를 가린다. 줄바꿈과 탭은 둔다.
fn printable(s: &str) -> String {
    s.split('\n').map(|l| text::sanitize(l, true)).collect::<Vec<_>>().join("\n")
}

fn write_text(result: &CliResult) -> io::Result<()> {
    let (text, raw, warnings) = match result {
        Ok(r) => (&r.text, r.raw, &r.warnings),
        Err(e) => (&e.done, false, &e.warnings),
    };
    let mut err = io::stderr().lock();
    for w in warnings {
        let _ = writeln!(err, "{}", printable(&t!("warning_label", warning = w)));
    }
    let mut out = io::stdout().lock();
    if !text.is_empty() {
        if raw {
            out.write_all(text.as_bytes())?;
        } else {
            writeln!(out, "{}", printable(text))?;
        }
    }
    out.flush()?;
    if let Err(e) = result {
        let _ = writeln!(err, "{}: {}", t!("error_label"), printable(&e.message));
        if !e.allowed.is_empty() {
            let _ = writeln!(err, "  {}: {}", t!("allowed_label"), printable(&e.allowed.join(", ")));
        }
        if let Some(h) = &e.hint {
            let _ = writeln!(err, "  {}", printable(h));
        }
    }
    Ok(())
}

/// 명령줄을 해석하지 못했거나 `--help`·`--version` 일 때.
pub fn emit_usage(e: &clap::Error, json: bool) -> ExitCode {
    let exit = u8::try_from(e.exit_code()).unwrap_or(2);
    if !json || exit == 0 {
        let _ = e.print();
        return ExitCode::from(exit);
    }
    let text = e.render().to_string();
    // 하위 명령이 빠지면 clap 은 오류 문장 대신 도움말 전체를 준다.
    let message = if e.kind() == clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand {
        t!("usage_missing_command").to_string()
    } else {
        text.split("\n\nUsage:").next().unwrap_or(&text).trim().to_string()
    };
    let message = message.strip_prefix("error: ").unwrap_or(&message);
    emit(&Err(CliError::new("usage", message).exit(exit)), true)
}
