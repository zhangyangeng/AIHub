// 前端与 Rust 后端的接口边界：与 src-tauri/src/commands.rs 的 #[tauri::command] 一一对应。
// 方法名或参数形状改动时，两边必须同时改。

/** 一个 AI 服务的配置 */
export interface Service {
  id: string;
  name: string;
  url: string;
  icon?: string;
  color?: string;
  custom?: boolean;
  hidden?: boolean;
  active?: boolean;
}

/** 单个标签的运行时状态（由 tab:status 事件推送） */
export interface TabStatus {
  id: string;
  loading?: boolean;
  error?: { code?: string; desc?: string } | null;
  favicon?: string;
  url?: string;
  title?: string;
  hibernated?: boolean;
}

/** 休眠设置 */
export interface HibernateConfig {
  enabled?: boolean;
  minutes?: number;
}

/** 全局快捷键配置 */
export interface HotkeyConfig {
  enabled?: boolean;
  accelerator?: string;
  pinTop?: boolean;
  tray?: boolean;
  closeToTray?: boolean;
  /** 收进后台时连 Dock 图标一起收掉（仅 macOS 生效） */
  hideDockIcon?: boolean;
  /** 这个组合此刻是否真的挂在系统热键表里（和 enabled 是两件事） */
  registered?: boolean;
  /** 最近一次注册失败的原因，成功时为空 */
  error?: string;
  presets?: { label?: string; accelerator: string; note?: string }[];
  defaultAccelerator?: string;
}

/** 更新信息 */
export interface UpdateInfo {
  status?: string;
  version?: string;
  available?: boolean;
  current?: string;
  notes?: string;
  error?: string;
}

/** 应用全局状态（getState / state:changed 返回的形状） */
export interface AppState {
  services: Service[];
  activeId: string | null;
  panes: string[];
  weights: number[];
  maxPanes: number;
  theme: string;
  hotkey: HotkeyConfig;
  version: string;
  alwaysOnTop?: boolean;
  tabBarVisible?: boolean;
  devtools?: boolean;
  /** v5：开机自启。登录后在后台启动，不显示窗口，靠唤出键或托盘唤回。 */
  autoStart?: boolean;
  hibernate?: HibernateConfig;
  userData?: string;
  update?: UpdateInfo;
}

/** 单个分屏栏位的像素矩形（坐标相对内容区左上角） */
export interface PaneRect {
  id: string;
  index: number;
  x: number;
  width: number;
  y: number;
  height: number;
}

/** 分屏布局几何（layout:changed 事件推送） */
export interface LayoutGeometry {
  panes: PaneRect[];
  dividers: { index: number; x: number; width: number; hitX?: number; hitWidth?: number }[];
  gap: number;
  minPaneWidth: number;
  top: number;
  overlay: boolean;
}

/** 分屏投放点（田字格 slotRects 的返回值） */
export interface SlotRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** 登录导出结果 */
export interface LoginExportResult {
  ok: boolean;
  file?: string;
  services?: number;
  cookies?: number;
  storages?: number;
  bytes?: number;
  skipped?: number;
  encrypted?: boolean;
  canceled?: boolean;
  error?: string;
}

/** 登录导入结果 */
export interface LoginImportResult {
  ok: boolean;
  file?: string;
  services?: { name: string; cookies: number; storages: number; failed?: number }[];
  unmatched?: { name: string }[];
  exportedAt?: string;
  encrypted?: boolean;
  needsPassword?: boolean;
  canceled?: boolean;
  error?: string;
}

/** WebDAV 凭据（与 src-tauri/src/webdav.rs 的 WebdavCredential 对应） */
export interface WebdavCredential {
  url: string;
  username: string;
  password: string;
}

/** WebDAV 同步操作结果（与 webdav.rs 的 SyncResult 对应） */
export interface WebdavSyncResult {
  ok: boolean;
  error?: string;
  message?: string;
}

/** 云端配置信息（用于下载前展示更新时间） */
export interface WebdavCloudInfo {
  ok: boolean;
  syncedAt?: string;
  error?: string;
}

/** 更新进度事件 */
export interface UpdateProgress {
  phase: 'downloading' | 'closing';
  /** 已下载字节数（downloading 阶段） */
  downloaded?: number;
  /** 总字节数，服务器没给 content-length 时为 null */
  total?: number | null;
}

/** 启动自动检查发现的新版本（update:available 事件载荷） */
export interface UpdateAvailable {
  version?: string;
  notes?: string;
}

/** 单个站点的广播可发送性探测结果 */
export interface ProbeResult {
  id: string;
  /** 这个站点的视图现在是否活着。false = 标签没打开过（视图懒建） */
  open: boolean;
  /** 页面里有没有可用来发消息的输入框 */
  sendable: boolean;
  /** 失败时的一句可读原因，成功时为空 */
  reason: string;
}

/** 单个站点的广播发送结果 */
export interface BroadcastResult {
  id: string;
  /** 这一步注入是否真的成功 */
  ok: boolean;
  /** 停在哪一步：fill 填内容 / send 点发送 / done 走完 / open 标签没开 */
  stage: string;
  /** 失败时的可读原因，成功时为空 */
  reason: string;
}

/**
 * 前端可用的全部后端接口。
 */
export interface AihubApi {
  // ---- 状态 ----
  getState: () => Promise<AppState>;
  onState: (handler: (state: AppState) => void) => () => void;
  onTabStatus: (handler: (patch: TabStatus) => void) => () => void;
  onOpenSettings: (handler: () => void) => () => void;
  onLayout: (handler: (layout: LayoutGeometry) => void) => () => void;

  // ---- 标签 ----
  activate: (id: string) => void;
  close: (id: string | null) => Promise<{ ok: boolean; error?: string }>;
  reload: (id: string | null) => void;
  reloadHard: (id: string | null) => void;
  home: (id: string | null) => void;
  devtools: (id: string) => void;
  zoom: (delta: number, id?: string) => void;

  // ---- 分屏布局 ----
  getLayout: () => Promise<LayoutGeometry>;
  setPanes: (ids: string[]) => Promise<{ ok: boolean; error?: string; state?: AppState }>;
  showSingle: (id: string) => void;
  equalize: () => void;
  focusPane: (id: string) => void;
  dragDivider: (index: number, x: number) => void;
  endDrag: (extra?: { index?: number; equalize?: boolean }) => void;

  // ---- 服务管理 ----
  addService: (input: { name: string; url: string }) => Promise<{ ok: boolean; error?: string; id?: string }>;
  updateService: (input: { id: string; name: string; url: string }) => Promise<{ ok: boolean; error?: string }>;
  removeService: (id: string, wipe: boolean) => Promise<{ ok: boolean; error?: string; state?: AppState }>;
  setServiceHidden: (id: string, hidden: boolean) => Promise<{ ok: boolean; error?: string }>;
  reorderServices: (ids: string[]) => Promise<{ ok: boolean; error?: string }>;
  resetServiceOrder: () => Promise<{ ok: boolean; changed?: boolean; error?: string }>;

  // ---- 偏好 ----
  setHibernate: (input: HibernateConfig) => Promise<{ ok: boolean; error?: string; hibernate?: HibernateConfig }>;
  setTheme: (theme: string) => Promise<{ ok: boolean; error?: string; theme?: string }>;
  setHotkey: (input: Partial<HotkeyConfig>) => Promise<{ ok: boolean; error?: string; hotkey?: HotkeyConfig }>;
  getHotkey: () => Promise<HotkeyConfig>;

  // ---- 窗口 ----
  summonWindow: () => void;
  hideWindow: () => void;
  setOverlay: (open: boolean) => void;
  setBottomInset: (inset: number) => void;
  openExternal: (url: string) => void;
  quit: () => void;

  // ---- 登录迁移 ----
  exportLogin: (password: string) => Promise<LoginExportResult>;
  importLogin: (options: { file?: string; password?: string; dryRun?: boolean }) => Promise<LoginImportResult>;

  // ---- WebDAV 配置同步 ----
  getWebdavCredential: () => Promise<WebdavCredential>;
  saveWebdavCredential: (cred: WebdavCredential) => Promise<{ ok: boolean; error?: string }>;
  webdavTest: (cred: WebdavCredential) => Promise<WebdavSyncResult>;
  webdavUpload: (cred: WebdavCredential) => Promise<WebdavSyncResult>;
  webdavDownload: (cred: WebdavCredential) => Promise<WebdavSyncResult>;
  webdavCloudInfo: (cred: WebdavCredential) => Promise<WebdavCloudInfo>;

  // ---- 更新 ----
  checkUpdate: () => Promise<UpdateInfo>;
  installUpdate: () => Promise<unknown>;

  // ---- v4 新增 ----
  setAlwaysOnTop: (on: boolean) => Promise<{ ok: boolean; error?: string; alwaysOnTop?: boolean }>;
  setTabBar: (visible: boolean) => Promise<{ ok: boolean; error?: string; tabBarVisible?: boolean }>;
  setDevtools: (on: boolean) => Promise<{ ok: boolean; error?: string; devtools?: boolean }>;
  setAutoStart: (on: boolean) => Promise<{ ok: boolean; error?: string; autoStart?: boolean }>;
  placePane: (id: string, index: number) => Promise<{ ok: boolean; error?: string }>;
  swapPanes: (a: number, b: number) => Promise<{ ok: boolean; error?: string }>;
  removePane: (index: number) => Promise<{ ok: boolean; error?: string }>;
  getVersion: () => Promise<string>;
  onUpdateProgress: (handler: (progress: UpdateProgress) => void) => () => void;
  onUpdateAvailable: (handler: (info: UpdateAvailable) => void) => () => void;

  // ---- 广播消息 ----
  probeBroadcast: (ids: string[]) => Promise<ProbeResult[]>;
  broadcastMessage: (ids: string[], message: string) => Promise<BroadcastResult[]>;
}

/** 全局类型声明：window.api 和 window.AIHUB_ICONS */
declare global {
  interface Window {
    /**
     * 标记为可选：正常业务代码一律 `import { api } from '@/api'`，
     * 不要直接读 window.api。这里保留这个字段纯粹是调试用（devtools 里敲 api.xxx），
     * 标成可选是为了让谁再写 `window.api.xxx` 时，TS 会报「可能为 undefined」，
     * 在编译期就拦住，而不是等真机才炸。
     */
    api?: AihubApi;
    __TAURI__?: Record<string, any>;
    AIHUB_ICONS?: {
      files?: Record<string, string>;
      variants?: Record<string, { dark?: string; light?: string }>;
      hosts?: Record<string, string>;
      aliases?: Record<string, string>;
    };
  }
}

export {};
