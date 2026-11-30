//! 配置持久化。
//!
//! 刻意沿用 Electron 版的同一个文件：%APPDATA%/Aihub/config.json。
//! 服务列表、分屏布局、主题、快捷键都能被 Tauri 版直接继承，用户不用重配。
//!
//! 注意：**登录态继承不了**。Electron 存在 userData/Partitions/<id>（Chromium 分区格式），
//! Tauri 走 WebView2 的用户数据目录，两者的 cookie 存储格式和加密方式都不同。
//! 迁移后所有站点需要重新登录一次，这是换运行时的硬代价。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

use crate::layout::{normalize_weights, MAX_PANES};
use crate::services::{default_services, migrate, Service, SERVICES_VERSION};

pub const CONFIG_VERSION: u32 = 5; // 3 -> 4：新增 always_on_top / tab_bar_visible；4 -> 5：新增 auto_start
/// 后台标签休眠的档位（分钟）。档位越多越需要下拉框，一行分段按钮放不下。
///
/// 最小档给到 5 分钟而不是 1 分钟：`idle_candidates` 只判断「不在分屏里 + 闲置够久」，
/// 没有「输入框里还有没发出去的字」这类豁免。档位设得太小，用户切走看一眼再回来，
/// 正在写的草稿就随视图一起被销毁了。
pub const HIBERNATE_CHOICES: [u32; 6] = [5, 10, 15, 30, 60, 120];
pub const HIBERNATE_DEFAULT_MINUTES: u32 = 30;
pub const HOTKEY_DEFAULT: &str = "Alt+Space";

/// 设置页「常用」那一排快捷方式：(加速键, 悬停说明)。
///
/// 不放 label：显示名由前端 `prettyAccel` 统一格式化（各平台修饰键写法不一样），
/// 这里再写一份中文名就会跟键帽上的字对不上。
pub const HOTKEY_PRESETS: [(&str, &str); 2] = [
    (HOTKEY_DEFAULT, "默认，最顺手；也最容易和输入法撞"),
    ("Ctrl+Shift+Space", "三个键一起按，基本不会撞"),
];

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HibernateConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_hibernate_minutes")]
    pub minutes: u32,
}

fn default_hibernate_minutes() -> u32 {
    HIBERNATE_DEFAULT_MINUTES
}

impl Default for HibernateConfig {
    fn default() -> Self {
        Self { enabled: true, minutes: HIBERNATE_DEFAULT_MINUTES }
    }
}

impl HibernateConfig {
    fn normalize(mut self) -> Self {
        if !HIBERNATE_CHOICES.contains(&self.minutes) {
            self.minutes = HIBERNATE_DEFAULT_MINUTES;
        }
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HotkeyConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_accelerator")]
    pub accelerator: String,
    #[serde(default = "default_action")]
    pub action: String,
    /// 唤出时临时置顶，窗口切到后台自动取消。
    /// 和常驻的 Config::always_on_top 是两件事，别合并。
    #[serde(rename = "pinTop", default = "default_true")]
    pub pin_top: bool,
    #[serde(rename = "closeToTray", default = "default_true")]
    pub close_to_tray: bool,
    #[serde(default = "default_true")]
    pub tray: bool,
    /// 收进后台时把 Dock 图标一并收掉（只在 macOS 上有意义）。
    ///
    /// 窗口藏着的时候只留菜单栏图标，不再占用 Dock；窗口一唤出就放回去，
    /// 所以不影响 ⌘Tab 和编辑快捷键。只有 macOS 上「收起来」是个独立状态——
    /// Windows 上窗口 `hide()` 之后任务栏项本来就没了，不需要额外处理。
    #[serde(rename = "hideDockIcon", default = "default_true")]
    pub hide_dock_icon: bool,
}

fn default_accelerator() -> String {
    HOTKEY_DEFAULT.to_string()
}

fn default_action() -> String {
    "toggle".to_string()
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            accelerator: default_accelerator(),
            action: default_action(),
            pin_top: true,
            close_to_tray: true,
            tray: true,
            hide_dock_icon: true,
        }
    }
}

/// Last normal content size in logical pixels (independent of display scale).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct WindowSize {
    pub width: f64,
    pub height: f64,
}

impl WindowSize {
    fn valid(self) -> bool {
        self.width.is_finite() && self.height.is_finite()
            && self.width >= crate::layout::MIN_SANE_WIDTH as f64
            && self.height >= crate::layout::MIN_SANE_HEIGHT as f64
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(rename = "windowSize", default)]
    pub window_size: Option<WindowSize>,
    #[serde(default)]
    pub version: u32,
    #[serde(rename = "servicesVersion", default)]
    pub services_version: u32,
    #[serde(default = "default_services")]
    pub services: Vec<Service>,
    #[serde(rename = "activeId", default)]
    pub active_id: String,
    #[serde(default)]
    pub panes: Vec<String>,
    #[serde(default)]
    pub weights: Vec<f64>,
    #[serde(rename = "lastUrls", default)]
    pub last_urls: HashMap<String, String>,
    #[serde(rename = "pendingWipe", default)]
    pub pending_wipe: Vec<String>,
    #[serde(default)]
    pub hibernate: HibernateConfig,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default)]
    pub hotkey: HotkeyConfig,

    // ---- v4 新增 ----
    /// 常驻置顶。用户明确要求默认开启（「窗口默认要置顶才行系统的顶」）。
    #[serde(rename = "alwaysOnTop", default = "default_true")]
    pub always_on_top: bool,
    /// 标签栏是否显示。关掉之后站点视图铺满整个窗口。
    #[serde(rename = "tabBarVisible", default = "default_true")]
    pub tab_bar_visible: bool,
    /// 是否开放站点开发者工具（相当于网页的 F12 控制台）。
    ///
    /// 默认关闭：普通用户用不上，还容易误触。排查「站点在壳里白屏/报错」时由用户
    /// 自行打开——这类问题在 release 版才最常出现，而 release 版之前是拿不到
    /// devtools 的（tab_devtools 被 debug_assertions 门控着）。
    #[serde(default)]
    pub devtools: bool,

    // ---- v5 新增 ----
    /// 开机自启。
    ///
    /// 默认关：这是往用户系统里写东西（Windows 的 Run 键 / macOS 的 LaunchAgents），
    /// 不打招呼就装上一个「登录后自己跑起来」的程序，是流氓软件的行为。
    ///
    /// 这里存的是**用户的意图**，系统里那一项是不是真的在，由启动时的
    /// `autostart::reconcile` 校正。所以用户在任务管理器里禁用启动项之后，
    /// 配置仍然是 true，但不会被重新启用——那是他自己的选择。
    #[serde(rename = "autoStart", default)]
    pub auto_start: bool,
}

fn default_theme() -> String {
    "system".to_string()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            window_size: None,
            version: CONFIG_VERSION,
            services_version: SERVICES_VERSION,
            services: default_services(),
            active_id: String::new(),
            panes: Vec::new(),
            weights: Vec::new(),
            last_urls: HashMap::new(),
            pending_wipe: Vec::new(),
            hibernate: HibernateConfig::default(),
            theme: default_theme(),
            hotkey: HotkeyConfig::default(),
            always_on_top: true,
            tab_bar_visible: true,
            devtools: false,
            auto_start: false,
        }
    }
}

impl Config {
    pub fn remember_window_size(&mut self, width: f64, height: f64) {
        let size = WindowSize { width, height };
        if size.valid() { self.window_size = Some(size); }
    }

    pub fn get_service(&self, id: &str) -> Option<&Service> {
        self.services.iter().find(|s| s.id == id)
    }

    /// 标签栏上看得见的服务（没被收起的）。
    pub fn visible_services(&self) -> Vec<&Service> {
        self.services.iter().filter(|s| !s.hidden).collect()
    }

    /// 站点视图的顶边：标签栏藏起来时就是 0，视图铺满整窗。
    pub fn content_top(&self) -> i32 {
        if self.tab_bar_visible {
            crate::layout::TAB_BAR_HEIGHT
        } else {
            0
        }
    }

    /// 读进来之后把所有能自愈的字段修正一遍。
    /// 原则：宁可退回默认值，也不让一个坏字段把应用卡死在启动阶段。
    pub fn normalize(&mut self) {
        self.window_size = self.window_size.filter(|size| size.valid());
        let from_version = if self.services_version == 0 { 1 } else { self.services_version };
        let migration = migrate(std::mem::take(&mut self.services), from_version);
        self.services = migration.services;
        for id in migration.removed_ids {
            if !self.pending_wipe.contains(&id) {
                self.pending_wipe.push(id);
            }
        }
        if self.services.is_empty() {
            self.services = default_services();
        }
        self.services_version = SERVICES_VERSION;

        self.hibernate = std::mem::take(&mut self.hibernate).normalize();
        if !["dark", "light", "system"].contains(&self.theme.as_str()) {
            self.theme = default_theme();
        }
        if self.hotkey.accelerator.trim().is_empty() {
            self.hotkey.accelerator = default_accelerator();
        }
        if !["toggle", "show"].contains(&self.hotkey.action.as_str()) {
            self.hotkey.action = default_action();
        }

        // 分屏：只保留还存在且没被收起的服务，最多 MAX_PANES 栏
        let known: Vec<String> = self.services.iter().map(|s| s.id.clone()).collect();
        let mut panes: Vec<String> = Vec::new();
        for id in std::mem::take(&mut self.panes) {
            if known.contains(&id) && !panes.contains(&id) && panes.len() < MAX_PANES {
                panes.push(id);
            }
        }

        // 焦点栏必须存在，且必须在布局里
        if !known.contains(&self.active_id) {
            self.active_id = self
                .visible_services()
                .first()
                .map(|s| s.id.clone())
                .or_else(|| known.first().cloned())
                .unwrap_or_default();
        }
        if panes.is_empty() && !self.active_id.is_empty() {
            panes.push(self.active_id.clone());
        }
        if !self.active_id.is_empty() && !panes.contains(&self.active_id) {
            if panes.len() < MAX_PANES {
                panes.push(self.active_id.clone());
            } else {
                let last = panes.len() - 1;
                panes[last] = self.active_id.clone();
            }
        }

        let count = panes.len();
        self.panes = panes;
        // 栏数变了就重新归一化，不然权重和栏数对不上会算出零宽视图
        self.weights = if self.weights.len() == count {
            normalize_weights(Some(&self.weights), count)
        } else {
            normalize_weights(None, count)
        };
        self.version = CONFIG_VERSION;
    }
}

/// 配置目录：沿用 Electron 版的 %APPDATA%/Aihub，好让老配置直接被继承。
///
/// ⚠️ 这个名字是**写死的**，换 `identifier` 不会改变它。
/// 所以 README 第 6 节那句「跑回路时换一个 identifier」只避开了单实例锁，
/// **数据目录仍然是用户的真实 profile**。踩过一次，代价很实在：
///
/// - 自检的「导出登录态」导的是**真实账号**，明文落盘；
/// - 还会和正在运行的那个 Aihub 抢同一个 WebView2 用户数据目录，
///   表现为一堆 `failed to receive message from webview`，看起来像代码有 bug。
///
/// 要真隔离就用下面这个开关（只在 debug 构建里存在）。
pub fn config_dir() -> PathBuf {
    #[cfg(debug_assertions)]
    if let Ok(dir) = std::env::var("AIHUB_CONFIG_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("Aihub")
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

/// 某个服务的 WebView2 用户数据目录。
/// Electron 版用的是 userData/Partitions/<id>，这里刻意换一个目录名：
/// 两套运行时的存储格式不兼容，放一起只会互相污染。
pub fn partition_dir(id: &str) -> PathBuf {
    config_dir().join("WebViews").join(id)
}

pub fn load() -> Config {
    let path = config_path();
    let mut config = match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<Config>(&text) {
            Ok(cfg) => cfg,
            Err(err) => {
                // 坏配置不能让应用起不来：备份一份再用默认值继续
                eprintln!("[aihub] 配置无法解析，已备份为 config.json.bad: {err}");
                let _ = std::fs::rename(&path, path.with_extension("json.bad"));
                Config::default()
            }
        },
        Err(_) => Config::default(),
    };
    config.normalize();
    config
}

pub fn save(config: &Config) -> std::io::Result<()> {
    let dir = config_dir();
    std::fs::create_dir_all(&dir)?;
    let text = serde_json::to_string_pretty(config)?;
    // 先写临时文件再原子替换：写到一半断电也不会留下半个 config.json
    let tmp = dir.join("config.json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, config_path())
}

/// 清掉待删的分区目录（用户删服务时勾了「清除登录数据」）。
///
/// 删服务的当下删不掉：WebView2 正占着那个目录的文件句柄。所以记在
/// `pending_wipe` 里，等下次启动、目录还没被任何 webview 打开时再真正删。
///
/// 返回还没删成功的（这次又失败的留到下次），调用方写回配置。
pub fn wipe_pending(pending: &[String]) -> Vec<String> {
    let mut remaining = Vec::new();
    for id in pending {
        let dir = partition_dir(id);
        if !dir.exists() {
            continue; // 已经没了，从待办里划掉
        }
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => eprintln!("[aihub] 已清除登录数据: {id}"),
            Err(err) => {
                // 删不掉就留到下次，不要把它从列表里丢掉——
                // 用户勾了「清除」，我们就得一直试到真的清掉为止
                eprintln!("[aihub] 清除 {id} 的登录数据失败（留到下次启动再试）: {err}");
                remaining.push(id.clone());
            }
        }
    }
    remaining
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_size_survives_config_roundtrip_and_old_configs_still_load() {
        let old: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(old.window_size, None);
        let mut cfg = Config::default();
        cfg.remember_window_size(420.0, 360.0);
        let loaded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(loaded.window_size, Some(WindowSize { width: 420.0, height: 360.0 }));
    }

    /// 老配置里没有 hideDockIcon 这个键。默认必须是「收掉」：升级上来的用户
    /// 打开就应该看到效果，而不是以为开关坏了。
    #[test]
    fn hide_dock_icon_defaults_to_on_and_survives_roundtrip() {
        let old: Config = serde_json::from_str("{}").unwrap();
        assert!(old.hotkey.hide_dock_icon, "缺字段时要默认收掉 Dock 图标");

        let mut cfg = Config::default();
        cfg.hotkey.hide_dock_icon = false;
        let loaded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert!(!loaded.hotkey.hide_dock_icon, "关掉之后要能存下来、读回来");
    }

    #[test]
    fn degenerate_resize_does_not_replace_last_normal_size() {
        let mut cfg = Config::default();
        cfg.remember_window_size(420.0, 360.0);
        for (w, h) in [(0.0, 0.0), (100.0, 100.0), (f64::NAN, 400.0), (400.0, f64::INFINITY)] {
            cfg.remember_window_size(w, h);
        }
        assert_eq!(cfg.window_size, Some(WindowSize { width: 420.0, height: 360.0 }));
    }

    #[test]
    fn empty_config_gets_all_defaults() {
        let mut cfg: Config = serde_json::from_str("{}").expect("空对象应能反序列化");
        cfg.normalize();
        assert_eq!(cfg.services.len(), 7, "应补齐 7 个内置站点");
        assert!(cfg.always_on_top, "置顶默认开启（用户明确要求）");
        assert!(cfg.tab_bar_visible, "标签栏默认显示");
        assert!(!cfg.auto_start, "开机自启默认关闭：不打招呼就往系统里装启动项不合适");
        assert_eq!(cfg.version, CONFIG_VERSION);
        assert_eq!(cfg.panes.len(), 1, "至少要有一栏");
    }

    /// v4 的配置里没有 autoStart。升级上来时必须默认「关」，
    /// 不能因为字段缺省被当成 true，把所有人的开机启动都打开。
    #[test]
    fn auto_start_is_off_for_older_configs_and_survives_roundtrip() {
        let old: Config = serde_json::from_str(r#"{"version": 4}"#).unwrap();
        assert!(!old.auto_start, "老配置升级后不能自动开自启");

        let mut cfg = Config::default();
        cfg.auto_start = true;
        let loaded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert!(loaded.auto_start, "打开之后要能存下来、读回来");
        assert!(
            serde_json::to_string(&cfg).unwrap().contains("\"autoStart\":true"),
            "键名要跟前端的 autoStart 对上"
        );
    }

    #[test]
    fn v3_config_is_inherited_not_reset() {
        // 模拟 Electron 版写出的 v3 配置：没有 alwaysOnTop / tabBarVisible 字段
        let raw = r#"{
            "version": 3, "servicesVersion": 2, "activeId": "claude",
            "panes": ["claude", "chatgpt"], "weights": [0.6, 0.4],
            "theme": "dark", "preload": true,
            "hibernate": {"enabled": false, "minutes": 15}
        }"#;
        let mut cfg: Config = serde_json::from_str(raw).expect("v3 配置应能读进来");
        cfg.normalize();
        assert_eq!(cfg.theme, "dark", "老主题要保留");
        assert!(!cfg.hibernate.enabled, "老的休眠开关要保留");
        assert_eq!(cfg.hibernate.minutes, 15);
        assert_eq!(cfg.panes, vec!["claude", "chatgpt"], "老布局要保留");
        assert!(cfg.always_on_top, "缺失的新字段走默认值，而不是让整份配置作废");
    }

    #[test]
    fn panes_are_capped_and_deduped() {
        let mut cfg = Config::default();
        cfg.panes = vec!["deepseek".into(), "deepseek".into(), "chatgpt".into(),
                         "claude".into(), "doubao".into(), "kimi".into(), "glm".into()];
        cfg.active_id = "deepseek".into();
        cfg.normalize();
        assert!(cfg.panes.len() <= MAX_PANES, "最多 {MAX_PANES} 栏");
        let mut sorted = cfg.panes.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), cfg.panes.len(), "不能有重复栏");
    }

    #[test]
    fn unknown_pane_ids_are_dropped() {
        let mut cfg = Config::default();
        cfg.panes = vec!["ghost".into(), "claude".into()];
        cfg.active_id = "claude".into();
        cfg.normalize();
        assert!(!cfg.panes.contains(&"ghost".to_string()), "不存在的服务不该留在布局里");
        assert!(cfg.panes.contains(&"claude".to_string()));
    }

    #[test]
    fn weights_always_match_pane_count() {
        let mut cfg = Config::default();
        cfg.panes = vec!["claude".into(), "chatgpt".into(), "kimi".into()];
        cfg.active_id = "claude".into();
        cfg.weights = vec![0.9]; // 和栏数对不上
        cfg.normalize();
        assert_eq!(cfg.weights.len(), cfg.panes.len(), "权重个数必须等于栏数");
        assert!((cfg.weights.iter().sum::<f64>() - 1.0).abs() < 1e-12);
    }

    #[test]
    fn active_id_is_forced_into_the_layout() {
        let mut cfg = Config::default();
        cfg.panes = vec!["claude".into()];
        cfg.active_id = "gemini".into();
        cfg.normalize();
        assert!(cfg.panes.contains(&"gemini".to_string()), "焦点栏必须出现在布局里");
    }

    #[test]
    fn content_top_follows_tab_bar_visibility() {
        let mut cfg = Config::default();
        assert_eq!(cfg.content_top(), crate::layout::TAB_BAR_HEIGHT);
        cfg.tab_bar_visible = false;
        assert_eq!(cfg.content_top(), 0, "藏起标签栏后站点应铺满整窗");
    }

    #[test]
    fn bad_theme_and_hotkey_fall_back() {
        let mut cfg = Config::default();
        cfg.theme = "neon".into();
        cfg.hotkey.accelerator = "   ".into();
        cfg.hotkey.action = "explode".into();
        cfg.normalize();
        assert_eq!(cfg.theme, "system");
        assert_eq!(cfg.hotkey.accelerator, HOTKEY_DEFAULT);
        assert_eq!(cfg.hotkey.action, "toggle");
    }

    #[test]
    fn wipe_skips_ids_whose_directory_is_already_gone() {
        // 目录不存在 = 已经清干净了，应该从待办里划掉而不是一直重试
        let remaining = wipe_pending(&["definitely-not-a-real-service-id-12345".to_string()]);
        assert!(remaining.is_empty(), "目录不存在的应当直接划掉");
    }

    #[test]
    fn partition_dir_is_separate_from_electron_partitions() {
        // Electron 版用 userData/Partitions/<id>，两套运行时的存储格式不兼容，
        // 放同一个目录只会互相污染。
        let dir = partition_dir("claude");
        let s = dir.to_string_lossy().replace('\\', "/");
        assert!(s.contains("/WebViews/claude"), "实际是 {s}");
        assert!(!s.contains("/Partitions/"), "不能和 Electron 的分区目录重叠");
    }

    #[test]
    fn partition_dirs_are_unique_per_service() {
        // 两个服务共用一个目录 = 登录态互串，这是整个应用的核心卖点所在
        assert_ne!(partition_dir("claude"), partition_dir("chatgpt"));
    }
}
