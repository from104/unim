// 공유 헬퍼: build-support/version_rc.rs 의 embed_version_rc() (VERSIONINFO
// 임베드, 버전은 CARGO_PKG_VERSION 자동 추종 — 하드코딩 금지). unim-tsf/build.rs
// 와 동일 패턴.
#[cfg(windows)]
include!("../../dev/build-support/version_rc.rs");

include!("tr_context.rs");

/// translations/<lang>/LC_MESSAGES/unim-settings.po 를 문맥(msgctxt)을 붙인 사본으로
/// `OUT_DIR` 에 만들고 그 폴더 경로를 돌려준다. 이유는 `tr_context.rs` 머리 주석 참고.
fn contextualized_translations() -> std::path::PathBuf {
    let slint_src: String = TR_SOURCES
        .iter()
        .map(|f| std::fs::read_to_string(format!("ui/{f}")).unwrap_or_else(|e| panic!("read ui/{f}: {e}")))
        .collect();
    let contexts = collect_tr_contexts(&slint_src);
    let out_root = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("translations");
    println!("cargo:rerun-if-changed=translations");
    println!("cargo:rerun-if-changed=tr_context.rs");
    for lang in std::fs::read_dir("translations").expect("read translations/") {
        let lang = lang.unwrap().file_name();
        let src = std::path::Path::new("translations")
            .join(&lang)
            .join("LC_MESSAGES")
            .join("unim-settings.po");
        let Ok(po) = std::fs::read_to_string(&src) else { continue };
        println!("cargo:rerun-if-changed={}", src.display());
        let dir = out_root.join(&lang).join("LC_MESSAGES");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("unim-settings.po"), contextualize_po(&po, &contexts)).unwrap();
    }
    out_root
}

fn main() {
    // ko/en 번들 번역: translations/<lang>/LC_MESSAGES/unim-settings.po 를
    // 컴파일 타임에 바이너리에 포함한다. 소스 msgid 는 한국어이므로 index 0(원문)
    // = 한국어이고, en 폴더의 .po 가 영어 번역을 제공한다. 런타임 선택은
    // main.rs 의 select_bundled_translation 이 OS UI 언어에 따라 수행한다.
    // .po 를 그대로 넘기면 문맥이 맞지 않아 번역이 하나도 들어가지 않는다 —
    // 문맥을 붙인 사본을 넘긴다.
    let config = slint_build::CompilerConfiguration::new()
        .with_bundled_translations(contextualized_translations());
    slint_build::compile_with_config("ui/settings.slint", config)
        .expect("slint compile failed");

    // 도움말 HTML 설치 경로(Linux). Makefile 의 PREFIX 가 가변(deb/rpm=/usr, 소스
    // 빌드=/usr/local)이라 컴파일 타임에 실제 $(DATADIR) 를 주입받는다. 미설정이면
    // option_env! 가 None 이 되고 런타임 후보 순회(/usr → /usr/local → 개발 폴백)가
    // 대신 처리한다 — 즉 이 주입은 "정답을 앞에 세우는" 최적화지 필수 조건이 아니다.
    println!("cargo:rerun-if-env-changed=UNIM_DATADIR");
    if let Ok(datadir) = std::env::var("UNIM_DATADIR") {
        println!("cargo:rustc-env=UNIM_DATADIR={datadir}");
    }

    // Slint(winit/렌더러) 초기화가 Windows 기본 1MB 메인 스레드 스택을 초과해
    // "main has overflowed its stack"으로 죽는 알려진 이슈가 있다(특히 디버그 빌드).
    // MSVC 링커에 16MB 스택을 요청한다.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:16777216");
    }

    // 배포용 실행 파일은 공유 라이브러리를 여기서 찾는다(`unim-gui-launch`).
    if std::env::var_os("CARGO_FEATURE_SHARED_GUI").is_some()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux")
    {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN/../lib/unim-gui");
    }

    // Windows 셸 아이콘(작업표시줄·탐색기·바로가기)은 exe 의 아이콘 리소스에서 온다.
    // Slint 의 `Window { icon: ... }` 은 창 좌상단만 바꾸므로 이것 없이는 기본 아이콘이
    // 뜬다. unim-tsf 가 언어바 아이콘에 쓰는 것과 같은 방식이다.
    //
    // VERSIONINFO 도 같은 자리에서 함께 임베드한다(Windows Defender 오탐,
    // 2026-09-03 — 배포 위생 대응. build-support/version_rc.rs 참고).
    #[cfg(windows)]
    {
        embed_version_rc(
            Some("../../../packaging/windows/assets/unim-settings.ico"),
            "UNIM Korean IME - Settings",
            "unim-settings.exe",
            "VFT_APP",
        );
    }
}
