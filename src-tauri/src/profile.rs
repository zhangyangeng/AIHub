//! 运行身份：安装版还是开发构建。
//!
//! 两者共用 exe 名和用户目录，靠这里区分单实例锁、配置目录、默认唤出键和
//! 开机自启。判定在编译期完成，不读运行时环境变量。

/// 当前是不是开发构建。
pub fn is_dev() -> bool {
    tauri::is_dev()
}

/// 配置目录名，`%APPDATA%` 下面那一层。
pub fn config_dir_name() -> &'static str {
    if is_dev() {
        "Aihub-dev"
    } else {
        "Aihub"
    }
}

/// 开发构建的默认唤出键。
///
/// 系统级快捷键同一组合只能挂一个进程，与安装版的 `Alt+Space` 错开才能同时运行。
pub const DEV_ACCELERATOR: &str = "Ctrl+Alt+Space";
