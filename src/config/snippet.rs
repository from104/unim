//! 상용구 설정

use serde::{Deserialize, Serialize};

fn default_snippet_enabled() -> bool {
    true
}

fn default_snippet_trigger() -> String {
    crate::snippet::DEFAULT_TRIGGER.to_string()
}

fn default_snippet_register_keys() -> Vec<String> {
    // Ctrl+Alt+S 를 쓰지 않는 이유: Windows 11 메모장 '모두 저장'이 TSF 보다 먼저 가져가고,
    // Ctrl+Alt 는 Windows 에서 AltGr 과 같아 유럽 자판의 글자 입력과 겹친다. ATF 토글(Shift+F8)과
    // 같은 F8 에 두어 UNIM 단축키를 한곳에 모은다. 주요 편집기·브라우저에 기본 배정이 없다.
    vec!["Ctrl+Shift+F8".to_string()]
}

fn default_snippet_undo_keys() -> Vec<String> {
    vec!["Shift+Backspace".to_string()]
}

/// 상용구 설정. 목록 자체는 `snippets.toml`(`crate::snippet`)에 있다.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SnippetConfig {
    /// 상용구 켜기(기본 true). 꺼지면 확장·되돌리기·등록 단축키가 모두 앱으로 간다.
    #[serde(default = "default_snippet_enabled")]
    pub enabled: bool,
    /// 약어 뒤에 쳐서 확장하는 접미 문자열(기본 `..`). 규칙은 `snippet::validate_trigger`,
    /// 어긋나면 기본값으로 읽는다.
    #[serde(default = "default_snippet_trigger")]
    pub trigger: String,
    /// 상용구를 쓰지 않을 앱(app id·실행 파일명, 대소문자 무시 정확 일치). 기본 빈 목록.
    #[serde(default)]
    pub exclude_apps: Vec<String>,
    /// 등록 창 단축키(기본 `Ctrl+Shift+F8`). 문법은 `auto_typefix.toggle_enabled_keys` 와 같다.
    #[serde(default = "default_snippet_register_keys")]
    pub register_keys: Vec<String>,
    /// 확장 직후 되돌리기 단축키(기본 `Shift+Backspace`). 같은 문법.
    #[serde(default = "default_snippet_undo_keys")]
    pub undo_keys: Vec<String>,
}

impl Default for SnippetConfig {
    fn default() -> Self {
        Self {
            enabled: default_snippet_enabled(),
            trigger: default_snippet_trigger(),
            exclude_apps: Vec::new(),
            register_keys: default_snippet_register_keys(),
            undo_keys: default_snippet_undo_keys(),
        }
    }
}

impl SnippetConfig {
    /// 앱이 제외 목록에 있는가(대소문자 무시 정확 일치). 빈 app id 는 제외하지 않는다.
    #[must_use]
    pub fn is_app_excluded(&self, app_id: &str) -> bool {
        !app_id.is_empty() && self.exclude_apps.iter().any(|a| a.eq_ignore_ascii_case(app_id))
    }
}
