//! 한글을 그릴 글꼴 찾기.

/// 영문·기호를 그릴 글꼴 패밀리. 맑은 고딕은 역빗금을 원화 기호로 그리므로 Windows 에서는 따로 쓴다.
#[must_use]
pub fn latin_font_family(korean: &str) -> String {
    if cfg!(windows) { "Segoe UI".to_string() } else { korean.to_string() }
}

/// 한글을 그릴 기본 글꼴 패밀리. 찾지 못하면 빈 문자열 → 시스템 기본.
///
/// Linux 는 fontconfig(`fc-match :lang=ko`)가 고른 첫 패밀리를 쓴다. 명시하지 않으면 Skia 의
/// 부재 글꼴 대체가 fontconfig 와 달라 한글이 □로 나올 수 있다(unim-settings 와 같은 방식).
/// Windows 는 모든 판에 들어 있는 맑은 고딕을 쓴다.
#[must_use]
pub fn korean_font_family() -> String {
    #[cfg(windows)]
    {
        "Malgun Gothic".to_string()
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new("fc-match")
            .args(["-f", "%{family}", ":lang=ko"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8_lossy(&o.stdout).split(',').next().map(|f| f.trim().to_string()))
            .filter(|f| !f.is_empty())
            .unwrap_or_default()
    }
}
