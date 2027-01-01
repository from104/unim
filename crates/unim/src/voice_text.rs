//! 음성 입력(받아쓴 글) 삽입 규칙 — 플랫폼 공통 순수 함수.
//!
//! Linux 데몬(`unim-dbus`)과 Windows TSF(`unim-tsf`)가 같은 규칙을 쓴다.

/// 받아쓴 글(음성) 앞 띄어쓰기 — 앞 글자가 글자·숫자·닫는 부호처럼 붙어 있는 것이면 공백 하나를 붙인다.
///
/// 받아쓰기 모델이 문장 끝에 띄어쓰기·마침표를 안 남기면, 음성 입력을 끄고 다시 켰을 때(또는 친 글 뒤에 말했을 때)
/// 새 글이 앞 글에 붙어 버린다. 커서 앞 글자를 모르면(앱이 surrounding 을 안 주거나 낡음) 건드리지 않는다.
/// 음성 외 입력원은 그대로.
#[must_use]
pub fn voice_leading_space(source: &str, text: &str, before: Option<char>) -> String {
    let starts_ok = text.chars().next().is_some_and(|c| {
        !c.is_whitespace()
            && !matches!(
                c,
                '.' | ','
                    | '!'
                    | '?'
                    | ';'
                    | ':'
                    | ')'
                    | ']'
                    | '}'
                    | '…'
                    | '。'
                    | '、'
                    | '」'
                    | '』'
                    | '”'
                    | '’'
            )
    });
    let before_needs = before.is_some_and(|c| {
        !c.is_whitespace()
            && !matches!(
                c,
                '(' | '[' | '{' | '"' | '\'' | '“' | '‘' | '「' | '『' | '/' | '-'
            )
    });
    if source == "voice" && starts_ok && before_needs {
        format!(" {text}")
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::voice_leading_space as f;

    #[test]
    fn adds_space_after_glued_text() {
        assert_eq!(f("voice", "반갑습니다", Some('요')), " 반갑습니다");
        assert_eq!(f("voice", "next", Some('5')), " next");
        assert_eq!(f("voice", "다음", Some('.')), " 다음");
    }

    #[test]
    fn no_space_when_not_needed() {
        assert_eq!(
            f("voice", "안녕", None),
            "안녕",
            "커서 앞을 모르거나 칸 맨 앞"
        );
        assert_eq!(f("voice", "안녕", Some(' ')), "안녕");
        assert_eq!(f("voice", "안녕", Some('\n')), "안녕");
        assert_eq!(f("voice", "안녕", Some('(')), "안녕");
        assert_eq!(
            f("voice", " 안녕", Some('요')),
            " 안녕",
            "이미 공백으로 시작"
        );
        assert_eq!(
            f("voice", ", 그리고", Some('요')),
            ", 그리고",
            "닫는·이어 쓰는 부호로 시작"
        );
        assert_eq!(
            f("cli", "안녕", Some('요')),
            "안녕",
            "음성 외 입력원은 그대로"
        );
    }
}
