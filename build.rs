#[cfg(target_os = "windows")]
use std::path::PathBuf;

#[cfg(target_os = "windows")]
const ICON_PATH: &str = "assets/app-icon/app-icon.ico";

/// 与 `src/version.rs` 的 `APP_TITLE` 保持一致：默认非 AI 版叫「公文助手」，
/// AI 版叫「公文助手 AI 版」。Cargo.toml 的 metadata 只能写一个值，所以这里按
/// 特性覆盖版本资源；Windows 的资源管理器、任务管理器与文件属性都读它。
#[cfg(target_os = "windows")]
const APP_TITLE: &str = if cfg!(feature = "ai-workbench") {
    "公文助手 AI 版"
} else {
    "公文助手"
};

#[cfg(feature = "ai-workbench")]
#[path = "scripts/build_skill_assets.rs"]
mod skill_assets;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src");
    #[cfg(feature = "ai-workbench")]
    skill_assets::generate();

    #[cfg(target_os = "windows")]
    {
        println!("cargo:rerun-if-changed={ICON_PATH}");
        let icon = manifest_dir().join(ICON_PATH);
        winresource::WindowsResource::new()
            .set_icon(icon.to_str().expect("application icon path must be UTF-8"))
            .set("ProductName", APP_TITLE)
            .set("FileDescription", APP_TITLE)
            .compile()
            .expect("failed to embed Windows application icon");
    }
}

#[cfg(target_os = "windows")]
fn manifest_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set"))
}
