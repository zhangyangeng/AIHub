<script setup lang="ts">
// 底部广播输入条：分屏时常驻在外壳最下面，一条消息发给当前分屏的所有站点。
//
// 不再做「收起/展开」：分屏时输入框一直摆着，省掉一次点击，也避免高度变化把
// 站点视图挤来挤去。历史面板展开时底栏只往上长一条（单行横向条），站点视图
// 通过 set_bottom_inset 让出同样的高度——面板是底栏的一部分，不会被原生层盖住。
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue';
import { useAppStore } from '@/stores/app';
import { useLayoutStore } from '@/stores/layout';
import { api } from '@/api';
import type { BroadcastResult, ProbeResult } from '@/api/types';
import {
  loadRecentSends,
  rememberSend,
  clearRecentSends,
  formatRecentTime,
  recentSendsEnabled,
  type RecentSend,
} from '@/utils/recentSends';

const appStore = useAppStore();
const layoutStore = useLayoutStore();

/** 底部条只在分屏时出现：单栏时页面自带输入框，用不着它。
 *  分屏判据用 appStore.panes（字符串 id 数组，TabBar 同源），
 *  不用 layoutStore.panes——那套是带坐标的 PaneRect 对象数组，语义不同。 */
const visible = computed(() => appStore.panes.length > 1);

const message = ref('');
const sending = ref(false);
const probing = ref(false);
const probes = ref<Record<string, ProbeResult>>({});
const results = ref<Record<string, BroadcastResult>>({});

/** 最近发送：本地暂存，只记原文 + 时间 + 发给了谁，供 ↑ 召回和列表回填 */
const history = ref<RecentSend[]>(loadRecentSends());
const showHistory = ref(false);
/** 当前回填到第几条（-1 表示没在翻历史）；只用来判断连续按 ↑ 该往哪翻 */
const recallIndex = ref(-1);
const barEl = ref<HTMLElement | null>(null);
const panelEl = ref<HTMLElement | null>(null);
/** 历史条的高度：历史条是底栏自己向上长出来的一块，底栏高度和站点让位都按它算 */
const panelHeight = ref(0);
const inputEl = ref<HTMLInputElement | null>(null);
/** 分屏里的站点（按 panes 顺序，保证圆点顺序和栏位一致） */
const paneServices = computed(() =>
  appStore.panes
    .map((id) => appStore.services.find((s) => s.id === id))
    .filter((s): s is NonNullable<typeof s> => !!s),
);

const canSend = computed(() => message.value.trim().length > 0 && paneServices.value.length > 0 && !sending.value);

interface MiniDot {
  id: string;
  /** 在迷你分屏图里的相对位置（百分比） */
  left: number;
  top: number;
}

/** 分屏小地图：按真实栏位矩形算出每个圆点的相对位置，
 *  左 1 + 右上下 2 的三分屏、田字格四分屏都能按实际摆法显示，而不是一律横排。 */
const miniDots = computed<MiniDot[]>(() => {
  const ids = paneServices.value.map((s) => s.id);
  const rects = layoutStore.panes || [];
  const rectOf = (id: string) => rects.find((r) => r && r.id === id && r.width > 0 && r.height > 0);
  if (ids.length && ids.every((id) => !!rectOf(id))) {
    const totalW = Math.max(...ids.map((id) => { const r = rectOf(id)!; return r.x + r.width; }), 1);
    const totalH = Math.max(...ids.map((id) => { const r = rectOf(id)!; return r.y + r.height; }), 1);
    return ids.map((id) => {
      const r = rectOf(id)!;
      return {
        id,
        left: Math.round(((r.x + r.width / 2) / totalW) * 1000) / 10,
        top: Math.round(((r.y + r.height / 2) / totalH) * 1000) / 10,
      };
    });
  }
  // 几何还没推到（首帧）：退回横向等距排开
  const n = ids.length || 1;
  return ids.map((id, i) => ({ id, left: Math.round(((i + 0.5) / n) * 1000) / 10, top: 50 }));
});

/** 底部条输入行的高度：固定 44px，始终占位，免得被铺满的站点视图盖住。 */
const BAR_HEIGHT = 44;

/** 站点圆点状态：发送中 / 已发送 / 失败 / 未知 */
function dotState(id: string): 'ok' | 'bad' | 'pending' | 'idle' {
  if (sending.value) return 'pending';
  const r = results.value[id];
  if (r) return r.ok ? 'ok' : 'bad';
  return 'idle';
}

function dotTitle(id: string): string {
  const svc = appStore.services.find((s) => s.id === id);
  const name = svc?.name || id;
  const r = results.value[id];
  if (sending.value) return `${name} · 发送中`;
  if (r) {
    if (r.ok) return `${name} · 已发送`;
    // verify 阶段是「点到了按钮但输入框没清空」，比纯失败更值得单独说清
    const label = r.stage === 'verify' ? '发送未确认' : '发送失败';
    return `${name} · ${label}：${r.reason || ''}`;
  }
  return name;
}

/** 探测一次：只是为了让圆点能区分「能发/不能发」，探测失败不拦发送 */
async function probe() {
  const ids = paneServices.value.map((s) => s.id);
  if (!ids.length) return;
  probing.value = true;
  try {
    const list = await api.probeBroadcast(ids);
    const map: Record<string, ProbeResult> = {};
    for (const r of list) map[r.id] = r;
    probes.value = map;
  } catch (err) {
    console.error('[bottombar] 探测失败', err);
  } finally {
    probing.value = false;
  }
}

async function send() {
  const ids = paneServices.value.map((s) => s.id);
  const text = message.value.trim();
  if (!ids.length || !text) return;
  sending.value = true;
  results.value = {};
  showHistory.value = false;
  recallIndex.value = -1;
  try {
    const list = await api.broadcastMessage(ids, text);
    const map: Record<string, BroadcastResult> = {};
    for (const r of list) map[r.id] = r;
    results.value = map;
    // 至少有一个站点发出去了：记入「最近发送」并清空输入框。
    // 全部失败时保留原文，用户多半要改一改重发，别把字弄丢了
    if (list.some((r) => r.ok)) {
      history.value = rememberSend(text, ids);
      message.value = '';
    }
  } catch (err) {
    console.error('[bottombar] 发送失败', err);
  } finally {
    sending.value = false;
  }
}

/** 历史里记录的站点 id 转成名称；站点被删了就跳过 */
function targetNames(ids: string[]): string {
  return ids
    .map((id) => appStore.services.find((s) => s.id === id)?.name)
    .filter((n): n is string => !!n)
    .join('、');
}

/** 历史条上一条的悬停提示：完整原文 + 时间 + 发给了谁 */
function chipTitle(item: RecentSend): string {
  const parts = [formatRecentTime(item.at)];
  const names = targetNames(item.ids);
  if (names) parts.push(names);
  return `${item.text}\n${parts.join(' · ')}`;
}

function toggleHistory() {
  showHistory.value = !showHistory.value;
  if (showHistory.value) history.value = loadRecentSends();
}

/** 点一条历史：只回填到输入框，不自动发送，改不改、发不发由用户决定 */
function pickHistory(item: RecentSend) {
  message.value = item.text;
  recallIndex.value = -1;
  showHistory.value = false;
  nextTick(() => inputEl.value?.focus());
}

function clearHistory() {
  clearRecentSends();
  history.value = [];
  showHistory.value = false;
}

/** 输入框按键：Enter 发送；↑ 召回最近一条、再按往前翻；↓ 往回翻，翻到底回到空输入框 */
function onInputKeydown(event: KeyboardEvent) {
  if (event.key === 'Enter') {
    if (event.isComposing) return;
    send();
    return;
  }
  if (event.key === 'ArrowUp') {
    if (sending.value || !history.value.length) return;
    if (message.value === '') {
      event.preventDefault();
      recallIndex.value = 0;
      message.value = history.value[0].text;
      showHistory.value = false;
      return;
    }
    const cur = recallIndex.value;
    if (cur >= 0 && cur + 1 < history.value.length && message.value === history.value[cur].text) {
      event.preventDefault();
      recallIndex.value = cur + 1;
      message.value = history.value[cur + 1].text;
    }
    return;
  }
  if (event.key === 'ArrowDown' && recallIndex.value >= 0) {
    event.preventDefault();
    if (recallIndex.value === 0) {
      recallIndex.value = -1;
      message.value = '';
    } else {
      recallIndex.value -= 1;
      message.value = history.value[recallIndex.value].text;
    }
  }
}

/** 点底栏外面收起历史条 */
function onDocMouseDown(event: MouseEvent) {
  if (!showHistory.value) return;
  const bar = barEl.value;
  if (bar && !bar.contains(event.target as Node)) showHistory.value = false;
}

/** 点到站点视图（原生层）时外壳窗口会失焦，顺势收起历史条 */
function onWindowBlur() {
  if (showHistory.value) showHistory.value = false;
}

/** 底栏自身的高度：输入行 44px，历史条打开时再往上长出那条（约 40px），
 *  站点视图按同一高度往上收。历史条只有一行、横向滚动，不随条数变高，不会把网页挤没。 */
const barHeight = computed(() => {
  if (!visible.value) return 0;
  return BAR_HEIGHT + (showHistory.value ? panelHeight.value : 0);
});
watch(
  barHeight,
  (h) => {
    api.setBottomInset(h);
  },
  { immediate: true },
);

// 历史条渲染出来后量一次高度；内容变化（比如首次加载）也重新量
watch(
  [showHistory, history],
  async ([on]) => {
    if (!on) {
      panelHeight.value = 0;
      return;
    }
    await nextTick();
    panelHeight.value = panelEl.value?.offsetHeight ?? 0;
  },
  { flush: 'post' },
);

// 分屏状态变化（比如从双栏退回单栏）时清掉状态和占位
watch(visible, (on) => {
  if (!on) {
    message.value = '';
    results.value = {};
    showHistory.value = false;
    recallIndex.value = -1;
  }
});

// 设置里关掉「保留最近发送」：立即清空内存里的列表并收起历史条；
// 重新打开时从本地读回（之前关掉时已经删过，所以通常是空的）
watch(recentSendsEnabled, (on) => {
  history.value = on ? loadRecentSends() : [];
  if (!on) showHistory.value = false;
});

// 分屏里站点变了、或刚进入分屏时，重新探测一次圆点状态
watch(
  () => (visible.value ? paneServices.value.map((s) => s.id).join(',') : ''),
  (key) => {
    results.value = {};
    if (key) probe();
  },
  { immediate: true },
);

// Esc 收起历史条（焦点在站点视图里时这里收不到，不冲突）
function onKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape' && showHistory.value) showHistory.value = false;
}
onMounted(() => {
  document.addEventListener('keydown', onKeydown);
  document.addEventListener('mousedown', onDocMouseDown);
  window.addEventListener('blur', onWindowBlur);
});
onUnmounted(() => {
  document.removeEventListener('keydown', onKeydown);
  document.removeEventListener('mousedown', onDocMouseDown);
  window.removeEventListener('blur', onWindowBlur);
});
</script>

<template>
  <div
    v-if="visible"
    id="bottom-bar"
    ref="barEl"
    :class="{ 'history-open': showHistory }"
    :style="{ height: barHeight + 'px' }"
  >
    <!-- 历史条：底栏向上长出来的一行，横向滚动，不占大块高度 -->
    <div v-if="showHistory" ref="panelEl" class="bb-history-panel">
      <span class="bb-history-title">最近发送</span>
      <div v-if="!history.length" class="bb-history-empty">还没有发过的消息</div>
      <div v-else class="bb-history-list">
        <button
          v-for="(item, i) in history"
          :key="item.at + '-' + i"
          class="bb-history-chip"
          type="button"
          :title="chipTitle(item)"
          @click="pickHistory(item)"
        >
          <span class="bb-history-text">{{ item.text }}</span>
          <span class="bb-history-time">{{ formatRecentTime(item.at) }}</span>
        </button>
      </div>
      <button v-if="history.length" class="bb-history-clear" type="button" @click="clearHistory">清空记录</button>
    </div>

    <div class="bb-inner">
      <!-- 圆点按实际分屏位置摆放：位置对应栏位，颜色是各站点发送状态 -->
      <div class="bb-map" title="圆点位置对应分屏位置，颜色是各站点的发送状态">
        <span
          v-for="d in miniDots"
          :key="d.id"
          class="bb-dot"
          :class="dotState(d.id)"
          :title="dotTitle(d.id)"
          :style="{ left: d.left + '%', top: d.top + '%' }"
        ></span>
      </div>
      <span class="bb-label" title="把一条消息同时发给当前分屏的所有站点">分屏发送</span>
      <div class="bb-input-wrap">
        <input
          ref="inputEl"
          v-model="message"
          class="bb-input"
          type="text"
          :placeholder="'发给这 ' + paneServices.length + ' 个站点，回车发送…'"
          :disabled="sending"
          @input="recallIndex = -1"
          @keydown="onInputKeydown"
        />
        <button
          class="bb-send"
          type="button"
          :disabled="!canSend"
          :title="sending ? '发送中…' : '发送（回车）'"
          :aria-label="sending ? '发送中' : '发送'"
          @click="send"
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round">
            <path d="M12 19V5" />
            <path d="M5 12l7-7 7 7" />
          </svg>
        </button>
      </div>
      <button
        v-if="recentSendsEnabled"
        class="bb-history"
        :class="{ on: showHistory }"
        type="button"
        title="最近发送"
        aria-label="最近发送"
        @click="toggleHistory"
      >
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
          <circle cx="12" cy="12" r="9" />
          <path d="M12 7v5l3 2" />
        </svg>
      </button>
    </div>
  </div>
</template>

<script lang="ts">
export default { name: 'BottomBar' };
</script>
