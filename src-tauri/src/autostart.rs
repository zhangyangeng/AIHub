//! 开机自启。
//!
//! 只做两件事：告诉系统「登录时按这条命令行把我拉起来」，以及随时能撤回。
//! 两端各用系统原生的那一套，没有引入插件：
//!
//! - **Windows**：`HKCU\...\CurrentVersion\Run` 下一个字符串值。
//!   值里的 exe 路径**必须带引号**。路径含空格时（`C:\Users\Zhang San\...`）
//!   不带的后果不是「不启动」，而是开机弹「选择打开方式」——
//!   窗口没有、报错没有，用户只会以为这东西坏了。
//! - **macOS**：`~/Library/LaunchAgents/<label>.plist`，靠 `RunAtLoad` 让
//!   launchd 在登录时拉起。`ProgramArguments` 第一项必须是
//!   `.app/Contents/MacOS/` 里那个可执行文件；写 `.app` 路径起不来。
//!
//! 被系统拉起的那一份会带 [`AUTOSTART_FLAG`]，`lib.rs` 靠它决定
//! 「窗口先不显示」。不能用「托盘在不在」这类状态去猜：手动启动和开机启动
//! 必须是两副面孔。

#[cfg(windows)]
use std::path::Path;

/// 自启那一份进程带上的参数。
pub const AUTOSTART_FLAG: &str = "--autostart";

/// 本次进程是不是被系统启动项拉起来的。
pub fn launched_by_autostart() -> bool {
    std::env::args().skip(1).any(|arg| arg == AUTOSTART_FLAG)
}

/// 打开自启。
///
/// 失败必须把原因带出去：组策略、安全软件、权限都可能拦下写入，
/// 静默失败会让用户以为开关生效了，装完系统重启才发现没起来。
pub fn enable() -> Result<(), String> {
    platform::enable()
}

/// 关掉自启。
pub fn disable() -> Result<(), String> {
    platform::disable()
}

/// 启动时校正一次：配置说「开着」，系统里就该有一条指向当前 exe 的启动项。
///
/// 三种会漂移的情况都在这里收口：
///   - 应用装到了新目录 / 挪过位置，旧值指向一个已经不存在的 exe；
///   - 用户手动清过启动项，但配置还记着「开」；
///   - 配置已经关了，系统里却还留着（上次删失败、从旧版本升上来）。
///
/// 只在**路径不对**时才重写，不碰任务管理器的启用/禁用标记——
/// 用户在系统里手动禁用的启动项，不能因为每次开机跑一遍自启就被偷偷解禁。
pub fn reconcile(enabled: bool) {
    platform::reconcile(enabled);
}

/// 拼出要写进系统的完整命令行。
///
/// Windows 的 Run 值是一整条命令行，路径带空格就必须有引号；macOS 的
/// `ProgramArguments` 是数组，不走这里。抽成纯函数是为了能测——
/// 这个引号丢了在开发机上永远看不出来（developer 的用户名一般没空格）。
#[cfg(windows)]
fn command_line(exe: &Path, args: &[&str]) -> String {
    let mut line = format!("\"{}\"", exe.display());
    for arg in args {
        line.push(' ');
        line.push_str(arg);
    }
    line
}

/// 当前 exe 的绝对路径。拿不到就没法开户自启，调用方按「没配」处理。
#[cfg(any(windows, target_os = "macos"))]
fn current_exe() -> Option<String> {
    std::env::current_exe()
        .ok()
        // canonicalize 在 Windows 上会加 `\\?\` 前缀，资源管理器用 ShellExecute
        // 读 Run 值时不认这个前缀（开机静默失败、一点提示都没有），所以不能 canonicalize。
        .map(|path| path.display().to_string())
}

/// 程序是不是跑在挂载卷上——典型场景是从 dmg 里直接双击，没拖进「应用程序」。
///
/// 那种路径是 `/Volumes/Aihub/Aihub.app/Contents/MacOS/aihub`，卷一卸载就没了，
/// 写进 LaunchAgent 的是一条重启后必然失效的命令行：登录时 launchd 静默失败，
/// 没有报错、没有窗口，用户只会以为功能坏了。
#[cfg(any(target_os = "macos", test))]
fn on_external_volume(exe: &str) -> bool {
    exe.starts_with("/Volumes/")
}

#[cfg(windows)]
mod platform {
    use super::{command_line, current_exe, AUTOSTART_FLAG};
    use std::path::Path;
    use windows_registry::Type;

    const RUN_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
    /// 任务管理器「启动」页的启用/禁用状态就存这儿。删 Run 值不会连带清它。
    const APPROVED_KEY: &str =
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    /// 注册表值名。任务管理器里显示的就是它，卸载钩子也按这个名字清。
    pub const VALUE_NAME: &str = "Aihub";
    /// 任务管理器里「已启用」对应的 12 个字节。
    const APPROVED_ENABLED: [u8; 12] = [0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

    /// 系统里现在那条启动项（完整命令行）。没有就是 None。
    fn current_command() -> Option<String> {
        windows_registry::CURRENT_USER
            .open(RUN_KEY)
            .and_then(|key| key.get_string(VALUE_NAME))
            .ok()
    }

    /// 任务管理器里是不是被手动禁用了。
    ///
    /// StartupApproved 的第一字节是状态位：偶数=启用，奇数=禁用。
    /// 值不存在时 Windows 默认按启用处理——那正是我们刚写进去的状态。
    fn task_manager_disabled() -> bool {
        windows_registry::CURRENT_USER
            .open(APPROVED_KEY)
            .and_then(|key| key.get_value(VALUE_NAME))
            .map(|value| {
                let bytes: &[u8] = &value;
                bytes.first().map(|state| state & 1 == 1).unwrap_or(false)
            })
            .unwrap_or(false)
    }

    pub fn enable() -> Result<(), String> {
        let exe = current_exe().ok_or_else(|| "拿不到程序路径，无法设置开机自启".to_string())?;
        let command = command_line(Path::new(&exe), &[AUTOSTART_FLAG]);
        write_command(&command)?;
        // 是用户主动打开这个开关的，顺手把任务管理器的「已禁用」擦掉，
        // 否则开关看着是开的、开机却什么都不发生。
        mark_enabled();
        Ok(())
    }

    /// 只改 Run 值，不动启用状态。启动时校正路径走这条。
    fn write_command(command: &str) -> Result<(), String> {
        windows_registry::CURRENT_USER
            .create(RUN_KEY)
            .and_then(|key| key.set_string(VALUE_NAME, command))
            .map_err(|err| format!("写入启动项失败：{err}"))
    }

    fn mark_enabled() {
        if let Ok(key) = windows_registry::CURRENT_USER.options().write().open(APPROVED_KEY) {
            let _ = key.set_bytes(VALUE_NAME, Type::Bytes, &APPROVED_ENABLED);
        }
    }

    pub fn disable() -> Result<(), String> {
        let mut failed: Option<String> = None;
        if let Ok(key) = windows_registry::CURRENT_USER.options().write().open(RUN_KEY) {
            if let Err(err) = key.remove_value(VALUE_NAME) {
                failed = Some(format!("删除启动项失败：{err}"));
            }
        }
        // 启用状态一起清掉。留着它会让「关掉再打开」之间的状态对不上。
        if let Ok(key) = windows_registry::CURRENT_USER.options().write().open(APPROVED_KEY) {
            let _ = key.remove_value(VALUE_NAME);
        }
        match failed {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    pub fn reconcile(enabled: bool) {
        if !enabled {
            let _ = disable();
            return;
        }
        let Some(exe) = current_exe() else { return };
        let desired = command_line(Path::new(&exe), &[AUTOSTART_FLAG]);

        match current_command() {
            // 路径没变：一个字都别动。改写 Run 值本身没问题，但顺手 mark_enabled
            // 就会把用户手动禁用的启动项解禁，那是两回事。
            Some(current) if current == desired => {}
            Some(_) => {
                if !task_manager_disabled() {
                    let _ = write_command(&desired);
                }
            }
            // 值没了（手动删、卸载残留清理过）：配置说开着，就补回来。
            None => {
                if !task_manager_disabled() {
                    let _ = write_command(&desired);
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{current_exe, on_external_volume, AUTOSTART_FLAG};
    use std::fs;
    use std::path::PathBuf;

    /// 和 `tauri.conf.json` 的 identifier 保持一致。
    /// LaunchAgent 按文件名认领，用 bundle id 不会和别的同名应用打架。
    const LABEL: &str = "io.github.wrysmile.aihub";

    fn plist_path() -> Option<PathBuf> {
        Some(
            dirs::home_dir()?
                .join("Library")
                .join("LaunchAgents")
                .join(format!("{LABEL}.plist")),
        )
    }

    /// plist 里的可执行文件路径。用来判断装完更新 / 挪过 `.app` 之后要不要重写。
    fn registered_exe() -> Option<String> {
        let text = fs::read_to_string(plist_path()?).ok()?;
        let after_key = text.split("<key>ProgramArguments</key>").nth(1)?;
        let start = after_key.find("<string>")? + "<string>".len();
        let end = after_key[start..].find("</string>")? + start;
        Some(unescape(&after_key[start..end]))
    }

    pub fn enable() -> Result<(), String> {
        let exe = current_exe().ok_or_else(|| "拿不到程序路径，无法设置开机自启".to_string())?;
        if on_external_volume(&exe) {
            return Err("请先把 Aihub 拖到「应用程序」文件夹，再从那里开启开机自启".to_string());
        }
        let path = plist_path().ok_or_else(|| "找不到用户目录，无法写入启动项".to_string())?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|err| format!("创建 LaunchAgents 目录失败：{err}"))?;
        }
        let body = super::launch_agent_plist(LABEL, &exe, &[AUTOSTART_FLAG]);
        fs::write(&path, body).map_err(|err| format!("写入启动项失败：{err}"))
        // 这里**不要**顺手 bootstrap 一下「让它立刻生效」：bootstrap 会按
        // RunAtLoad 当场再拉起一份进程，等于用户每次点开关都多开一个实例。
        // 写文件已经够了——下次登录 launchd 扫目录时自然认得。
    }

    pub fn disable() -> Result<(), String> {
        let Some(path) = plist_path() else { return Ok(()) };
        // 删文件只影响**下一次登录**。当前会话里已经加载的 job 还挂在 launchd 上，
        // `launchctl print` 照样查得到——「开关关了、系统里还有」。只有一个 plist
        // 在的时候才需要卸，没加载过时 bootout 必然报错，属于正常路径。
        if path.exists() {
            unload();
        }
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            // 本来就没有：和「已经关掉了」是同一个结果，不算失败。
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(format!("删除启动项失败：{err}")),
        }
    }

    pub fn reconcile(enabled: bool) {
        if !enabled {
            let _ = disable();
            return;
        }
        let Some(exe) = current_exe() else { return };
        if on_external_volume(&exe) {
            // 从 dmg 里跑起来的那一份：写进 plist 的是重启后就不存在的路径，
            // 而且比对时「注册的路径」和「当前路径」永远相等，自愈不了。
            // 直接清掉，别让它在下次登录时静默失败。
            let _ = disable();
            return;
        }
        if registered_exe().as_deref() != Some(exe.as_str()) {
            let _ = enable();
        }
    }

    /// 让 launchd 当场放掉这个 agent。
    ///
    /// 失败一律忽略：没加载过、或者已经被系统收走时，bootout 本来就会报
    /// "Could not find service"，那不是我们的错误。
    fn unload() {
        let Some(uid) = user_id() else { return };
        let target = format!("gui/{uid}/{LABEL}");
        let _ = std::process::Command::new("launchctl")
            .args(["bootout", target.as_str()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }

    /// 当前用户的 uid。launchd 的 domain 是 `gui/<uid>`，没有别的替代写法。
    fn user_id() -> Option<String> {
        let out = std::process::Command::new("id").arg("-u").output().ok()?;
        let uid = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if uid.is_empty() { None } else { Some(uid) }
    }

    fn unescape(value: &str) -> String {
        value
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&amp;", "&")
    }
}

/// 其它平台（Linux / BSD）：没有统一的登录自启机制，各桌面环境自己一套
/// （XDG autostart、systemd user unit、DE 私有配置）。这个应用只发 Windows
/// 和 macOS 两版，所以这里明确返回「不支持」，而不是装作成功——
/// 摆一个点了没反应的开关，比直接说不行更糟。
///
/// CI 在 ubuntu 上跑 `cargo test`，少了这个分支整个 crate 都编译不过。
#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    pub fn enable() -> Result<(), String> {
        Err("当前平台暂不支持开机自启".to_string())
    }

    pub fn disable() -> Result<(), String> {
        // 本来就没有启动项，删掉它和「已经关掉」是同一个结果。
        Ok(())
    }

    pub fn reconcile(_enabled: bool) {}
}

/// LaunchAgent 的 plist 正文。
///
/// `ProgramArguments` 放的是可执行文件本体，不是 `.app`：写 `.app` 的话
/// launchd 会把它当成一个目录去执行，登录时无声无息地什么也不发生。
#[cfg(any(target_os = "macos", test))]
fn launch_agent_plist(label: &str, exe: &str, args: &[&str]) -> String {
    let mut arguments = format!("    <string>{}</string>\n", xml_escape(exe));
    for arg in args {
        arguments.push_str(&format!("    <string>{}</string>\n", xml_escape(arg)));
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{}</string>
  <key>ProgramArguments</key>
  <array>
{}</array>
  <key>RunAtLoad</key>
  <true/>
</dict>
</plist>
"#,
        xml_escape(label),
        arguments
    )
}

/// plist 是 XML。路径里出现 `&` 或 `<` 时（用户名、目录名都可能）不转义就整份坏掉，
/// launchd 会直接忽略这个文件。
#[cfg(any(target_os = "macos", test))]
fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows 那条 Run 值必须带引号：`C:\Users\Zhang San\...` 不带引号，
    /// 开机时 ShellExecute 会把它切成 `C:\Users\Zhang` + 一堆参数，
    /// 结果是弹「选择打开方式」而不是启动应用。
    #[cfg(windows)]
    #[test]
    fn windows_command_line_quotes_the_exe_path() {
        let line = command_line(Path::new(r"C:\Users\Zhang San\AppData\Local\Aihub\aihub.exe"), &["--autostart"]);
        assert_eq!(
            line,
            r#""C:\Users\Zhang San\AppData\Local\Aihub\aihub.exe" --autostart"#
        );
    }

    #[test]
    fn autostart_flag_is_not_swallowed_by_a_prefix() {
        let flag_as_arg = ["--autostart"];
        assert_eq!(flag_as_arg[0], AUTOSTART_FLAG);
        // 参数里出现别的、前缀相同的值不能算数（这里只是把语义钉住）
        assert_ne!("--autostart-debug", AUTOSTART_FLAG);
    }

    /// LaunchAgent 的 ProgramArguments 第一项是可执行文件，不是 .app。
    #[test]
    fn launch_agent_points_at_the_binary() {
        let body = launch_agent_plist(
            "io.github.wrysmile.aihub",
            "/Applications/Aihub.app/Contents/MacOS/aihub",
            &["--autostart"],
        );
        let args_at = body.find("<key>ProgramArguments</key>").expect("要有 ProgramArguments");
        let first_string_at = body[args_at..].find("<string>").expect("要有第一个参数") + args_at;
        assert!(
            body[first_string_at..].starts_with("<string>/Applications/Aihub.app/Contents/MacOS/aihub</string>"),
            "第一项必须是二进制路径，写 .app 登录时起不来"
        );
        assert!(body.contains("<key>RunAtLoad</key>\n  <true/>"), "没有 RunAtLoad 就不会开机拉起");
        assert!(!body.contains("<key>KeepAlive</key>"), "KeepAlive 会在退出后反复拉起，不能加");
    }

    #[test]
    fn plist_escapes_xml_specials_in_paths() {
        let body = launch_agent_plist("label", "/Users/A&B/My<App>/aihub", &[]);
        assert!(body.contains("/Users/A&amp;B/My&lt;App&gt;/aihub"), "路径里的 & < > 必须转义");
        assert!(!body.contains("A&B"), "原始字符不能漏进去");
    }

    /// dmg 里直接双击运行的那份不能写进启动项：卷一卸载，路径就是个幽灵。
    #[test]
    fn dmg_volume_paths_are_not_registrable() {
        assert!(on_external_volume("/Volumes/Aihub/Aihub.app/Contents/MacOS/aihub"));
        assert!(!on_external_volume("/Applications/Aihub.app/Contents/MacOS/aihub"));
        assert!(!on_external_volume("/Users/wry/Applications/Aihub.app/Contents/MacOS/aihub"));
    }
}
