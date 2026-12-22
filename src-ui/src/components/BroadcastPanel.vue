<script setup lang="ts">
// 广播消息面板：写一条消息，勾选多个模型，一起发出去，然后看各站点真实结果。
//
// 站点视图是原生层、盖在外壳之上，面板打开要走 overlay 让位（overlay store）
// 把 webview 躲开。让位时视图是 hide 状态、脚本可能被降频，Rust 侧会临时把
// 目标视图挪出屏幕再跑（见 broadcast_msg.rs 的 ensure_scriptable）。
import { computed, ref, watch } from 'vue';
import { useAppStore } from '@/stores/app';
import { useOverlayStore } from '@/stores/overlay';
import { api } from '@/api';
import type { BroadcastResult, ProbeResult } from '@/api/types';
import { rememberSend } from '@/utils/recentSends';

const appStore = useAppStore();
const overlayStore = useOverlayStore();

const open = computed(() => overlayStore.broadcastOpen);
const visible = ref(false);
const closing = ref(false);
let closeTimer: ReturnType<typeof setTimeout> | null = null;

const message = ref('');
const selected = ref<string[]>([]);
const probing = ref(false);
const sending = ref(false);
const probes = ref<Record<string, ProbeResult>>({});
const results = ref<Record<string, BroadcastResult>>({});

const candidates = computed(() => appStore.shownServices);

/** 勾了几个「还没打开」的站点——发送时要先把它们拉起来，得给用户一句交代 */
const closedSelected = computed(
  () => selected.value.filter((id) => probes.value[id] && !probes.value[id].open).length,
);

const canSend = computed(
  () => message.value.trim().length > 0 && selected.value.length > 0 && !sending.value && !probing.value,
);

function close() {
  overlayStore.setBroadcast(false);
}

function toggle(id: string, on: boolean) {
  const has = selected.value.includes(id);
  if (on && !has) selected.value.push(id);
  else if (!on && has) selected.value = selected.value.filter((x) => x !== id);
}

/** 探测各站点能不能发，顺便默认勾上能发的 */
async function runProbe() {
  const ids = candidates.value.map((s) => s.id);
  probes.value = {};
  results.value = {};
  if (!ids.length) return;
  probing.value = true;
  try {
    const list = await api.probeBroadcast(ids);
    const map: Record<string, ProbeResult> = {};
    for (const r of list) map[r.id] = r;
    probes.value = map;
    // 保留用户之前勾选、且仍然可勾的；默认只勾「已打开且能发」的——
    // 未打开的站点不自动勾，否则一开面板就会顺手拉起一堆 webview 占内存
    selected.value = selected.value.filter((id) => map[id] && selectable(id));
    for (const r of list) {
      if (r.sendable && !selected.value.includes(r.id)) selected.value.push(r.id);
    }
  } catch (err) {
    console.error('[broadcast] 探测失败', err);
  } finally {
    probing.value = false;
  }
}

async function send() {
  const ids = [...selected.value];
  const text = message.value.trim();
  if (!ids.length || !text) return;
  sending.value = true;
  results.value = {};
  try {
    const list = await api.broadcastMessage(ids, text);
    const map: Record<string, BroadcastResult> = {};
    for (const r of list) map[r.id] = r;
    results.value = map;
    // 面板和底部条共用同一份「最近发送」：至少发成功一个才记
    if (list.some((r) => r.ok)) rememberSend(text, ids);
  } catch (err) {
    console.error('[broadcast] 发送失败', err);
  } finally {
    sending.value = false;
  }
}

// 打开时清空并重新探测；关掉走一小段退场动画，和设置面板一致
watch(open, (now) => {
  if (now) {
    if (closeTimer) clearTimeout(closeTimer);
    closing.value = false;
    visible.value = true;
    message.value = '';
    selected.value = [];
    runProbe();
    return;
  }
  closing.value = true;
  if (closeTimer) clearTimeout(closeTimer);
  const reduced = window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  closeTimer = setTimeout(() => {
    visible.value = false;
    closing.value = false;
  }, reduced ? 190 : 150);
});

/** 这一行能不能勾：未打开的可以（发送时会先拉起来），打开着但确实没输入框的不行 */
function selectable(id: string): boolean {
  const p = probes.value[id];
  if (!p) return false;
  return p.open ? p.sendable : true;
}

/** 站点行的状态徽标 */
function badge(id: string) {
  const p = probes.value[id];
  if (!p) return { text: probing.value ? '检测中…' : '未检测', cls: 'pending' };
  if (!p.open) return { text: '未打开 · 发送时自动打开', cls: 'pending' };
  if (p.sendable) return { text: '可发送', cls: 'ok' };
  return { text: p.reason || '不可发送', cls: 'bad' };
}

function resultOf(id: string): BroadcastResult | undefined {
  return results.value[id];
}
</script>

<template>
  <div v-if="visible" id="bc-overlay" :class="{ open, closing }" @click.self="close">
    <section class="bc-panel" role="dialog" aria-modal="true" aria-label="广播消息">
      <header class="bc-bar">
        <span class="bc-bar-title">广播消息</span>
        <span class="bc-sub">一条消息发给多个模型，各用各的登录态</span>
        <button class="icon-btn" type="button" title="关闭（Esc）" aria-label="关闭" @click="close">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
            <line x1="18" y1="6" x2="6" y2="18" />
            <line x1="6" y1="6" x2="18" y2="18" />
          </svg>
        </button>
      </header>

      <div class="bc-body">
        <div class="bc-sites">
          <div class="bc-sites-head">
            <span>发送到</span>
            <span class="bc-count">{{ selected.length }} / {{ candidates.length }}</span>
          </div>
          <ul v-if="candidates.length" class="bc-site-list">
            <li
              v-for="s in candidates"
              :key="s.id"
              class="bc-site"
              :class="{ muted: !selectable(s.id) }"
            >
              <label class="bc-site-label">
                <input
                  type="checkbox"
                  :checked="selected.includes(s.id)"
                  :disabled="!selectable(s.id)"
                  @change="toggle(s.id, ($event.target as HTMLInputElement).checked)"
                />
                <span class="bc-site-name">{{ s.name }}</span>
              </label>
              <span class="bc-badge" :class="badge(s.id).cls">{{ badge(s.id).text }}</span>
              <span
                v-if="resultOf(s.id)"
                class="bc-result"
                :class="resultOf(s.id)!.ok ? 'ok' : 'bad'"
                :title="resultOf(s.id)!.reason"
              >
                {{ resultOf(s.id)!.ok ? '已发送' : resultOf(s.id)!.reason }}
              </span>
            </li>
          </ul>
          <p v-else class="bc-empty">还没有任何站点，先在顶栏 ＋ 里添加一个。</p>
        </div>

        <div class="bc-compose">
          <textarea
            v-model="message"
            class="bc-textarea"
            rows="9"
            placeholder="写一条消息，勾选左边的模型，一起发出去…"
            :disabled="sending"
          ></textarea>
          <div class="bc-actions">
            <span v-if="probing" class="bc-hint">正在检测各站点能不能发…</span>
            <span v-else-if="sending" class="bc-hint">
              发送中…{{ closedSelected ? `（先打开 ${closedSelected} 个站点，可能要等几秒）` : '' }}
            </span>
            <span v-else-if="closedSelected" class="bc-hint">
              有 {{ closedSelected }} 个站点还没打开，发送时会先打开它们
            </span>
            <span v-else class="bc-hint muted">没勾选的不会发</span>
            <button class="bc-send" type="button" :disabled="!canSend" @click="send">
              {{ sending ? '发送中…' : '发送' }}
            </button>
          </div>
        </div>
      </div>
    </section>
  </div>
</template>

<script lang="ts">
export default { name: 'BroadcastPanel' };
</script>
