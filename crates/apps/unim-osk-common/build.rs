// 번역 파일만 고쳐도 다시 빌드되게 한다. 이 크레이트가 다시 빌드되면 같은 파일을 읽는 두 창도 따라온다.
fn main() {
    println!("cargo:rerun-if-changed=locales");
}
