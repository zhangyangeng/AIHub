/**
 * 分屏广播的「最近发送」暂存：只存本地、有上限、只记外壳自己的发送记录。
 *
 * 不存回答和页面内容（站点自己的对话历史更全），只记问题原文、时间、当时发给了谁。
 * 存 localStorage：不跨设备、不写日志，清空就是真删掉。
 */
import { ref } from 'vue';

export interface RecentSend {
  /** 发送的原文（只留文本） */
  text: string;
  /** 发送时间（毫秒时间戳） */
  at: number;
  /** 当时发给了哪些站点 id */
  ids: string[];
}

const KEY = 'aihub.recentBroadcasts.v1';
const ENABLED_KEY = 'aihub.recentBroadcasts.enabled.v1';

/** 最多保留多少条：够翻最近一阵就够，不膨胀 */
export const MAX_RECENT = 20;

function loadEnabled(): boolean {
  try {
    return localStorage.getItem(ENABLED_KEY) !== '0';
  } catch {
    return true;
  }
}

/** 「保留最近发送」开关：默认开启。记录是明文存本机的，用户要能关掉并清掉已有内容。 */
export const recentSendsEnabled = ref(loadEnabled());

export function setRecentSendsEnabled(on: boolean) {
  recentSendsEnabled.value = on;
  try {
    localStorage.setItem(ENABLED_KEY, on ? '1' : '0');
  } catch {
    // 写不进去只影响下次启动的默认值，本次会话仍按 on 生效
  }
  if (!on) clearRecentSends();
}

/** 读本地记录；解析失败或结构不对就当空，不能让坏数据拖垮底部条 */
export function loadRecentSends(): RecentSend[] {
  if (!recentSendsEnabled.value) return [];
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter((x): x is RecentSend => !!x && typeof x.text === 'string' && x.text.length > 0)
      .map((x) => ({
        text: x.text,
        at: typeof x.at === 'number' ? x.at : 0,
        ids: Array.isArray(x.ids) ? x.ids.filter((id): id is string => typeof id === 'string') : [],
      }))
      .slice(0, MAX_RECENT);
  } catch {
    return [];
  }
}

function save(list: RecentSend[]) {
  try {
    localStorage.setItem(KEY, JSON.stringify(list));
  } catch {
    // 隐私模式/配额满时写不进去：功能降级为本次会话不记，别打断发送
  }
}

/** 记一条发送记录：同样的文本只保留最新一条，放最前，超上限截断。返回新列表。 */
export function rememberSend(text: string, ids: string[]): RecentSend[] {
  if (!recentSendsEnabled.value) return [];
  const trimmed = text.trim();
  if (!trimmed) return loadRecentSends();
  const rest = loadRecentSends().filter((x) => x.text !== trimmed);
  const next: RecentSend[] = [{ text: trimmed, at: Date.now(), ids: [...ids] }, ...rest].slice(0, MAX_RECENT);
  save(next);
  return next;
}

export function clearRecentSends() {
  try {
    localStorage.removeItem(KEY);
  } catch {
    // 同上，忽略
  }
}

/** 相对时间：刚刚 / N 分钟前 / N 小时前 / 昨天 / M月D日 */
export function formatRecentTime(at: number, now: number = Date.now()): string {
  if (!at) return '';
  const diff = Math.max(0, now - at);
  const min = Math.floor(diff / 60000);
  if (min < 1) return '刚刚';
  if (min < 60) return `${min} 分钟前`;
  const hour = Math.floor(min / 60);
  if (hour < 24) return `${hour} 小时前`;
  if (hour < 48) return '昨天';
  const d = new Date(at);
  return `${d.getMonth() + 1}月${d.getDate()}日`;
}
