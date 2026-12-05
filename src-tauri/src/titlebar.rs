//! 把系统标题栏染成和标签栏同色（Windows 11 22H2 起）。
//!
//! ## 为什么要染
//!
//! 窗口装饰是系统的（见 lib.rs 建窗口那段：没有 `decorations: false`），那条
//! 32px 的系统标题栏走 Win11 自己的配色，深色下是中性灰（约 `#202020`）。
//! 而外壳标签栏是 `#1b1e26`（偏蓝紫）、浅色下是 `#eaecf0`。两者色相不同，
//! 中间还有一道系统画的 1px 边框 —— 视觉上就是两条平行的杠，44px 的标签栏
//! 看着像被顶头压了一层，这才是「顶部显得旧」的真正来源。
//!
//! DWM 从 Win11 22H2 起开放了三个属性：标题栏底色、标题文字色、窗口边框色。
//! 把这三个一起改成标签栏的值，系统标题栏就跟标签栏并成一块了 —— 而按钮、
//! 拖拽、贴边吸附、双击最大化、Snap 布局**全都还是系统在管**，布局代码一行不用动。
//!
//! ## 为什么不自己画
//!
//! 自绘标题栏要额外接管：最大化按钮的 Snap 布局悬停（得伪造 HTMAXBUTTON 的
//! Win32 子窗口）、窗口阴影与圆角、双击最大化、高对比度模式下的按钮配色；
//! 更要命的是本应用的标签栏**可以收起**（`Config::content_top()` 会变成 0），
//! 一旦自绘，收起标签栏之后窗口既没有按钮也没有拖拽区 —— 只能留一条浮层压在
//! 站点页面上，而那正是 macos.rs 里骂过的「看着在、点不到的死区」。
//! 染色这条路把「系统该管的事」留在系统那边，代价只有几十行 DWM 调用。
//!
//! ## 降级
//!
//! Windows 10、以及 Win11 21H2 不认这三个属性，`DwmSetWindowAttribute` 直接
//! 返回 `E_INVALIDARG`。这里**不做系统版本判断**：判断要靠 RtlGetVersion，
//! 多一份会过期的代码，而「试一下、失败就算了」本身没有副作用。失败时标题栏
//! 还是系统配色，靠 lib.rs 建窗时的 `.theme()` 走沉浸式深色标题栏那条老路 ——
//! 能看，只是不完全同色。
//!
//! 颜色不在这里发散：下面两组常量抄的是 `src-ui/src/styles/variables.scss` 的
//! `--bar-bg` / `--fg-dim` / `--bar-border`。改前端配色时这里要跟着改，
//! 两边对不上就会重新出现「两条杠」。

#[cfg(windows)]
pub fn tint(window: &tauri::Window, theme: &str) -> bool {
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR,
    };

    let Some(hwnd) = hwnd_of(window) else {
        return false;
    };

    // theme 是配置里的原值："dark" / "light" / "system"。
    // system 时要问系统当前是深还是浅——DWM 要的是一个具体的颜色值，
    // 不像 tao 的 set_theme(None) 那样能「交给系统」。
    let dark = match theme {
        "dark" => true,
        "light" => false,
        _ => system_prefers_dark(),
    };
    let palette = if dark { DARK } else { LIGHT };

    let mut applied = true;
    for (attr, value) in [
        (DWMWA_CAPTION_COLOR, palette.caption),
        (DWMWA_TEXT_COLOR, palette.text),
    ] {
        let ptr = (&value as *const u32).cast::<core::ffi::c_void>();
        // SAFETY: hwnd 是本进程的顶层窗口，value 是栈上的 u32，生命周期覆盖这次调用。
        let ok = unsafe { DwmSetWindowAttribute(hwnd, attr, ptr, 4).is_ok() };
        applied &= ok;
    }

    // 边框单独设、且不计入返回值：Win11 21H2 认标题栏色但不认边框色是有可能的，
    // 为了边框把整次调用判负，反而会让日志谎报「染色没生效」。
    let border = palette.border;
    let ptr = (&border as *const u32).cast::<core::ffi::c_void>();
    // SAFETY: 同上。
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, ptr, 4);
    }

    applied
}

/// 跟着系统主题走时才用得上：用户在 Windows 设置里换了深浅色，标题栏要重染。
/// 它由 lib.rs 的 `WindowEvent::ThemeChanged` 触发，见那里的注释。
#[cfg(windows)]
pub fn follow_system_theme(window: &tauri::Window) -> bool {
    tint(window, "system")
}

// ---------------------------------------------------------------------------
// Win32 细节
// ---------------------------------------------------------------------------

#[cfg(windows)]
use windows::Win32::Foundation::HWND;

/// 一组标题栏配色，格式是 `COLORREF`（`0x00BBGGRR`，注意不是 RGB 的顺序）。
#[cfg(windows)]
struct Palette {
    caption: u32,
    text: u32,
    border: u32,
}

/// 按 COLORREF 拼色：入参按人读得懂的 RGB 顺序给，字节序在函数里倒过来。
#[cfg(windows)]
const fn colorref(r: u32, g: u32, b: u32) -> u32 {
    r | (g << 8) | (b << 16)
}

/// 深色：`--bar-bg: #1b1e26` / `--fg-dim: #9aa3b4` / `--bar-border: #2b3140`。
///
/// 文字色用 `--fg-dim` 而不是 `--fg`：窗口标题（"Aihub"）压在标签栏上方，
/// 用强前景色会跟标签抢注意力；次要灰正好读作「这一层的说明文字」。
#[cfg(windows)]
const DARK: Palette = Palette {
    caption: colorref(0x1b, 0x1e, 0x26),
    text: colorref(0x9a, 0xa3, 0xb4),
    border: colorref(0x2b, 0x31, 0x40),
};

/// 浅色：`--bar-bg: #eaecf0` / `--fg-dim: #6b7280` / `--bar-border: #d7dae1`。
#[cfg(windows)]
const LIGHT: Palette = Palette {
    caption: colorref(0xea, 0xec, 0xf0),
    text: colorref(0x6b, 0x72, 0x80),
    border: colorref(0xd7, 0xda, 0xe1),
};

#[cfg(windows)]
fn hwnd_of(window: &tauri::Window) -> Option<HWND> {
    // tauri 用自己那份 windows crate（0.61），这里是 Cargo.toml 声明的 0.58。
    // 两边的 HWND 都是同一个裸指针，转一下即可，不需要把版本对齐。
    let raw = window.hwnd().ok()?;
    Some(HWND(raw.0 as _))
}

/// 系统当前是不是深色。
///
/// `AppsUseLightTheme` 是给「应用」用的那一项（不是 `SystemUsesLightTheme`，
/// 那个管的是任务栏和开始菜单）。读不到就按浅色算：这是 Windows 的出厂默认，
/// 猜错的代价也只是标题栏偏浅一档。
#[cfg(windows)]
fn system_prefers_dark() -> bool {
    windows_registry::CURRENT_USER
        .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|key| key.get_u32("AppsUseLightTheme"))
        .map(|light| light == 0)
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// 非 Windows：没有 DWM 这套东西。macOS 的标题栏由 macos.rs 单独处理，
// Linux 上压根没有可以染的标题栏。
// ---------------------------------------------------------------------------

#[cfg(not(windows))]
pub fn tint(_window: &tauri::Window, _theme: &str) -> bool {
    false
}

#[cfg(not(windows))]
pub fn follow_system_theme(_window: &tauri::Window) -> bool {
    false
}
