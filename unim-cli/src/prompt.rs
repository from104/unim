//! 되돌릴 수 없는 일을 하기 전의 확인.

use crate::output::CliError;
use crate::text;
use dialoguer::{Confirm, theme::ColorfulTheme};
use rust_i18n::t;
use std::io::{IsTerminal, stdin};

/// 물어볼 수 있는 자리인지와 출력 형식.
#[derive(Clone, Copy, Debug)]
pub struct Prompt {
    pub json: bool,
    interactive: bool,
}

impl Prompt {
    pub fn new(json: bool) -> Self {
        Self { json, interactive: !json && stdin().is_terminal() }
    }

    /// 사람이 직접 보고 있는 터미널인가.
    pub fn interactive(self) -> bool {
        self.interactive
    }

    /// `yes` 면 묻지 않는다. 물어볼 수 없으면 아무것도 하지 않고 `confirmation_required` 로 끝낸다.
    /// `details` 는 질문 앞에 보일 줄이다.
    pub fn confirm(self, yes: bool, question: &str, details: &[String]) -> Result<(), CliError> {
        if yes {
            return Ok(());
        }
        if !self.interactive {
            return Err(CliError::new("confirmation_required", question).hint(t!("confirm_needs_yes")));
        }
        for d in details {
            eprintln!("  - {}", text::sanitize(d, false));
        }
        let agreed = Confirm::with_theme(&ColorfulTheme::default())
            .with_prompt(question)
            .default(false)
            .interact()
            .unwrap_or(false);
        if agreed { Ok(()) } else { Err(CliError::new("cancelled", t!("cancelled"))) }
    }
}
