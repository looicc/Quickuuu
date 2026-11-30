fn main() {
    println!("cargo:rerun-if-changed=../dist");
    println!("cargo:rerun-if-changed=tauri.conf.json");
    println!("cargo:rerun-if-changed=build.rs");

    // 版本号彩蛋第一段展示的「编译期固定 Unix 秒」：编译时写死进二进制，
    // 运行期不再取系统时间，保证同一次构建里每次显示的内容完全一致，重新编译才会刷新。
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    println!("cargo:rustc-env=QUICKUUU_BUILD_TS={secs}");

    tauri_build::build()
}
