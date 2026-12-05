//! 配置多端同步：把 config.json 备份到任意标准 WebDAV 服务。
//!
//! 只同步**配置**（站点列表、分屏布局、主题、快捷键、休眠档位等），
//! **不碰登录态** —— 登录态继续走 login.rs 的「导出 / 导入文件」机制。
//! 两者互不干扰，一个靠云端，一个靠手工传文件。
//!
//! ## 跨平台：只传「公共配置」，本机专属字段不外传
//!
//! 同步是跨 Windows / macOS 的，所以不能整份 config.json 原样搬。
//! 上传前把这几项剥掉，下载时再用本机的值补回去（见 `strip_local_only` /
//! `merge_local_only`）：
//!
//! - `windowSize` —— 两台机器屏幕尺寸不同，搬过去尺寸往往不合适；
//! - `lastUrls` —— 只是「上次停在哪一页」的运行时状态，URL 里还可能带会话参数；
//! - `pendingWipe` —— **删除意图队列**。它记的是「下次启动去删哪个站点的登录数据」，
//!   传过去会让另一台设备照着删自己的登录态，是不可逆的破坏，必须阻断；
//! - `hotkey.accelerator` / `hotkey.action` —— 键位强平台相关：Windows 默认
//!   `Alt+Space`，而 macOS 上 `Option+Space` 是系统的「输入不换行空格」，
//!   照搬会注册失败或被系统抢走。各设备保留自己的，只用一次不用来回同步。
//!
//! `hotkey` 里的行为开关（`enabled` / `pinTop` / `closeToTray` / `tray`）语义
//! 跨平台一致，正常同步。
//!
//! 这样来回传也不会互相污染：即使旧版传过没剥离的裸配置，下载端也一律用本机
//! 值覆盖这几项，天然免疫。
//!
//! ## 凭据存哪
//! 地址 / 账号 / 应用密码单独存在 `%APPDATA%/Aihub/webdav.json`，
//! **故意不写进 config.json**：config 本身会被同步上云，把密码塞进去
//! 等于让密码跟着配置一起飞到 WebDAV 服务商手里。分开存，密码永远只在本机。
//!
//! ## 坚果云对接要点
//! - 服务器地址填 `https://dav.jianguoyun.com/dav/`（结尾斜杠不能省）；
//! - 密码用网页端「账户信息 → 安全选项」里生成的**应用密码**，不是登录密码；
//! - 远端文件落在 `<地址>/Aihub/config.json`，目录不存在时自动 MKCOL。
//!
//! ## 生效方式
//! 下载只把远端内容写回磁盘、并留一份 `.bak`。内存里的配置**不热替换**：
//! 站点 webview 是启动时按 config 建的，热替换要处理一堆「增删站点后重建 /
//! 销毁视图」的边界，收益却很低。所以下载成功后由前端提示「重启应用生效」。

use reqwest_dav::{Auth, Client, ClientBuilder, Depth};
use serde::{Deserialize, Serialize};

use crate::config::{self, Config};

/// 远端目录名：坚果云 / Nextcloud 上都会在地址下建出这个文件夹。
const REMOTE_DIR: &str = "Aihub";
/// 远端文件名。
const REMOTE_FILE: &str = "config.json";

/// 远端文件的格式标识，用来认「这是本应用写的同步文件」。
const REMOTE_FORMAT: &str = "aihub-config";
/// 远端文件结构版本。只在结构本身变化时才加，纯配置字段增减不用动它。
const REMOTE_VERSION: u32 = 1;

/// 远端文件的外壳。包一层是为了带上时间戳和来源版本 —— 以后要做
/// 「你本地比云端新」之类的冲突提示，靠 `syncedAt` 才有依据。
///
/// 内层 `config` 只含跨平台安全的公共配置，本机专属字段已在上传前剥离。
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemotePayload {
    format: String,
    version: u32,
    /// 上传时间（UTC ISO 8601）。用户手动改过文件时可能缺失，所以带 default。
    #[serde(default)]
    synced_at: String,
    /// 上传方的应用版本，排查「两端版本差太多导致字段对不上」时有用。
    #[serde(default)]
    app_version: String,
    config: Config,
}

/// 远端配置比本版新时拒绝导入，返回给用户看的理由。
///
/// 判据是内层 `config.version`（配置字段集版本），不是外壳的 `REMOTE_VERSION`：
/// 后者只在同步载荷的结构变化时才抬，加一个配置字段它纹丝不动，拿它做闸永远拦不住。
///
/// 调用点必须排在 `normalize()` **之前**。`normalize` 末尾会无条件把 `version`
/// 改写成 `CONFIG_VERSION`，先规整再比就永远相等，闸等于不存在。
///
/// 拦下来是因为这段路没有别的兜底：serde 不认识新字段时静默丢弃、不报错，
/// 一旦 `save()` 就永久没了，而 `save()` 的触发点密到「拖个标签」就够。
fn reject_if_newer(cfg: &Config) -> Option<String> {
    let mine = config::CONFIG_VERSION;
    if cfg.version <= mine {
        return None;
    }
    Some(format!(
        "云端配置来自更新的客户端（配置版本 v{}，本机 v{}）。\
         直接导入会丢掉本机不认识的新设置，请先升级 Aihub 再下载",
        cfg.version, mine
    ))
}

/// 把「本机专属」的字段清空，只留跨平台安全的公共配置。
///
/// 哪些字段为什么不能外传，见模块头「跨平台」一节。
fn strip_local_only(cfg: &mut Config) {
    cfg.window_size = None;
    cfg.last_urls.clear();
    // 删除意图绝不能外传：另一台设备会照着这个清单去删本机登录数据。
    cfg.pending_wipe.clear();
    // 键位强平台相关，各设备保留自己的；空值由下载端用本机值补回。
    cfg.hotkey.accelerator.clear();
    cfg.hotkey.action.clear();
}

/// 把远端公共配置和本机专属字段合起来。
///
/// 只在 `incoming` 上写本机值，不碰服务列表 / 布局 / 主题等公共部分。
/// 无论远端文件是否被正确剥离过，这几项一律以本机为准 —— 天然免疫旧格式。
fn merge_local_only(incoming: &mut Config, local: &Config) {
    incoming.window_size = local.window_size;
    incoming.last_urls = local.last_urls.clone();
    incoming.pending_wipe = local.pending_wipe.clone();
    incoming.hotkey.accelerator = local.hotkey.accelerator.clone();
    incoming.hotkey.action = local.hotkey.action.clone();
}

/// 读本机配置，读不出来就给一份默认值。
///
/// 下载合并时只需要本机的「专属字段」，读失败时用默认值也不会造成破坏
/// （窗口尺寸退回自适应、删除队列为空正好是更安全的方向）。
fn load_local_config() -> Config {
    std::fs::read_to_string(config::config_path())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// 一次同步操作的结果。字段名是给前端看的，别改。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 上传 / 下载成功后的补充说明（如「已下载，重启应用生效」）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl SyncResult {
    fn ok(message: impl Into<String>) -> Self {
        Self { ok: true, error: None, message: Some(message.into()) }
    }
    fn err(error: impl Into<String>) -> Self {
        Self { ok: false, error: Some(error.into()), message: None }
    }
}

/// 云端配置的元信息，供下载前展示「云端更新于何时」。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudInfo {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub synced_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// 从 reqwest_dav 的错误转储里抠出 HTTP 状态码。
///
/// 这个库的 Display 就是 Debug 的转储，形如
/// `Error { kind: "Decode", source: StatusMismatched(StatusMismatchedError { response_code: 401, .. }) }`，
/// 只能按字符串找。找不到就是连接层面失败了（DNS / 超时 / TLS），没有状态码。
fn error_code(raw: &str) -> Option<u16> {
    raw.split("response_code: ")
        .nth(1)
        .and_then(|rest| rest.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|digits| digits.parse::<u16>().ok())
}

/// 把底层错误翻成人话。
///
/// 直接把 reqwest_dav 的 Debug 转储甩到提示条上，用户看到的是几行结构体加一整段
/// HTML 错误页——等于没有提示。这里只认状态码，给一句能照着行动的说明。
fn humanize(raw: &str, action: &str) -> String {
    match error_code(raw) {
        Some(401) => "认证失败：账号或应用密码不正确".to_string(),
        Some(403) => "没有权限：请确认应用密码对该目录有读写权限".to_string(),
        // 坚果云对「父目录不存在」的 GET 返回 409 AncestorsNotFound 而不是 404。
        // 语义上它就是「这个文件还没有」，对下载来说等于从没上传过，
        // 不能报成「目录状态异常」——用户照着那句话是查不出问题的。
        Some(409) if raw.contains("AncestorsNotFound") => {
            "远端还没有配置，先在另一台设备上点一次上传".to_string()
        }
        Some(404) => "远端没有这个文件，先上传一次".to_string(),
        Some(409) => "远端目录状态异常（409），检查地址下是否已有同名文件".to_string(),
        Some(507) => "远端空间不足".to_string(),
        // 5xx 里的网关族多半不在 WebDAV 服务端，而是本地代理或中间网络
        // （实测开着系统代理时，连不通的地址会被代理换成 502）。
        Some(code @ (502 | 503 | 504)) => {
            format!("网关或代理返回错误（HTTP {code}），检查网络或代理设置")
        }
        Some(code) if code >= 500 => format!("WebDAV 服务端出错（HTTP {code}）"),
        Some(code) => format!("{action}失败（HTTP {code}）"),
        None => format!("{action}失败：连不上服务器，检查地址与网络"),
    }
}

/// 用户填写的 WebDAV 凭据。密码只在本地文件里明文存——不加密的理由：
/// 加密了密钥也得存本机，等于换汤不换药；真要防的是「配置同步把密码带上云」，
/// 分开存文件已经做到了。真要上锁以后再加 OS 凭据库。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebdavCredential {
    /// 服务器地址，如 `https://dav.jianguoyun.com/dav/`。
    pub url: String,
    /// 账号（坚果云是注册邮箱）。
    pub username: String,
    /// 应用密码（坚果云在网页端生成，不是登录密码）。
    pub password: String,
}

fn cred_path() -> std::path::PathBuf {
    config::config_dir().join("webdav.json")
}

pub fn load_credential() -> WebdavCredential {
    match std::fs::read_to_string(cred_path()) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => WebdavCredential::default(),
    }
}

fn save_credential(cred: &WebdavCredential) -> std::io::Result<()> {
    let dir = config::config_dir();
    std::fs::create_dir_all(&dir)?;
    let text = serde_json::to_string_pretty(cred)?;
    let tmp = dir.join("webdav.json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, cred_path())
}

/// 远端目录在 WebDAV 上的**相对路径**。
///
/// 这里返回的必须是相对路径，**不能是完整 URL**：reqwest_dav 内部按
/// `format!("{}/{}", host.trim_end_matches('/'), path.trim_start_matches('/'))`
/// 拼地址，塞完整 URL 进去会变成 `https://host/https://host/Aihub`，
/// 请求路径整个错掉。第一版就是因为这个，所有请求打到了不存在的路径上，
/// 而 list 的 404 又被「目录待创建」的逻辑当成成功，掩盖了问题。
///
/// 结尾的斜杠不能省：集合的规范写法以斜杠收尾，wsgidav 在不带斜杠时
/// 会把父集合算错，MKCOL 直接返 409「Parent must be an existing collection」。
fn remote_dir_path() -> String {
    format!("/{REMOTE_DIR}/")
}

/// 远端配置文件的相对路径。
fn remote_file_path() -> String {
    format!("/{REMOTE_DIR}/{REMOTE_FILE}")
}

/// 用凭据建一个 WebDAV 客户端。地址 / 账号为空直接报错，别让 reqwest 去解析空串。
fn build_client(cred: &WebdavCredential) -> Result<Client, String> {
    if cred.url.trim().is_empty() {
        return Err("请先填写服务器地址".into());
    }
    if cred.username.trim().is_empty() {
        return Err("请先填写账号".into());
    }
    let host = cred.url.trim().trim_end_matches('/').to_string();
    ClientBuilder::new()
        .set_host(host)
        .set_auth(Auth::Basic(cred.username.clone(), cred.password.clone()))
        .build()
        .map_err(|e| format!("初始化 WebDAV 客户端失败：{e}"))
}

/// 保存凭据。也做一次轻校验：地址和账号不能空。
pub fn save_credential_blocking(cred: WebdavCredential) -> Result<(), String> {
    if cred.url.trim().is_empty() {
        return Err("服务器地址不能为空".into());
    }
    if cred.username.trim().is_empty() {
        return Err("账号不能为空".into());
    }
    save_credential(&cred).map_err(|e| format!("保存凭据失败：{e}"))
}

/// 测试连接：PROPFIND 远端目录。目录不存在（404）也算「能连上」——
/// 连接好不好和目录建没建是两回事，分开报给用户更清楚。
pub async fn test_async(cred: WebdavCredential) -> SyncResult {
    let client = match build_client(&cred) {
        Ok(c) => c,
        Err(e) => return SyncResult::err(e),
    };
    match client.list(&remote_dir_path(), Depth::Number(0)).await {
        Ok(_) => SyncResult::ok("连接成功"),
        Err(err) => {
            let raw = format!("{err:?}");
            // 404 也当成功：连得上和目录建没建是两回事，首次用时目录本来就不存在。
            if error_code(&raw) == Some(404) {
                SyncResult::ok("连接成功（远端目录待首次上传时创建）")
            } else {
                SyncResult::err(humanize(&raw, "连接"))
            }
        }
    }
}

/// 读云端配置的内层结构版本。读不到（还没上传过、网络抖动、内容不是配置）
/// 返回 `None`——探测失败不该影响上传，那种情况下按「云端没有障碍」处理。
///
/// 两种历史格式都认：带外壳的 `RemotePayload`，和早期直接上传的裸 config。
async fn cloud_config_version(client: &Client) -> Option<u32> {
    let resp = client.get(&remote_file_path()).await.ok()?;
    let text = String::from_utf8(resp.bytes().await.ok()?.to_vec()).ok()?;
    match serde_json::from_str::<RemotePayload>(&text) {
        Ok(p) => Some(p.config.version),
        Err(_) => serde_json::from_str::<Config>(&text).ok().map(|c| c.version),
    }
}

/// 上传：读本地 config.json，PUT 到远端。目录不存在先 MKCOL。
pub async fn upload_async(cred: WebdavCredential) -> SyncResult {
    let client = match build_client(&cred) {
        Ok(c) => c,
        Err(e) => return SyncResult::err(e),
    };

    // 先确保目录在。MKCOL 对已存在的目录返回 405，坚果云 / Nextcloud 都这样，
    // 所以 405 / already exists 当成功，其余错误才算数。
    if let Err(err) = client.mkcol(&remote_dir_path()).await {
        let raw = format!("{err:?}");
        // 目录已存在时各服务端回的码不一样：坚果云 / Nextcloud 是 405，
        // 这里不能当失败，否则第二次上传就报错。
        if error_code(&raw) != Some(405) {
            return SyncResult::err(humanize(&raw, "创建远端目录"));
        }
    }

    // 云端如果是更新的客户端写的，这一 PUT 会把它的新字段永久抹掉——而且
    // 是没法反悔的那种，云端只剩这一份。下载被上面那道闸拦住之后，用户很可能
    // 转头点上传，所以这里也必须拦一次。
    if let Some(v) = cloud_config_version(&client).await {
        let mine = config::CONFIG_VERSION;
        if v > mine {
            return SyncResult::err(format!(
                "云端配置来自更新的客户端（配置版本 v{v}，本机 v{mine}）。\
                 上传会覆盖掉它并丢掉新设置，请先升级 Aihub 再上传"
            ));
        }
    }

    let local = match std::fs::read_to_string(config::config_path()) {
        Ok(text) => text,
        Err(e) => return SyncResult::err(format!("读取本地配置失败：{e}")),
    };

    // 反序列化一遍再剥离，而不是直接上传原始文本：
    // 那些「本机专属」字段必须真的从 JSON 里消失，不能靠字符串替换。
    let mut cfg: Config = match serde_json::from_str(&local) {
        Ok(c) => c,
        Err(e) => return SyncResult::err(format!("本地配置无法解析：{e}")),
    };
    strip_local_only(&mut cfg);

    let payload = RemotePayload {
        format: REMOTE_FORMAT.to_string(),
        version: REMOTE_VERSION,
        synced_at: crate::login::stamp_iso(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        config: cfg,
    };
    let body = match serde_json::to_string_pretty(&payload) {
        Ok(s) => s,
        Err(e) => return SyncResult::err(format!("序列化同步内容失败：{e}")),
    };

    match client.put(&remote_file_path(), body.into_bytes()).await {
        Ok(()) => SyncResult::ok("配置已上传"),
        Err(err) => SyncResult::err(humanize(&format!("{err:?}"), "上传")),
    }
}

/// 读云端配置的更新时间，供下载前的确认弹窗展示。
///
/// 只 GET 远端文件并解析 `syncedAt`，不写任何本地状态。远端没有文件时返回
/// `ok=true` 但 `synced_at=None`——前端据此只提示「先上传一次」而不报错。
pub async fn cloud_info_async(cred: WebdavCredential) -> CloudInfo {
    let client = match build_client(&cred) {
        Ok(c) => c,
        Err(e) => return CloudInfo { ok: false, synced_at: None, error: Some(e) },
    };

    let remote = match client.get(&remote_file_path()).await {
        Ok(resp) => resp,
        Err(err) => {
            let raw = format!("{err:?}");
            // 远端还没有配置不是错误，下载前提示「先上传一次」即可。
            if error_code(&raw) == Some(404) || raw.contains("AncestorsNotFound") {
                return CloudInfo { ok: true, synced_at: None, error: None };
            }
            return CloudInfo {
                ok: false,
                synced_at: None,
                error: Some(humanize(&raw, "读取云端信息")),
            };
        }
    };

    let bytes = match remote.bytes().await {
        Ok(b) => b.to_vec(),
        Err(e) => return CloudInfo { ok: false, synced_at: None, error: Some(format!("读取远端内容失败：{e}")) },
    };
    let text = match String::from_utf8(bytes) {
        Ok(t) => t,
        Err(_) => return CloudInfo { ok: false, synced_at: None, error: Some("远端文件不是有效的 UTF-8 文本".to_string()) },
    };

    let synced_at = serde_json::from_str::<RemotePayload>(&text)
        .ok()
        .map(|p| p.synced_at)
        .filter(|s| !s.is_empty());
    CloudInfo { ok: true, synced_at, error: None }
}

/// 下载：GET 远端 config.json → 校验 JSON → 备份本地 → 写回磁盘。
/// 不热替换内存配置，由前端提示重启生效。
pub async fn download_async(cred: WebdavCredential) -> SyncResult {
    let client = match build_client(&cred) {
        Ok(c) => c,
        Err(e) => return SyncResult::err(e),
    };

    let remote = match client.get(&remote_file_path()).await {
        Ok(resp) => resp,
        Err(err) => return SyncResult::err(humanize(&format!("{err:?}"), "下载")),
    };

    let bytes = match remote.bytes().await {
        Ok(b) => b.to_vec(),
        Err(e) => return SyncResult::err(format!("读取远端内容失败：{e}")),
    };
    let text = match String::from_utf8(bytes) {
        Ok(t) => t,
        Err(_) => return SyncResult::err("远端文件不是有效的 UTF-8 文本".to_string()),
    };

    // 先按带外壳的格式解析；失败再按旧的裸 config 试一次。
    // 裸格式是早期实现留下的，也兼容用户自己丢进去的 config.json。
    let (mut incoming, synced_at) = match serde_json::from_str::<RemotePayload>(&text) {
        Ok(p) => {
            if p.format != REMOTE_FORMAT {
                return SyncResult::err(format!(
                    "远端文件的格式标识是「{}」，不是本应用写出的配置",
                    p.format
                ));
            }
            (p.config, p.synced_at)
        }
        Err(_) => match serde_json::from_str::<Config>(&text) {
            Ok(c) => (c, String::new()),
            Err(err) => {
                return SyncResult::err(format!("远端内容不是有效的配置：{err}"));
            }
        },
    };

    // 必须在 normalize 之前：normalize 会把 version 改成本版的值，
    // 那之后就再也看不出这份配置是谁写的了。
    if let Some(err) = reject_if_newer(&incoming) {
        return SyncResult::err(err);
    }

    // 本机专属字段一律用本地值覆盖：远端可能没剥离过（旧格式），也可能本来
    // 就不该带这些。然后再 normalize，把坏字段自愈掉。
    let local = load_local_config();
    merge_local_only(&mut incoming, &local);
    incoming.normalize();
    // 内置站点转自定义站点时记下的目录搬迁。此刻可能还有 webview 占着目录，
    // 搬不动就跳过——下次打开那个站点重新登录，不影响配置本身。
    incoming.apply_pending_relocations();

    // 写回前把当前配置备份一份，用户改主意了还能翻回来。
    let path = config::config_path();
    if path.exists() {
        let bak = path.with_extension("json.bak");
        if let Err(err) = std::fs::copy(&path, &bak) {
            return SyncResult::err(format!("备份本地配置失败：{err}"));
        }
    }

    let pretty = match serde_json::to_string_pretty(&incoming) {
        Ok(s) => s,
        Err(err) => return SyncResult::err(format!("序列化配置失败：{err}")),
    };
    if let Err(err) = std::fs::write(&path, pretty) {
        return SyncResult::err(format!("写回配置失败：{err}"));
    }

    SyncResult::ok(if synced_at.is_empty() {
        "配置已下载，正在重启…".to_string()
    } else {
        // 只取日期部分给用户看，完整时间戳对他没意义
        let day = synced_at.get(..10).unwrap_or(&synced_at);
        format!("配置已下载（云端更新于 {day}），正在重启…")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_drops_machine_specific_fields_but_keeps_public_config() {
        let mut cfg = Config::default();
        cfg.window_size = Some(config::WindowSize { width: 1440.0, height: 900.0 });
        cfg.last_urls.insert("claude".into(), "https://claude.ai/chat/abc".into());
        cfg.pending_wipe = vec!["coze".into()];
        cfg.hotkey.accelerator = "Alt+Space".into();
        cfg.hotkey.action = "toggle".into();
        cfg.hotkey.tray = false;
        cfg.theme = "dark".into();

        strip_local_only(&mut cfg);

        assert!(cfg.window_size.is_none(), "窗口尺寸不外传");
        assert!(cfg.last_urls.is_empty(), "最后停留页面不外传");
        assert!(cfg.pending_wipe.is_empty(), "删除意图队列绝不能外传");
        assert!(cfg.hotkey.accelerator.is_empty(), "键位不外传");
        assert!(cfg.hotkey.action.is_empty(), "动作不外传");
        // 以下都是公共配置，必须原样留着
        assert!(!cfg.hotkey.tray, "行为开关要保留");
        assert_eq!(cfg.theme, "dark");
        assert!(!cfg.services.is_empty(), "站点列表要保留");
    }

    #[test]
    fn merge_takes_public_from_remote_and_machine_specific_from_local() {
        let mut local = Config::default();
        local.window_size = Some(config::WindowSize { width: 1440.0, height: 900.0 });
        local.last_urls.insert("claude".into(), "https://local.example".into());
        local.pending_wipe = vec!["coze".into()];
        local.hotkey.accelerator = "Command+Space".into();
        local.hotkey.action = "show".into();

        let mut remote = Config::default();
        remote.window_size = Some(config::WindowSize { width: 1920.0, height: 1080.0 });
        remote.hotkey.accelerator = "Alt+Space".into();
        remote.theme = "dark".into();
        remote.hotkey.tray = false;

        merge_local_only(&mut remote, &local);

        assert_eq!(remote.window_size.map(|w| w.width), Some(1440.0), "窗口尺寸取本机");
        assert_eq!(remote.last_urls.get("claude").map(String::as_str), Some("https://local.example"));
        assert_eq!(remote.pending_wipe, vec!["coze".to_string()], "删除队列取本机");
        assert_eq!(remote.hotkey.accelerator, "Command+Space", "键位取本机");
        assert_eq!(remote.hotkey.action, "show");
        // 公共配置以远端为准
        assert_eq!(remote.theme, "dark", "主题取远端");
        assert!(!remote.hotkey.tray, "行为开关取远端");
    }

    #[test]
    fn wipe_queue_never_appears_in_the_uploaded_payload() {
        // 这条是安全断言：/uploads 的 JSON 里如果还能搜到被删站点的 id，
        // 就意味着另一台设备会照着它去删自己的登录数据。
        let mut cfg = Config::default();
        cfg.pending_wipe = vec!["super-secret-service-id".into()];
        strip_local_only(&mut cfg);

        let payload = RemotePayload {
            format: REMOTE_FORMAT.to_string(),
            version: REMOTE_VERSION,
            synced_at: "2026-11-30T00:00:00.000Z".to_string(),
            app_version: "0.5.4".to_string(),
            config: cfg,
        };
        let text = serde_json::to_string(&payload).expect("应能序列化");
        assert!(
            !text.contains("super-secret-service-id"),
            "删除意图队列泄露到了远端内容里"
        );
        assert_eq!(serde_json::from_str::<RemotePayload>(&text).unwrap().config.pending_wipe.len(), 0);
    }

    #[test]
    fn payload_roundtrip_keeps_format_and_services() {
        let payload = RemotePayload {
            format: REMOTE_FORMAT.to_string(),
            version: REMOTE_VERSION,
            synced_at: "2026-11-30T12:00:00.000Z".to_string(),
            app_version: "0.5.4".to_string(),
            config: Config::default(),
        };
        let text = serde_json::to_string_pretty(&payload).unwrap();
        let back: RemotePayload = serde_json::from_str(&text).unwrap();
        assert_eq!(back.format, REMOTE_FORMAT);
        assert_eq!(back.version, REMOTE_VERSION);
        assert_eq!(back.config.services.len(), payload.config.services.len());
    }

    #[test]
    fn bare_config_is_recognised_as_legacy_not_as_payload() {
        // 早期上传的是裸 config.json，下载端要靠「外壳解析失败 → 回落裸解析」兼容。
        let bare = serde_json::to_string(&Config::default()).unwrap();
        assert!(serde_json::from_str::<RemotePayload>(&bare).is_err(), "不该被当成新格式");
        assert!(serde_json::from_str::<Config>(&bare).is_ok(), "应能按旧格式读出来");
    }

    #[test]
    fn jianguoyun_409_ancestors_not_found_reads_as_no_remote_config() {
        // 坚果云在父目录不存在时对 GET 返回 409 AncestorsNotFound，而不是 404。
        // 这个分支在真实服务上很难复现（目录建好后就删不掉了），只能用文本锁住：
        // 它必须被读成「远端还没有配置」，而不是「目录状态异常」。
        let raw = r#"reqwest_dav::Error { kind: "Decode", source: Server(ServerError { response_code: 409, exception: "AncestorsNotFound", message: "The ancestors of this location does not found" }) }"#;
        let msg = humanize(raw, "下载");
        assert!(msg.contains("远端还没有配置"), "应提示远端没有配置，实际：{msg}");
        assert!(!msg.contains("目录状态异常"), "不该误报成目录异常，实际：{msg}");
    }

    #[test]
    fn other_409_is_still_reported_as_a_real_directory_problem() {
        // 其余 409（例如 wsgidav 的「父集合必须已存在」）不能被上面那条吃掉，
        // 否则真的目录冲突会被说成「还没上传过」，反而更难排查。
        let raw = r#"reqwest_dav::Error { kind: "Decode", source: Server(ServerError { response_code: 409, exception: "Conflict", message: "Parent must be an existing collection" }) }"#;
        let msg = humanize(raw, "上传");
        assert!(msg.contains("目录状态异常"), "普通 409 仍应报目录异常，实际：{msg}");
    }

    #[test]
    fn newer_remote_config_is_refused() {
        let mut cfg = Config::default();
        cfg.version = config::CONFIG_VERSION + 1;
        let msg = reject_if_newer(&cfg).expect("更高版本必须拒绝");

        assert!(msg.contains(&format!("v{}", cfg.version)), "要说清对方是哪版：{msg}");
        assert!(
            msg.contains(&format!("v{}", config::CONFIG_VERSION)),
            "要说清本机是哪版：{msg}"
        );
        assert!(msg.contains("升级"), "要给出能执行的下一步：{msg}");
    }

    #[test]
    fn same_or_older_remote_config_is_accepted() {
        let mut cfg = Config::default();
        cfg.version = config::CONFIG_VERSION;
        assert!(reject_if_newer(&cfg).is_none(), "同版本是常态");

        cfg.version = config::CONFIG_VERSION.saturating_sub(1);
        assert!(reject_if_newer(&cfg).is_none(), "更老的配置本来就要能读进来");
    }

    /// 这道闸一挪到 `normalize()` 之后就完全失效：normalize 会把 version
    /// 无条件改成本版的值，比对永远相等。这个用例锁的就是调用顺序。
    #[test]
    fn normalize_erases_the_evidence_so_the_check_has_to_run_first() {
        let mut cfg = Config::default();
        cfg.version = config::CONFIG_VERSION + 1;
        assert!(reject_if_newer(&cfg).is_some(), "规整之前能认出来");

        cfg.normalize();
        assert!(
            reject_if_newer(&cfg).is_none(),
            "规整之后认不出了——所以下载链路里必须先查再 normalize"
        );
    }
}
