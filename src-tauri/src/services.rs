//! 服务（AI 站点）定义与内置列表同步。
//!
//! 内置站点的**内容**（名称、网址、配色、图标）维护在 `builtin_services.toml`
//! 里，编译期嵌进二进制：用户只能选择显示或收起，不能改也不能删。
//! 顺序和 `hidden` 属于用户状态，留在 config.json，启动时由 `sync_builtins`
//! 对齐内容、保留状态。

use serde::{Deserialize, Serialize};

/// 内置清单的世代号。
///
/// 3 = 内置站点改成只读的那一版。它只用来判断「要不要做一次性转换」：
/// 从更老的配置升上来时，`split_drifted_builtins` 会把网址被改过的内置条目
/// 转成自定义站点；升到 3 之后不再重复处理，网址和清单对不上就只可能是
/// 官方换的域名，直接按清单覆盖才对。
///
/// 内容对齐本身是按 id 幂等同步的，不依赖这个数字。
pub const SERVICES_VERSION: u32 = 3;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Service {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub icon: String,
    /// 用户自己加的站点。内置站点同步时不碰它们。
    #[serde(default)]
    pub custom: bool,
    /// 从顶栏收起：服务和登录态都留着，只是不在标签栏上占位。
    #[serde(default)]
    pub hidden: bool,
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(default)]
    service: Vec<Service>,
}

/// 随包发布的内置站点。
///
/// 每次调用都重新解析一遍 TOML：只有几条数据，开销可以忽略，换来的是
/// 不用维护任何全局缓存，也就不存在"缓存和清单不同步"这种问题。
pub fn default_services() -> Vec<Service> {
    toml::from_str::<Manifest>(include_str!("builtin_services.toml"))
        .expect("内置站点清单解析失败：builtin_services.toml 被改坏了")
        .service
}

/// 把配置里的内置站点对齐到随包发布的清单。
///
/// 幂等，每次启动都能跑：
/// - 内置条目的名称 / 网址 / 配色 / 图标一律以清单为准，用户改不了；
/// - `hidden` 和标签顺序是用户的选择，原样保留；
/// - 自定义条目一个都不碰；
/// - 清单里新增的站点追加到末尾，不打乱用户已有的顺序；
/// - 已经从清单下线（id 不在清单里）的内置条目原样保留，只是不再同步内容。
pub fn sync_builtins(services: Vec<Service>) -> Vec<Service> {
    let defaults = default_services();
    let mut list: Vec<Service> = Vec::with_capacity(services.len() + defaults.len());

    for svc in services {
        if svc.custom {
            list.push(svc);
            continue;
        }
        match defaults.iter().find(|def| def.id == svc.id) {
            Some(def) => {
                let mut fresh = def.clone();
                fresh.hidden = svc.hidden;
                list.push(fresh);
            }
            None => list.push(svc),
        }
    }

    for def in defaults {
        if !list.iter().any(|s| s.id == def.id) {
            list.push(def);
        }
    }

    list
}

/// 把「网址被用户改过的内置站点」转成自定义站点。
///
/// 内置改成只读之前，条目的网址是可以改的，存量里可能有这类配置。直接按
/// 清单覆盖会把用户填的地址丢掉，所以先转成自定义保留下来，再让
/// `sync_builtins` 补回官方那一条。
///
/// 必须换 id：id 同时是 WebView2 的分区目录名，不能和官方条目撞车。
/// 返回改名表，调用方负责把分区目录跟着搬过去，登录态才不会丢。
pub fn split_drifted_builtins(services: Vec<Service>) -> (Vec<Service>, Vec<(String, String)>) {
    let defaults = default_services();
    let mut used: Vec<String> = services.iter().map(|s| s.id.clone()).collect();
    let mut renamed: Vec<(String, String)> = Vec::new();

    let list = services
        .into_iter()
        .map(|mut svc| {
            if svc.custom {
                return svc;
            }
            let Some(def) = defaults.iter().find(|d| d.id == svc.id) else {
                return svc;
            };
            if same_site(&svc.url, &def.url) {
                return svc;
            }
            let old_id = svc.id.clone();
            let new_id = unique_id(&old_id, &svc.url, &used);
            used.push(new_id.clone());
            svc.id = new_id.clone();
            svc.custom = true;
            renamed.push((old_id, new_id));
            svc
        })
        .collect();

    (list, renamed)
}

/// 两个网址是不是同一个站点：只比 host，忽略协议、路径、参数和末尾斜杠。
/// 用户只是加了个结尾的 `/` 或查询串，不该被当成"他接管了这个槽位"。
fn same_site(a: &str, b: &str) -> bool {
    let (ha, hb) = (host_of(a), host_of(b));
    !ha.is_empty() && ha == hb
}

fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    // 只处理常见的 host:port。IPv6 字面量（[::1]）在这里会被切坏，
    // 但内置站点清单里不会出现，不值得为它加分支。
    let host = host.split(':').next().unwrap_or(host);
    host.trim_start_matches("www.").to_ascii_lowercase()
}

/// 给转出来的自定义站点起一个不冲突的 id。
/// 结果只含 `[a-z0-9-]`，可以直接当 WebView2 的目录名。
fn unique_id(old_id: &str, url: &str, used: &[String]) -> String {
    let host = host_of(url);
    let slug: String = host
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let slug = slug.trim_matches('-');
    let base = if slug.is_empty() {
        format!("{old_id}-custom")
    } else {
        format!("{old_id}-{slug}")
    };
    let base: String = base.chars().take(48).collect();

    if !used.iter().any(|u| u == &base) {
        return base;
    }
    for n in 2..1000 {
        let candidate = format!("{base}-{n}");
        if !used.iter().any(|u| u == &candidate) {
            return candidate;
        }
    }
    format!("{base}-{}", used.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svc(id: &str, url: &str) -> Service {
        Service {
            id: id.into(),
            name: id.into(),
            url: url.into(),
            color: String::new(),
            icon: String::new(),
            custom: false,
            hidden: false,
        }
    }

    #[test]
    fn manifest_is_valid() {
        let list = default_services();
        assert!(!list.is_empty(), "内置清单不能是空的");
        let mut ids = std::collections::HashSet::new();
        for s in &list {
            assert!(ids.insert(s.id.clone()), "id 重复：{}", s.id);
            assert!(
                s.url.starts_with("https://"),
                "{} 的网址不是 https：{}",
                s.id,
                s.url
            );
            assert!(!s.name.is_empty(), "{} 缺名称", s.id);
            assert!(!s.icon.is_empty(), "{} 缺图标名", s.id);
        }
    }

    /// 从 Rust 字面量搬进 TOML 时一个都不能漏。
    #[test]
    fn manifest_keeps_the_original_seven() {
        let list = default_services();
        let ids: Vec<&str> = list.iter().map(|s| s.id.as_str()).collect();
        for id in ["deepseek", "chatgpt", "claude", "doubao", "kimi", "glm", "gemini"] {
            assert!(ids.contains(&id), "内置清单里漏了 {id}");
        }
    }

    #[test]
    fn sync_aligns_builtin_content_but_keeps_hidden() {
        let mut mine = svc("claude", "https://claude.ai/");
        mine.hidden = true;
        mine.name = "我改的名字".into();

        let out = sync_builtins(vec![mine]);
        let claude = out.iter().find(|s| s.id == "claude").unwrap();
        assert_eq!(claude.name, "Claude", "内置名称要回到官方值");
        assert!(claude.hidden, "收起是用户的选择，要保留");
        assert_eq!(out.len(), default_services().len(), "缺的内置要补齐");
    }

    #[test]
    fn sync_leaves_custom_alone() {
        let mine = Service {
            id: "mine".into(),
            name: "我的".into(),
            url: "https://example.com/".into(),
            color: "#fff".into(),
            icon: String::new(),
            custom: true,
            hidden: true,
        };
        let out = sync_builtins(vec![mine]);
        let mine = out.iter().find(|s| s.id == "mine").unwrap();
        assert_eq!(mine.name, "我的");
        assert!(mine.custom && mine.hidden);
    }

    #[test]
    fn defunct_builtin_is_kept_as_is() {
        let out = sync_builtins(vec![svc("coze", "https://www.coze.cn/")]);
        assert!(out.iter().any(|s| s.id == "coze"), "下线的内置不该被删掉");
    }

    #[test]
    fn drifted_builtin_becomes_custom() {
        let drifted = svc("claude", "https://mirror.example.com/claude");
        let (list, renamed) = split_drifted_builtins(vec![drifted.clone()]);
        let moved = list.iter().find(|s| s.id != "claude").expect("要转成新 id");
        assert!(moved.custom);
        assert_eq!(moved.url, drifted.url, "用户填的地址要留着");
        assert_eq!(renamed, vec![("claude".to_string(), moved.id.clone())]);

        let synced = sync_builtins(list);
        assert!(
            synced.iter().any(|s| s.id == "claude" && !s.custom),
            "转换之后官方那条要补回来"
        );
    }

    #[test]
    fn untouched_builtin_is_not_split() {
        let mut same = svc("claude", "https://claude.ai");
        same.hidden = true;
        let (list, renamed) = split_drifted_builtins(vec![same]);
        assert!(renamed.is_empty(), "只是少了末尾斜杠，不算被改过");
        assert!(list[0].hidden);
    }
}
