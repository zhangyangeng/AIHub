//! 广播消息：把一段话一次发到多个站点，并回传每个站点的真实结果。
//!
//! 注入脚本只依赖网页的通用规律，不针对具体站点写死选择器：输入框按
//! textarea / contenteditable / role=textbox 加关键词打分；填值绕开 React 受控
//! 组件（原型 setter + input/change）；富文本用 execCommand('insertText')；
//! 发送按钮按「距输入框的距离 + type=submit + 文案关键词」打分。
//!
//! 线程纪律同 login.rs：`eval_with_callback` 阻塞等回调，只能在非主线程跑，
//! 所以入口都是 `async fn` + `spawn_blocking`。

use std::collections::HashSet;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, LogicalPosition, Manager, Webview, Window, Wry};

use crate::views::{self, MAIN_WINDOW};
use crate::AppState;

/// 发送脚本回传的等待上限。
const EVAL_TIMEOUT: Duration = Duration::from_secs(8);
/// 探测只查 DOM、一问一答，超时要短：站点一多，按 8 秒算总时长会像卡死。
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// 探测最多问几轮。视图从隐藏恢复时首轮常拿到空 DOM，重试比误判「不支持」好。
const PROBE_ATTEMPTS: u32 = 3;

/// 单个站点的探测结果。
#[derive(Debug, Clone, Serialize)]
pub struct ProbeResult {
    pub id: String,
    /// 这个站点的视图现在是不是活着。`false` 表示标签没打开过（视图是懒建的），
    /// 前端据此把它标成「未打开」而不是「不支持」——两者对用户的意思完全不同。
    pub open: bool,
    /// 页面里有没有能用来发消息的输入框。探测失败（脚本报错、超时）统一归为
    /// false，前端据此把这个站点从默认勾选里去掉。
    pub sendable: bool,
    /// 失败时给一句能看懂的话；成功时为空。前端用来提示「为什么不支持」。
    pub reason: String,
}

/// 在一个 webview 里跑一段 JS 并拿回它的返回值（JSON 文本）。
///
/// ⚠️ 阻塞等回调——只能在非主线程调用。
fn eval_json(view: &Webview<Wry>, js: &str, timeout: Duration) -> Result<Value, String> {
    let (tx, rx) = channel();
    view.eval_with_callback(js.to_string(), move |res| {
        let _ = tx.send(res);
    })
    .map_err(|e| format!("执行脚本失败：{e}"))?;
    let raw = rx
        .recv_timeout(timeout)
        .map_err(|_| format!("页面脚本没有在 {} 秒内回传结果", timeout.as_secs()))?;
    serde_json::from_str(&raw).map_err(|e| format!("页面返回的不是 JSON（{e}）：{raw}"))
}

/// 屏幕外的位置：建视图和让脚本执行都用它，用户看不见但页面照常渲染。
const OFFSCREEN: (f64, f64) = (-32000.0, -32000.0);
/// 临时视图的尺寸。给足宽高，站点才会按桌面布局把输入框渲染出来。
const OFFSCREEN_SIZE: (f64, f64) = (1200.0, 800.0);
/// 新建视图等页面能交互的上限。慢站点首屏要好几秒，登录过有缓存才会快。
const LOAD_TIMEOUT: Duration = Duration::from_secs(15);

/// 站点没打开时，在屏幕外临时建一个视图把它拉起来。
///
/// 返回 (视图, 是不是刚建的)。视图是按可见标签懒创建的，不主动拉起来，
/// 「一次发给多个模型」就只能发给当下开着的那一两个。
fn ensure_view(app: &AppHandle, window: &Window, id: &str) -> Result<(Webview<Wry>, bool), String> {
    if let Some(view) = window.get_webview(&views::view_label(id)) {
        return Ok((view, false));
    }
    let config = app.state::<AppState>().snapshot();
    if config.get_service(id).is_none() {
        return Err("配置里没有这个站点".into());
    }
    let url = views::start_url(&config, id);
    if url.is_empty() {
        return Err("站点没有可打开的地址".into());
    }
    // 建视图会阻塞等主线程，绝不能握着 views 锁去建
    let view = views::create_view(window, id, &url, OFFSCREEN.0, OFFSCREEN.1, OFFSCREEN_SIZE.0, OFFSCREEN_SIZE.1)
        .map_err(|e| format!("打开站点失败：{e}"))?;
    if let Ok(mut mgr) = app.state::<AppState>().views.lock() {
        mgr.register(id);
        mgr.touch(id);
    }
    Ok((view, true))
}

/// 等新拉起来的页面能交互：每 400ms 探一次，出现输入框就走。
///
/// 页面已经加载完、却一个候选框都没有（未登录、停在引导页）时，多等两秒就放弃，
/// 让发送那一步去报真实原因，而不是把线程干等到超时。
fn wait_ready(view: &Webview<Wry>, deadline: Duration) {
    if deadline.is_zero() {
        return;
    }
    let started = Instant::now();
    let mut idle_since: Option<Instant> = None;
    loop {
        let v = eval_json(view, &probe_script(), PROBE_TIMEOUT).unwrap_or(Value::Null);
        if v.get("sendable").and_then(Value::as_bool) == Some(true) {
            return;
        }
        let ready = v.get("ready").and_then(Value::as_str).unwrap_or("");
        let boxes = v.get("boxes").and_then(Value::as_u64).unwrap_or(0);
        if ready == "complete" && boxes == 0 {
            match idle_since {
                Some(t) if t.elapsed() >= Duration::from_secs(2) => return,
                None => idle_since = Some(Instant::now()),
                _ => {}
            }
        } else {
            idle_since = None;
        }
        if started.elapsed() >= deadline {
            return;
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

/// 让视图能被脚本驱动。面板打开时站点视图是 `hide()` 状态，而隐藏的 webview
/// 在 WebView2 上会被降频甚至挂起，脚本可能跑不完。挪到屏幕外再 `show()`：
/// 可见但不挡界面，脚本照常执行。只在让位状态下挪，视图正常可见时不动。
fn ensure_scriptable(app: &AppHandle, view: &Webview<Wry>) {
    let overlay = app
        .state::<AppState>()
        .views
        .lock()
        .map(|m| m.overlay_open)
        .unwrap_or(false);
    if overlay {
        let _ = view.set_position(LogicalPosition::new(OFFSCREEN.0, OFFSCREEN.1));
        let _ = view.show();
    }
}

/// 探测脚本：只回答「这个页面能不能发消息」，不碰任何站点状态。
///
/// 和实发共用 `PICK_INPUT_FN` 的识别逻辑，避免两边漂移。除 `sendable` 外多带几个
/// 诊断字段（地址、加载状态、候选数量、最高分），失败时能把「没加载完」和
/// 「页面里真没有聊天框」区分开，否则只能看到一句笼统的失败原因。
const PROBE_JS_TEMPLATE: &str = r#"(() => {
  try {
    {PICK_INPUT_FN}
    const el = pickInput();
    const all = document.querySelectorAll('textarea, [contenteditable], [role="textbox"]');
    const texts = document.querySelectorAll('textarea');
    const edits = document.querySelectorAll('[contenteditable="true"], [contenteditable=""], [contenteditable="plaintext-only"]');
    return {
      sendable: !!el,
      url: location.href,
      ready: document.readyState,
      boxes: all.length,
      textareas: texts.length,
      editables: edits.length,
    };
  } catch (err) {
    return { sendable: false, url: location.href, ready: 'error', boxes: 0, textareas: 0, editables: 0, error: String(err) };
  }
})()"#;

fn probe_script() -> String {
    PROBE_JS_TEMPLATE.replace("{PICK_INPUT_FN}", PICK_INPUT_FN)
}

/// 探测单个站点是否可发送。站点没开（休眠 / 被收起）时读不到页面结构，直接判 false。
///
/// 会重试几轮：站点视图长期处于隐藏状态，刚唤回来时页面的 DOM 常常还没恢复，
/// 首轮拿到空结果不能当成「不支持」。页面已加载完且确实没有候选时早退，不白等。
fn probe_one(app: &AppHandle, window: &Window, id: &str) -> ProbeResult {
    let Some(view) = window.get_webview(&views::view_label(id)) else {
        return ProbeResult { id: id.to_string(), open: false, sendable: false, reason: "未打开".to_string() };
    };
    ensure_scriptable(app, &view);

    let mut reason = String::from("页面里没找到可用的输入框");
    for attempt in 0..PROBE_ATTEMPTS {
        match eval_json(&view, &probe_script(), PROBE_TIMEOUT) {
            Ok(v) => {
                if v.get("sendable").and_then(Value::as_bool) == Some(true) {
                    return ProbeResult { id: id.to_string(), open: true, sendable: true, reason: String::new() };
                }
                reason = describe_probe(&v);
                // 页面已经加载完、里面一个候选都没有：再问也是这个答案，早退省时间
                let ready = v.get("ready").and_then(Value::as_str).unwrap_or("");
                let boxes = v.get("boxes").and_then(Value::as_u64).unwrap_or(0);
                if ready == "complete" && boxes == 0 {
                    break;
                }
            }
            Err(err) => reason = err,
        }
        if attempt + 1 < PROBE_ATTEMPTS {
            std::thread::sleep(Duration::from_millis(300));
        }
    }
    ProbeResult { id: id.to_string(), open: true, sendable: false, reason }
}

/// 把探测脚本带回来的诊断字段拼成一句能定位问题的原因。
fn describe_probe(v: &Value) -> String {
    if let Some(err) = v.get("error").and_then(Value::as_str) {
        return format!("页面脚本报错：{err}");
    }
    let url = v.get("url").and_then(Value::as_str).unwrap_or("");
    let host = url
        .split("://")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .unwrap_or(url);
    let host = if host.is_empty() { "页面" } else { host };
    let ready = v.get("ready").and_then(Value::as_str).unwrap_or("");
    let boxes = v.get("boxes").and_then(Value::as_u64).unwrap_or(0);
    if ready != "complete" {
        return format!("{host} 还没加载完，稍后重试");
    }
    if boxes == 0 {
        return format!("{host} 页面里没有输入框，可能未登录或不在聊天页");
    }
    format!("{host} 有 {boxes} 个候选框，但都不像聊天输入框")
}

/// 并发探测一批站点能不能发消息。
///
/// 站点之间没有依赖，各起一个线程并行问；结果按输入顺序收集回来，
/// 前端按 id 对齐即可，顺序不影响。
#[tauri::command]
pub async fn probe_broadcast(app: AppHandle, ids: Vec<String>) -> Vec<ProbeResult> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(window) = app.get_window(MAIN_WINDOW) else {
            return ids.into_iter().map(|id| ProbeResult { id, open: false, sendable: false, reason: "窗口不存在".to_string() }).collect();
        };
        let mut handles = Vec::with_capacity(ids.len());
        for id in ids {
            let window = window.clone();
            let app = app.clone();
            handles.push(std::thread::spawn(move || probe_one(&app, &window, &id)));
        }
        handles.into_iter().map(|h| h.join().unwrap_or_else(|_| ProbeResult { id: String::new(), open: false, sendable: false, reason: "探测线程异常退出".to_string() })).collect()
    })
    .await
    .unwrap_or_else(|e| vec![ProbeResult { id: String::new(), open: false, sendable: false, reason: format!("探测任务异常退出：{e}") }])
}

/// 单个站点的广播结果。
#[derive(Debug, Clone, Serialize)]
pub struct BroadcastResult {
    pub id: String,
    /// 这一步注入是否真的成功。每一步脚本自己返回真假，前端能分辨
    /// 「没填进去」和「没点发送」，不把「排上队」当成功。
    pub ok: bool,
    /// 停在哪一步：`fill` 填内容、`send` 点发送、`done` 走完。
    pub stage: String,
    /// 失败时的一句可读原因，成功时为空。
    pub reason: String,
}

/// 输入框识别与打分的共用片段。预检和实发必须用同一套逻辑，
/// 否则会出现「预检说能发、真发时找不到框」的错位。
const PICK_INPUT_FN: &str = r#"
  // 只判「样式上明确不让看」，不判 offsetParent / getClientRects：探测和发送时
  // 站点视图是隐藏或挪到屏幕外的，此时元素常常取不到 layout box，按它扣分会把
  // 真正的输入框一起判掉。富文本输入框（contenteditable）本身就是主流形态，
  // 权重给到能独立过线，否则豆包这类只有 8 分、永远够不到门槛。
  const styleHidden = (el) => {
    if (el.hidden) return true;
    const cs = getComputedStyle(el);
    return cs.display === 'none' || cs.visibility === 'hidden';
  };
  const score = (el) => {
    let s = 0;
    const tag = (el.tagName || '').toLowerCase();
    if (tag === 'textarea') s += 10;
    if (el.isContentEditable) s += 10;
    if (tag === 'input' && (el.type || '').toLowerCase() === 'text') s += 5;
    if (el.getAttribute && el.getAttribute('role') === 'textbox') s += 6;
    const attrs = ['placeholder', 'aria-label', 'title', 'data-placeholder', 'data-testid', 'name', 'id', 'class'];
    let hint = '';
    for (const a of attrs) hint += ' ' + ((el.getAttribute && el.getAttribute(a)) || '');
    if (/输入|提问|发消息|发送|消息|问|prompt|message|chat|ask|reply|type|send|command|editor/.test(hint.toLowerCase())) s += 5;
    const r = el.getBoundingClientRect();
    if (r.width > 0 && r.width * r.height > 4000) s += 2;
    return s;
  };
  const pickInput = () => {
    const list = [];
    document.querySelectorAll('textarea, [contenteditable], [role="textbox"], input[type="text"]').forEach((el) => {
      if (el.getAttribute && el.getAttribute('contenteditable') === 'false') return;
      if (styleHidden(el)) return;
      list.push({ el, s: score(el) });
    });
    list.sort((a, b) => b.s - a.s);
    return list.length && list[0].s >= 10 ? list[0].el : null;
  };
  // 填内容时把实际用的输入框存到 window，之后点发送、验证、补回车都认这同一个。
  // 不重新挑：页面可能有别的候选框（隐藏镜像框、编辑辅助框），重挑会挑错，
  // 拿错框的残留文字当「输入框没清空」，消息发出去了也报未确认。
  const targetInput = () => {
    const saved = window.__aihub_bcast_input;
    if (saved && saved.isConnected) return saved;
    return pickInput();
  };
"#;

/// 填内容的脚本。消息用 JSON 字面量注入，天然带转义，不会被引号或换行打断。
///
/// `el.value = x` 会被 React 的 value 劫持吞掉，改调原型 setter 再派发
/// `input` / `change`。富文本编辑器分两路：Slate / Lexical 只从 `beforeinput`
/// 收编辑（Chrome 的 `execCommand` 不派发它），先派发可取消的合成 `beforeinput`，
/// 编辑器 `preventDefault()` 接管就等它更新模型；不接管才走 `execCommand` / DOM 兜底。
fn fill_script(msg_json: &str) -> String {
    format!(
        r#"(() => {{
  try {{
    const MSG = {msg_json};
    {PICK_INPUT_FN}
    const el = pickInput();
    if (!el) return {{ ok: false, stage: 'fill', reason: '页面里没找到输入框' }};
    window.__aihub_bcast_input = el;
    const fire = (type) => el.dispatchEvent(new MouseEvent(type, {{ bubbles: true, cancelable: true, view: window }}));
    // 富文本编辑器多靠 mousedown 激活编辑态，只 focus 不一定让它认后续输入
    fire('mousedown');
    fire('mouseup');
    fire('click');
    el.focus();
    const tag = (el.tagName || '').toLowerCase();
    if (tag === 'textarea' || tag === 'input') {{
      const proto = tag === 'textarea' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
      const setter = Object.getOwnPropertyDescriptor(proto, 'value').set;
      if (!setter) return {{ ok: false, stage: 'fill', reason: '拿不到 value setter' }};
      setter.call(el, MSG);
      el.dispatchEvent(new Event('input', {{ bubbles: true }}));
      el.dispatchEvent(new Event('change', {{ bubbles: true }}));
      return {{ ok: true, stage: 'fill', reason: '' }};
    }}
    // 光标放进编辑区内部，尽量落到最后一个文本节点里
    const sel = window.getSelection ? window.getSelection() : null;
    if (sel) {{
      const range = document.createRange();
      let node = el;
      while (node.lastChild) node = node.lastChild;
      if (node.nodeType === 3) {{
        range.setStart(node, node.nodeValue.length);
      }} else {{
        range.selectNodeContents(el);
        range.collapse(false);
      }}
      range.collapse(false);
      sel.removeAllRanges();
      sel.addRange(range);
    }}
    // Slate / Lexical 只认 beforeinput；编辑器接管会 preventDefault，
    // 此后不能再碰 DOM，否则它下次渲染会把状态和 DOM 弄拧
    const before = new InputEvent('beforeinput', {{
      inputType: 'insertText',
      data: MSG,
      bubbles: true,
      cancelable: true,
      composed: true,
    }});
    if (!el.dispatchEvent(before)) {{
      return {{ ok: true, stage: 'fill', reason: '' }};
    }}
    let inserted = false;
    try {{ inserted = document.execCommand('insertText', false, MSG); }} catch (e) {{ inserted = false; }}
    const norm = (s) => (s || '').replace(/\s+/g, ' ').trim();
    if (inserted && norm(el.textContent).indexOf(norm(MSG)) >= 0) {{
      return {{ ok: true, stage: 'fill', reason: '' }};
    }}
    // 编辑器都不认时兜底写 DOM + 补原生 input（普通 contenteditable 够用）
    el.textContent = MSG;
    el.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: 'insertText', data: MSG }}));
    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
    return {{ ok: true, stage: 'fill', reason: '' }};
  }} catch (err) {{
    return {{ ok: false, stage: 'fill', reason: String(err) }};
  }}
}})()"#
    )
}

/// 点发送的脚本。发送按钮按「离输入框右下角的距离」打分，再给 `type=submit`
/// 和文案关键词（send / 发送 / arrow-up / paper-plane）加分，取最近的那个。
///
/// 视图隐藏时按钮可能全都取不到 layout box，距离全为 0 就失去了区分度；
/// 这种情况退回「按文案关键词挑一个」，否则会一个按钮都点不到。
const SEND_JS_TEMPLATE: &str = r#"(() => {
  try {
    {PICK_INPUT_FN}
    const input = targetInput();
    if (!input) return { ok: false, stage: 'send', reason: '输入框不见了' };
    const rect = input.getBoundingClientRect();
    const SEND_RE = /send|发送|提交|arrow-up|paper-plane|submit/i;
    const labelOf = (b) => ((b.getAttribute && b.getAttribute('aria-label')) || '') + ' ' +
      ((b.getAttribute && b.getAttribute('title')) || '') + ' ' +
      ((b.getAttribute && b.getAttribute('data-testid')) || '') + ' ' +
      (typeof b.className === 'string' ? b.className : '') + ' ' + (b.textContent || '');
    const btns = Array.from(document.querySelectorAll('button, [role="button"], input[type="submit"]'))
      .filter((b) => !b.disabled && !styleHidden(b));

    let best = null;
    let bestScore = Infinity;
    for (const b of btns) {
      const r = b.getBoundingClientRect();
      if (r.width === 0 || r.height === 0) continue;
      let s = Math.abs(r.left - rect.right) + Math.abs(r.top - rect.bottom);
      if ((b.type || '').toLowerCase() === 'submit') s -= 1000;
      if (SEND_RE.test(labelOf(b))) s -= 500;
      if (s < bestScore) { bestScore = s; best = b; }
    }
    if (!best) {
      best = btns.find((b) => SEND_RE.test(labelOf(b))) || null;
      // 走的是关键词兜底，没有距离分数，别再拿分数阈值把它拦掉
      if (best) bestScore = 0;
    }
    if (!best || bestScore > 3000) return { ok: false, stage: 'send', reason: '没找到可点的发送按钮' };
    // React 的 onClick 走事件委托，`el.click()` 这种合成点击有时不被当回事。
    // 派发完整的鼠标事件序列，让它和真实用户点击走同一条路。
    const fire = (type) => best.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true, view: window }));
    fire('mousedown');
    fire('mouseup');
    fire('click');
    return { ok: true, stage: 'send', reason: '' };
  } catch (err) {
    return { ok: false, stage: 'send', reason: String(err) };
  }
})()"#;

/// 把共用的输入框识别片段拼进发送脚本（占位符替换，避免转义整段花括号）。
fn send_script() -> String {
    SEND_JS_TEMPLATE.replace("{PICK_INPUT_FN}", PICK_INPUT_FN)
}

/// 按钮点了没反应时的兜底：在输入框上按回车。多数聊天站点支持 Enter 发送。
const ENTER_JS_TEMPLATE: &str = r#"(() => {
  try {
    {PICK_INPUT_FN}
    const el = targetInput();
    if (!el) return { ok: false, reason: '输入框不见了' };
    el.focus();
    const make = (kind) => {
      const ev = new KeyboardEvent(kind, { key: 'Enter', code: 'Enter', bubbles: true, cancelable: true });
      // keyCode / which 不属于标准构造函数字段，部分站点仍在读
      try { Object.defineProperty(ev, 'keyCode', { get: () => 13 }); } catch (e) {}
      try { Object.defineProperty(ev, 'which', { get: () => 13 }); } catch (e) {}
      return ev;
    };
    el.dispatchEvent(make('keydown'));
    el.dispatchEvent(make('keypress'));
    el.dispatchEvent(make('keyup'));
    return { ok: true };
  } catch (err) {
    return { ok: false, reason: String(err) };
  }
})()"#;

fn enter_script() -> String {
    ENTER_JS_TEMPLATE.replace("{PICK_INPUT_FN}", PICK_INPUT_FN)
}

/// 发送后验证：点完按钮等一小会儿，看输入框是否已经被清空。
///
/// 几乎所有聊天站点在消息真正发出去之后都会清空输入框，所以「输入框空了」
/// 是「真的发出去了」最通用的代理信号——比「我点了一下按钮」可信得多。
/// 富文本框清空后通常仍留着 `<p><br></p>` 之类的占位节点，有的编辑器还会塞
/// 零宽字符（ZWSP / ZWJ / BOM）维持光标位置，这些都不算内容，判断前先剥掉。
/// 另外 Slate / Lexical 这类编辑器会把 placeholder 也渲染成输入框里的真实节点
/// （如 `[data-slate-placeholder]`），直接读 textContent 会把「向千问提问」这种
/// 占位文案当成残留内容，发出去了也报未确认——读文字时要跳过占位节点。
const VERIFY_JS_TEMPLATE: &str = r#"(() => {
  try {
    {PICK_INPUT_FN}
    const el = targetInput();
    if (!el) return { sent: false, reason: '输入框不见了，无法确认' };
    const isPlaceholderNode = (node) => {
      if (node.getAttribute('data-slate-placeholder') !== null) return true;
      if (node.hasAttribute('data-placeholder')) return true;
      if (node.getAttribute('aria-hidden') === 'true') return true;
      if (node.getAttribute('contenteditable') === 'false') return true;
      const cls = typeof node.className === 'string' ? node.className : '';
      return /(^|[\s_-])placeholder([\s_-]|$)/i.test(cls);
    };
    const visibleText = (root) => {
      const parts = [];
      const walk = (n) => {
        for (const c of n.childNodes) {
          if (c.nodeType === 3) { parts.push(c.nodeValue || ''); continue; }
          if (c.nodeType !== 1) continue;
          if (isPlaceholderNode(c)) continue;
          walk(c);
        }
      };
      walk(root);
      return parts.join('');
    };
    const raw = el.value != null ? el.value : visibleText(el);
    // 零宽字符不算内容：编辑器清空后常用它们占住光标位
    const text = raw.replace(/[\u200B-\u200D\uFEFF\u2060]/g, '').replace(/\s+/g, ' ').trim();
    if (text.length === 0) return { sent: true, reason: '' };
    const preview = text.length > 12 ? text.slice(0, 12) + '…' : text;
    const tag = (el.tagName || '').toLowerCase();
    return { sent: false, reason: `输入框里还有内容「${preview}」（${tag}），可能没发出去` };
  } catch (err) {
    return { sent: false, reason: String(err) };
  }
})()"#;

fn verify_script() -> String {
    VERIFY_JS_TEMPLATE.replace("{PICK_INPUT_FN}", PICK_INPUT_FN)
}

/// 把注入结果里的 ok / reason 读出来。
fn read_result(v: &Value, reason_fallback: &str) -> (bool, String) {
    let ok = v.get("ok").and_then(Value::as_bool).unwrap_or(false);
    let reason = v
        .get("reason")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| if ok { String::new() } else { reason_fallback.to_string() });
    (ok, reason)
}

/// 给单个站点广播一条消息：先填、等按钮解禁、再点发送。
///
/// `wait` 是等页面就绪的上限：刚拉起来的视图要传实际时长，已经在跑的传 0
/// （页面早就可交互了，不必再探一轮）。
///
/// 填完要等一下：受控组件的发送按钮常在输入框有值后才从 disabled 变可用，
/// 而 React 更新状态要一个事件循环。
fn broadcast_one(app: &AppHandle, window: &Window, id: &str, msg_json: &str, wait: Duration) -> BroadcastResult {
    let view = match ensure_view(app, window, id) {
        Ok((v, _)) => v,
        Err(err) => return BroadcastResult { id: id.to_string(), ok: false, stage: "open".into(), reason: err },
    };
    wait_ready(&view, wait);
    ensure_scriptable(app, &view);

    let fill_js = fill_script(msg_json);
    match eval_json(&view, &fill_js, EVAL_TIMEOUT) {
        Ok(v) => {
            let (ok, reason) = read_result(&v, "填内容失败");
            if !ok {
                return BroadcastResult { id: id.to_string(), ok: false, stage: "fill".into(), reason };
            }
        }
        Err(err) => return BroadcastResult { id: id.to_string(), ok: false, stage: "fill".into(), reason: err },
    }

    std::thread::sleep(Duration::from_millis(180));

    match eval_json(&view, &send_script(), EVAL_TIMEOUT) {
        Ok(v) => {
            let (clicked, reason) = read_result(&v, "点发送失败");
            if !clicked {
                return BroadcastResult { id: id.to_string(), ok: false, stage: "send".into(), reason };
            }
        }
        Err(err) => return BroadcastResult { id: id.to_string(), ok: false, stage: "send".into(), reason: err },
    }

    // 点完等页面把消息清走，再回来看输入框是不是真空了。空了才敢报「已发送」，
    // 否则「点到了按钮」和「消息真发出去了」之间还有一层没验证。
    // 轮询而不是只看 400ms 那一瞬：有的站点先提交、等请求回来才清空输入框，
    // 只看一眼会把已经发出去的消息判成未确认。
    let mut reason = String::new();
    if wait_cleared(&view, 6, &mut reason) {
        return BroadcastResult { id: id.to_string(), ok: true, stage: "done".into(), reason: String::new() };
    }

    // 按钮点了没被站点认：补一次回车发送，许多聊天站点只监听输入框的 Enter。
    if eval_json(&view, &enter_script(), EVAL_TIMEOUT).is_ok() {
        let mut after = String::new();
        if wait_cleared(&view, 5, &mut after) {
            return BroadcastResult { id: id.to_string(), ok: true, stage: "done".into(), reason: String::new() };
        }
    }

    let reason = if reason.is_empty() { "消息似乎没发出去".to_string() } else { reason };
    BroadcastResult { id: id.to_string(), ok: false, stage: "verify".into(), reason }
}

/// 隔一小会儿查一次输入框是否清空，最多查 `tries` 轮（每轮 300ms）。
///
/// 一旦确认清空立刻返回 true；全部没清空则把最后一轮的残留原因写回 `reason`。
fn wait_cleared(view: &Webview<Wry>, tries: u32, reason: &mut String) -> bool {
    for _ in 0..tries {
        std::thread::sleep(Duration::from_millis(300));
        match check_sent(view) {
            Ok((true, _)) => return true,
            Ok((false, why)) => *reason = why,
            Err(err) => *reason = err,
        }
    }
    false
}

/// 回读发送后的页面状态：输入框清空才算真发出去了。
fn check_sent(view: &Webview<Wry>) -> Result<(bool, String), String> {
    let v = eval_json(view, &verify_script(), EVAL_TIMEOUT)?;
    let sent = v.get("sent").and_then(Value::as_bool).unwrap_or(false);
    let reason = v
        .get("reason")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_default();
    Ok((sent, reason))
}

/// 把一条消息发到多个站点，回传每个站点的真实结果。
///
/// 分两段：先把没打开的站点逐个拉起来（建 webview 会阻塞等主线程，串行做既稳
/// 又快），再把消息并发注入各自页面。「同时发」是第二段的事，第一段只是准备。
#[tauri::command]
pub async fn broadcast_message(app: AppHandle, ids: Vec<String>, message: String) -> Vec<BroadcastResult> {
    let msg_json = serde_json::to_string(&message).unwrap_or_else(|_| "\"\"".to_string());
    tauri::async_runtime::spawn_blocking(move || {
        let Some(window) = app.get_window(MAIN_WINDOW) else {
            return ids.into_iter().map(|id| BroadcastResult { id, ok: false, stage: "open".into(), reason: "窗口不存在".into() }).collect();
        };

        // 第一段：确保每个目标都有视图，记下哪些是刚建的（它们还在加载，发送前要等）
        let mut fresh = HashSet::new();
        let mut early = Vec::new();
        for id in &ids {
            match ensure_view(&app, &window, id) {
                Ok((_, true)) => {
                    fresh.insert(id.clone());
                }
                Ok((_, false)) => {}
                Err(reason) => early.push(BroadcastResult { id: id.clone(), ok: false, stage: "open".into(), reason }),
            }
        }

        // 第二段：并发注入
        let mut handles = Vec::with_capacity(ids.len());
        for id in ids {
            if early.iter().any(|r| r.id == id) {
                continue;
            }
            let window = window.clone();
            let app = app.clone();
            let msg = msg_json.clone();
            let wait = if fresh.contains(&id) { LOAD_TIMEOUT } else { Duration::ZERO };
            handles.push(std::thread::spawn(move || broadcast_one(&app, &window, &id, &msg, wait)));
        }
        let mut out: Vec<BroadcastResult> = handles
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|_| BroadcastResult { id: String::new(), ok: false, stage: "send".into(), reason: "发送线程异常退出".into() }))
            .collect();
        out.extend(early);
        out
    })
    .await
    .unwrap_or_else(|e| vec![BroadcastResult { id: String::new(), ok: false, stage: "send".into(), reason: format!("发送任务异常退出：{e}") }])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_have_no_leftover_placeholder() {
        // 占位符替换漏了就是脚本里留一句 `{PICK_INPUT_FN}`，语法错误、运行时才炸
        for js in [probe_script(), send_script(), verify_script(), enter_script()] {
            assert!(!js.contains("{PICK_INPUT_FN}"), "占位符没替换：{js}");
            assert!(js.contains("const pickInput"), "识别逻辑没拼进来");
        }
    }

    #[test]
    fn verify_script_only_judges_by_text_not_placeholder_nodes() {
        // 富文本清空后仍可能留 <p><br></p>，按子节点判会把真发出误判成未发送
        let js = verify_script();
        assert!(js.contains("sent"), "验证脚本没返回 sent 字段");
        assert!(js.contains("text.length === 0"), "验证脚本没按文字判断是否清空");
        assert!(!js.contains("querySelector('*')"), "别把占位节点当成还有内容");
    }

    #[test]
    fn verify_follows_the_same_input_that_was_filled() {
        // 验证阶段必须认填内容时实际用的那个框；重新 pickInput 可能在页面上挑到
        // 隐藏镜像框/编辑辅助框，拿它的残留文字当「没清空」，发出去了也误报
        let fill = fill_script("\"你好\"");
        assert!(fill.contains("window.__aihub_bcast_input = el"), "填内容时应记下目标输入框");
        for js in [send_script(), verify_script(), enter_script()] {
            assert!(js.contains("const targetInput"), "缺少 targetInput 辅助函数");
            assert!(js.contains("targetInput()"), "应通过 targetInput 取框，而不是重新 pickInput");
        }
        assert!(!verify_script().contains("const el = pickInput()"), "验证不能重新挑框");
    }

    #[test]
    fn verify_ignores_zero_width_placeholders() {
        // 编辑器清空后常留零宽字符（ZWSP \u200B / BOM \uFEFF）占光标位，trim 去不掉，
        // 不剥掉会把真发出误判成「输入框里还有内容」
        let js = verify_script();
        assert!(js.contains(r"[\u200B-\u200D\uFEFF\u2060]"), "没有剥零宽字符");
        assert!(js.contains("replace(/\\s+/g, ' ')"), "空白也没归一化");
    }

    #[test]
    fn verify_ignores_placeholder_nodes_inside_the_editor() {
        // Slate / Lexical 把 placeholder 渲染成编辑器里的真实节点（如千问的
        // <span data-slate-placeholder>向千问提问</span>），直接读 textContent
        // 会把占位文案当成残留内容，消息发出去也报「发送未确认」
        let js = verify_script();
        assert!(js.contains("data-slate-placeholder"), "没跳过 Slate 占位节点");
        assert!(js.contains("isPlaceholderNode"), "缺少占位节点判断");
        assert!(js.contains("visibleText(el)"), "应读过滤后的文字而不是 textContent");
        assert!(!js.contains("el.textContent || ''"), "不能再直接读 textContent");
    }

    #[test]
    fn fill_script_scopes_selection_into_the_editor() {
        // 全局 selectAll 选到整页，编辑器状态不同步，发送时会被当成空内容
        let js = fill_script("\"你好\"");
        assert!(!js.contains("execCommand('selectAll'"), "不能再用全局 selectAll");
        assert!(js.contains("selectNodeContents") || js.contains("setStart"), "选区应落在编辑区内部");
    }

    #[test]
    fn fill_script_dispatches_beforeinput_before_dom_fallback() {
        // Slate / Lexical 只从 beforeinput 更新模型；Chrome 的 execCommand 不派发它。
        // 必须先在编辑器上派发可取消的 beforeinput，编辑器接管（preventDefault）时
        // 不能再去写 DOM，否则模型和 DOM 对不上、发送被当成空内容。
        let js = fill_script("\"你好\"");
        let before_pos = js.find("new InputEvent('beforeinput'").expect("没有派发 beforeinput");
        let exec_pos = js.find("execCommand('insertText'").expect("没有 execCommand 兜底");
        assert!(before_pos < exec_pos, "beforeinput 要先于 execCommand");
        assert!(js.contains("cancelable: true"), "beforeinput 必须可取消");
        assert!(js.contains("!el.dispatchEvent(before)"), "编辑器接管时应早退，不再写 DOM");
    }

    #[test]
    fn fill_script_keeps_message_on_one_line() {
        // 消息里的换行必须转义成 \n 两个字符，否则会把 `const MSG = "...` 断成两行，
        // 整个脚本在浏览器里语法出错——而 Rust 这边编译期一点感觉都没有。
        let msg = "第一行\n第二行";
        let json = serde_json::to_string(msg).unwrap();
        let js = fill_script(&json);
        let msg_line = js
            .lines()
            .find(|l| l.trim_start().starts_with("const MSG ="))
            .expect("脚本里没有 MSG 赋值行");
        assert!(msg_line.contains("\\n"), "换行没有被转义：{msg_line}");
        assert!(msg_line.trim_end().ends_with(';'), "MSG 赋值被断了行：{msg_line}");
    }

    #[test]
    fn fill_script_survives_quotes_and_backslashes() {
        // 引号和反斜杠同理：交给 serde_json 转义，别自己拼字符串
        let msg = "他说 \"你好\"，路径 C:\\temp\\ 结束";
        let json = serde_json::to_string(msg).unwrap();
        let js = fill_script(&json);
        assert!(js.contains("\\\"你好\\\""), "双引号没转义");
        assert!(js.contains("C:\\\\temp\\\\"), "反斜杠没转义");
    }
}
