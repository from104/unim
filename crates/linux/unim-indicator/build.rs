fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // 배포 빌드의 실행 파일이 공유 라이브러리를 찾는 자리.
    if std::env::var_os("CARGO_FEATURE_SHARED").is_some() {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN/../lib/unim");
    }
}
