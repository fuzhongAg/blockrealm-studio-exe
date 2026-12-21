// 桌面端入口：仅负责启动 Tauri 运行时，全部业务逻辑在 lib.rs 中便于后续接入移动端复用。
// 发布构建时不要在 Windows 上弹出额外的控制台窗口。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    blockrealm_studio_lib::run()
}
