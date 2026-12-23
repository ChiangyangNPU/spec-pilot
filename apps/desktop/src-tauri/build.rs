//! 桌面构建入口。由 Cargo 在编译 Tauri 应用之前调用。

/// 从桌面配置生成所需资源和平台元数据，配置非法时让构建直接失败。
fn main() {
    tauri_build::build();
}
