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
use std::path::{Path, PathBuf};

use crate::layout::{normalize_weights, MAX_PANES};
use crate::services::{
    adopt_builtin_slots, default_services, split_drifted_builtins, sync_builtins, Service,
    SERVICES_VERSION,
};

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

    /// `normalize` 发现的「需要搬登录态目录」的 id 对（旧 id → 新 id）。
    ///
    /// 只在内置站点转自定义站点时产生。normalize 本身不碰文件系统——它会被
    /// 单测和 WebDAV 合并路径反复调用，真去搬目录会动到用户真实的登录态。
    /// 由启动路径调用 `apply_pending_relocations` 消费一次。
    #[serde(skip)]
    pub pending_relocate: Vec<(String, String)>,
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
            pending_relocate: Vec::new(),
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

    /// 执行 `normalize` 记下来的目录搬迁。
    ///
    /// 只在真正启动、或 WebDAV 下载落盘之后调用：这两处才确定「现在没有
    /// webview 占着那个目录」。必须在写盘之后、建视图之前。
    pub fn apply_pending_relocations(&mut self) {
        for (old_id, new_id) in std::mem::take(&mut self.pending_relocate) {
            relocate_partition(&old_id, &new_id);
        }
    }

    /// 读进来之后把所有能自愈的字段修正一遍。
    /// 原则：宁可退回默认值，也不让一个坏字段把应用卡死在启动阶段。
    pub fn normalize(&mut self) {
        self.window_size = self.window_size.filter(|size| size.valid());

        // 1) id 归位：id 同时是分区目录名，也是内置内容对齐的依据。
        //    自定义条目占住了某个内置的 id 时先处理掉——同站点的并进内置，
        //    不同站点的让开（目录跟着搬），否则内置那条永远落不下来。
        let mut relocated: Vec<(String, String)> = Vec::new();
        let (services, renamed) = adopt_builtin_slots(std::mem::take(&mut self.services));
        relocated.extend(renamed);
        self.services = services;

        // 2) 一次性迁移：内置改成只读之前，条目的网址是能改的。只有从更老的
        //    配置升上来时才需要处理——之后用户改不了内置，网址和清单不一致
        //    只可能是官方换的域名，那时候按清单覆盖才是对的。
        //
        //    同一个窗口期还能捡到一个信号：这一版之前内置是可以删的，所以
        //    「配置里缺了某个内置」只可能是用户删的。先记下升级前有哪些条目，
        //    补回来时据此把它们收进「已收起」。
        let upgrading = self.services_version < SERVICES_VERSION;
        let mut existing: Vec<String> = Vec::new();
        if upgrading {
            existing = self.services.iter().map(|s| s.id.clone()).collect();
            let (services, renamed) = split_drifted_builtins(std::mem::take(&mut self.services));
            relocated.extend(renamed);
            self.services = services;
        }

        // 改了 id 的条目：「上次停留的页面」和分区目录都要跟着走，
        // 否则用户打开新条目会回到首页、登录态也没了
        for (old_id, new_id) in relocated {
            if let Some(url) = self.last_urls.remove(&old_id) {
                self.last_urls.insert(new_id.clone(), url);
            }
            self.pending_relocate.push((old_id, new_id));
        }

        // 3) 每次启动：内置内容对齐随包清单，hidden 和顺序保留
        let before: Vec<(String, String)> = self
            .services
            .iter()
            .map(|s| (s.id.clone(), s.url.clone()))
            .collect();
        self.services = sync_builtins(std::mem::take(&mut self.services));

        // 4) 用户删掉的内置：官方条目补回来，但收进「已收起」，不重新占标签栏。
        //    用户当初删它就是在说「不要了」，升级不该把这个意思翻过来。
        //    只在这一版生效：之后内置删不掉，缺失只可能是本次新维护的站点，
        //    那种情况走上面的默认路径，直接显示。
        if upgrading {
            for svc in self.services.iter_mut() {
                if !svc.custom && !existing.iter().any(|id| id == &svc.id) {
                    svc.hidden = true;
                }
            }
        }

        // 官方换了网址：把「上次停留的页面」一起清掉。start_url 优先取它，
        // 不清的话用户下次打开还落在已经作废的旧域名上。
        for svc in &self.services {
            if svc.custom {
                continue;
            }
            if let Some((_, old_url)) = before.iter().find(|(id, _)| id == &svc.id) {
                if old_url != &svc.url {
                    self.last_urls.remove(&svc.id);
                }
            }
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

/// 把登录态目录从旧 id 搬到新 id 下。
///
/// 内置站点转成自定义站点时会换 id，目录不跟着搬的话用户就得重新登录一次。
/// 搬不动就算了：下次打开那个站点重新登录，总比启动失败好。
fn relocate_partition(old_id: &str, new_id: &str) {
    let from = partition_dir(old_id);
    let to = partition_dir(new_id);
    if !from.exists() || to.exists() {
        return;
    }
    match std::fs::rename(&from, &to) {
        Ok(()) => eprintln!("[aihub] {old_id} 已转为自定义站点 {new_id}，登录态已迁移"),
        Err(err) => eprintln!("[aihub] {old_id} 转自定义站点时登录态目录没搬成功: {err}"),
    }
}

/// 读到比本版新的配置时，先复制一份再往下走。
///
/// 这是「降级运行」的兜底：用旧版打开新版写的 `config.json`，serde 不认识的新字段
/// 会被静默丢弃，之后任意一次 `save()`（拖标签、切站点、改主题都算）就把它们永久写没了。
/// 副本名带版本号，例如 `config.json.v6`，用户回退到新版时还能取回来。
///
/// 只备份一次：备份完照旧按本版读写，`normalize` 会把 `version` 写回本版的值，
/// 下一次启动读到的就是本版版本号，不会再覆盖这份副本。
///
/// 备份失败也继续启动——少一份副本，总好过应用起不来。
fn backup_if_from_newer(path: &Path, version: u32) -> Option<PathBuf> {
    if version <= CONFIG_VERSION {
        return None;
    }
    let bak = path.with_extension(format!("json.v{version}"));
    match std::fs::copy(path, &bak) {
        Ok(_) => {
            eprintln!(
                "[aihub] 配置来自更新的客户端（v{version}，本版 v{CONFIG_VERSION}），\
                 已备份到 {}；本版只保留自己认识的字段",
                bak.display()
            );
            Some(bak)
        }
        Err(err) => {
            eprintln!("[aihub] 备份新版配置失败（继续以本版读写）: {err}");
            None
        }
    }
}

pub fn load() -> Config {
    let path = config_path();
    let mut config = match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<Config>(&text) {
            Ok(cfg) => {
                // 必须在 normalize 之前读 version：它末尾会把 version 改成当前值
                backup_if_from_newer(&path, cfg.version);
                cfg
            }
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
    config.apply_pending_relocations();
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

    /// 老配置里内置站点的网址被改过：转成自定义站点保留，官方那条补回来。
    #[test]
    fn drifted_builtin_becomes_custom_and_last_url_follows() {
        let mut cfg = Config::default();
        cfg.services_version = 2;
        cfg.services = vec![Service {
            id: "claude".into(),
            name: "Claude".into(),
            url: "https://mirror.example.com/".into(),
            color: String::new(),
            icon: String::new(),
            custom: false,
            hidden: false,
        }];
        cfg.last_urls
            .insert("claude".into(), "https://mirror.example.com/chat".into());

        cfg.normalize();

        let moved = cfg
            .services
            .iter()
            .find(|s| s.id != "claude")
            .expect("偏离的内置要转成自定义");
        assert!(moved.custom);
        assert_eq!(moved.url, "https://mirror.example.com/", "用户填的地址要留着");
        assert_eq!(
            cfg.last_urls.get(&moved.id).map(String::as_str),
            Some("https://mirror.example.com/chat"),
            "上次停留的页面要跟到新 id"
        );
        assert!(
            !cfg.last_urls.contains_key("claude"),
            "官方条目不能继承镜像站的页面"
        );
        assert!(
            cfg.services.iter().any(|s| s.id == "claude" && !s.custom),
            "官方那条要补回来"
        );
        assert_eq!(
            cfg.pending_relocate,
            vec![("claude".to_string(), moved.id.clone())]
        );
    }

    /// 这一版之前内置是可以删的。删掉的内置补回来时要收进「已收起」，
    /// 不能重新占据标签栏——用户当初删它就是在表达「不要了」。
    #[test]
    fn deleted_builtin_comes_back_hidden() {
        let mut cfg = Config::default();
        cfg.services_version = 2;
        cfg.services.retain(|s| s.id != "glm");

        cfg.normalize();

        let glm = cfg.services.iter().find(|s| s.id == "glm").expect("要补回来");
        assert!(glm.hidden, "用户删过的内置要收起来");
        let deepseek = cfg.services.iter().find(|s| s.id == "deepseek").unwrap();
        assert!(!deepseek.hidden, "没删过的不能跟着一起收起");
    }

    /// 升到当前版本之后内置删不掉，缺失只可能是本次新维护的站点：正常显示。
    #[test]
    fn missing_builtin_is_shown_after_upgrade() {
        let mut cfg = Config::default();
        assert_eq!(cfg.services_version, SERVICES_VERSION);
        cfg.services.retain(|s| s.id != "glm");

        cfg.normalize();

        let glm = cfg.services.iter().find(|s| s.id == "glm").unwrap();
        assert!(!glm.hidden, "升级完之后新加的站点应该直接显示");
    }

    /// 被转成自定义的是「改过网址」，不是「删过」。官方那条补回来要正常显示，
    /// 不能被误收进已收起——这取决于升级前的条目清单是否在转换之前采集。
    #[test]
    fn split_builtin_is_not_treated_as_deleted() {
        let mut cfg = Config::default();
        cfg.services_version = 2;
        let claude = cfg.services.iter_mut().find(|s| s.id == "claude").unwrap();
        claude.url = "https://mirror.example.com/".into();

        cfg.normalize();

        let claude = cfg
            .services
            .iter()
            .find(|s| s.id == "claude" && !s.custom)
            .expect("官方那条要补回来");
        assert!(!claude.hidden, "改过网址不等于删过，官方条目要正常显示");
    }

    /// 已经迁移过的配置：网址和清单不一致只可能是官方换的域名，直接覆盖，
    /// 不能又拆出一个自定义站点来。
    #[test]
    fn upgraded_config_overwrites_official_url_instead_of_splitting() {
        let mut cfg = Config::default();
        let total = cfg.services.len();
        let claude = cfg.services.iter_mut().find(|s| s.id == "claude").unwrap();
        claude.url = "https://old-claude.example.com/".into();
        cfg.last_urls
            .insert("claude".into(), "https://old-claude.example.com/chat".into());

        cfg.normalize();

        assert!(cfg.pending_relocate.is_empty(), "已经迁移过的配置不再拆条目");
        assert_eq!(cfg.services.len(), total, "不能多出一个自定义站点");
        let claude = cfg.services.iter().find(|s| s.id == "claude").unwrap();
        assert_eq!(claude.url, "https://claude.ai/", "网址以清单为准");
        assert!(
            !cfg.last_urls.contains_key("claude"),
            "旧域名上的停留页面要清掉"
        );
    }

    /// 用户先自己加了个「千问」，官方后来把它收进内置：同一个站点就直接并进内置，
    /// 位置、`hidden`、分区目录都留在原地，登录态不用重登。
    #[test]
    fn custom_site_on_a_builtin_slot_becomes_builtin_in_place() {
        let mut cfg = Config::default();
        // 0.5.5 的存量配置就停在这个版本号上，升级路径要一起走一遍
        cfg.services_version = 2;
        cfg.services.retain(|s| s.id != "qwen");
        cfg.services.insert(
            1,
            Service {
                id: "qwen".into(),
                name: "qwen".into(),
                url: "https://www.qianwen.com/".into(),
                color: String::new(),
                icon: String::new(),
                custom: true,
                hidden: false,
            },
        );
        cfg.last_urls
            .insert("qwen".into(), "https://www.qianwen.com/chat/abc".into());

        cfg.normalize();

        let hits: Vec<&Service> = cfg.services.iter().filter(|s| s.id == "qwen").collect();
        assert_eq!(hits.len(), 1, "不能同时留一条自定义和一条内置");
        assert!(!hits[0].custom);
        assert_eq!(hits[0].name, "千问");
        assert!(!hits[0].hidden, "他自己加的那条本来就显示着");
        assert_eq!(cfg.services[1].id, "qwen", "位置保留");
        assert!(
            cfg.last_urls.contains_key("qwen"),
            "同一个分区目录，上次停留的页面照旧"
        );
        assert!(cfg.pending_relocate.is_empty(), "id 没变，不用搬目录");
    }

    /// 自定义条目占着内置的 id，但指向别的站点：让它换 id 走开，
    /// 目录跟着搬，内置那条才有位置落下来。
    #[test]
    fn custom_mirror_on_a_builtin_slot_leaves() {
        let mut cfg = Config::default();
        cfg.services.retain(|s| s.id != "qwen");
        cfg.services.push(Service {
            id: "qwen".into(),
            name: "千问镜像".into(),
            url: "https://chat.qwen.ai/".into(),
            color: String::new(),
            icon: String::new(),
            custom: true,
            hidden: false,
        });
        cfg.last_urls
            .insert("qwen".into(), "https://chat.qwen.ai/chat/def".into());

        cfg.normalize();

        let builtin = cfg
            .services
            .iter()
            .find(|s| s.id == "qwen" && !s.custom)
            .expect("内置那条要补回来");
        assert_eq!(builtin.name, "千问");
        let moved = cfg
            .services
            .iter()
            .find(|s| s.custom)
            .expect("镜像站要留着");
        assert_eq!(moved.url, "https://chat.qwen.ai/");
        assert_eq!(
            cfg.last_urls.get(&moved.id).map(String::as_str),
            Some("https://chat.qwen.ai/chat/def"),
            "上次停留的页面要跟到新 id"
        );
        assert_eq!(
            cfg.pending_relocate,
            vec![("qwen".to_string(), moved.id.clone())]
        );
    }

    #[test]
    fn normalize_leaves_a_fresh_config_untouched() {
        let mut cfg = Config::default();
        let before = cfg.services.clone();
        cfg.normalize();
        assert_eq!(cfg.services, before, "全新配置不该被改动");
        assert!(cfg.pending_relocate.is_empty());
        assert!(cfg.last_urls.is_empty());
    }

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
        assert_eq!(
            cfg.services.len(),
            default_services().len(),
            "内置站点要按清单补齐"
        );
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

    /// 临时文件名带上测试名和进程号，避免并行跑时互相覆盖。
    fn temp_config(name: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!("aihub-test-{}-{name}.json", std::process::id()));
        p
    }

    /// 降级运行的关键兜底：新版写的配置被旧版读到，必须先留一份原样的副本，
    /// 否则旧版随便 save 一次，新字段就永久没了。
    #[test]
    fn newer_config_is_copied_before_the_old_client_rewrites_it() {
        let path = temp_config("newer");
        let original = r#"{"version": 99, "theme": "future-only-field"}"#;
        std::fs::write(&path, original).unwrap();

        let bak = backup_if_from_newer(&path, 99).expect("高版本应当备份");
        assert_eq!(bak, path.with_extension("json.v99"), "副本名要带版本号");
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), original, "副本必须是原样");

        std::fs::remove_file(&path).ok();
        std::fs::remove_file(&bak).ok();
    }

    #[test]
    fn same_version_config_is_not_copied() {
        // 正常启动不该在配置目录里堆文件名
        let path = temp_config("same");
        std::fs::write(&path, "{}").unwrap();
        assert!(backup_if_from_newer(&path, CONFIG_VERSION).is_none());
        assert!(backup_if_from_newer(&path, CONFIG_VERSION - 1).is_none());
        assert!(!path.with_extension(format!("json.v{CONFIG_VERSION}")).exists());
        std::fs::remove_file(&path).ok();
    }

    /// 备份只在第一次生效：之后文件已被本版写成自己的版本号，
    /// 再启动就不会重复覆盖那份原始副本。
    #[test]
    fn the_copy_is_not_overwritten_by_the_already_downgraded_file() {
        let path = temp_config("once");
        std::fs::write(&path, r#"{"version": 99, "theme": "x"}"#).unwrap();
        let bak = backup_if_from_newer(&path, 99).expect("第一次应备份");

        // 模拟本版读完后写回：normalize 会把 version 落成本版的值
        std::fs::write(&path, format!(r#"{{"version": {CONFIG_VERSION}}}"#)).unwrap();
        assert!(
            backup_if_from_newer(&path, CONFIG_VERSION).is_none(),
            "已经降级过的文件不该再覆盖副本"
        );
        assert!(std::fs::read_to_string(&bak).unwrap().contains("theme"), "副本还是最初那份");

        std::fs::remove_file(&path).ok();
        std::fs::remove_file(&bak).ok();
    }
}
