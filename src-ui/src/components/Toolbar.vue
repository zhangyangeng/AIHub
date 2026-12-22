<script setup lang="ts">
// 工具栏：当前站点主机名 + 一排操作按钮 + 中央提示文字。
import { computed } from 'vue';
import { useAppStore, useStatusStore } from '@/stores/app';
import { useOverlayStore } from '@/stores/overlay';
import { api } from '@/api';
import { hostOf } from '@/utils/env';

const appStore = useAppStore();
const statusStore = useStatusStore();
const overlayStore = useOverlayStore();

const active = computed(() => appStore.services.find((s) => s.id === appStore.activeId));

const host = computed(() => {
  const svc = active.value;
  if (!svc) return '';
  const st = statusStore.statusOf(svc.id);
  return st.url ? hostOf(st.url) : '';
});

function reload() {
  api.reload(null);
}

function goHome() {
  api.home(null);
}

function openAdd() {
  overlayStore.requestCustomAdd();
}

function openBroadcast() {
  overlayStore.setBroadcast(true);
}

function openSettings() {
  overlayStore.setSettings(true);
}
</script>

<template>
  <div id="host">{{ host }}</div>
  <div id="tools">
    <button class="icon-btn" id="btn-reload" title="重新加载当前标签（F5 / Ctrl+R，加 Shift 强制刷新）" @click="reload">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round">
        <polyline points="23 4 23 10 17 10" />
        <polyline points="1 20 1 14 7 14" />
        <path d="M3.51 9a9 9 0 0 1 14.85-3.36L23 10M1 14l4.64 4.36A9 9 0 0 0 20.49 15" />
      </svg>
    </button>
    <button class="icon-btn" id="btn-home" title="回到该服务首页" @click="goHome">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round">
        <path d="M3 9l9-7 9 7v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
        <polyline points="9 22 9 12 15 12 15 22" />
      </svg>
    </button>
    <button class="icon-btn" id="btn-broadcast" title="广播消息：一条消息发给多个模型" @click="openBroadcast">
      <!-- 喇叭 + 声波弧：和「刷新 / 首页 / 加号」区分开，读作「发出去」 -->
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round">
        <path d="M4 9v6h3l5 4V5L7 9H4z" />
        <path d="M16.5 8.5a5 5 0 0 1 0 7" />
        <path d="M19 6a8.5 8.5 0 0 1 0 12" />
      </svg>
    </button>
    <button class="icon-btn" id="btn-add" title="添加网站到标签栏" @click="openAdd">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round">
        <line x1="12" y1="3" x2="12" y2="21" />
        <line x1="3" y1="12" x2="21" y2="12" />
      </svg>
    </button>
    <button class="icon-btn" id="btn-settings" title="设置（Ctrl+,）" @click="openSettings">
      <!-- 横向滑块：两条轨道 + 两个滑钮。原来是竖排推子（9 条线段），
           16px 下糊成一团，而且容易被读成「筛选」；横排的线段少一半，
           墨迹密度和左边的房子、刷新才拉得平。stroke-width 由 CSS 统一给。
           轨道落在 y=6 / y=18，换算到 16px 上正好是第 4 和第 12 条像素行；
           滑钮中心取 7.5 / 16.5（即第 5 / 11 列），横竖都落在整数像素上，
           否则 1px 的线会被摊成两列半透明灰。 -->
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round">
        <line x1="3" y1="6" x2="21" y2="6" />
        <line x1="3" y1="18" x2="21" y2="18" />
        <circle cx="7.5" cy="6" r="2.5" />
        <circle cx="16.5" cy="18" r="2.5" />
      </svg>
    </button>
  </div>
</template>

<script lang="ts">
export default { name: 'Toolbar' };
</script>
