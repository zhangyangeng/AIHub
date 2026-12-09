<script setup lang="ts">
// 关于页：版本、检查更新、仓库链接。
import { computed, onMounted, onUnmounted, ref } from 'vue';
import { useAppStore } from '@/stores/app';
import { api } from '@/api';
import type { UpdateProgress } from '@/api/types';
import SettingRow from '@/components/settings/SettingRow.vue';

const appStore = useAppStore();

const REPO = 'https://github.com/zhangyangeng/AIHub';

const version = ref('');
const updateHint = ref('');
const checking = ref(false);
const hasUpdate = ref(false);
const updating = ref(false);

/** 下载阶段拿到的字节数；total 为 null 说明服务器没给 content-length */
const downloaded = ref(0);
const total = ref<number | null>(null);

const percent = computed(() => {
  const t = total.value;
  if (!t || t <= 0) return null;
  return Math.min(100, Math.round((downloaded.value / t) * 1000) / 10);
});

const showProgress = computed(() => updating.value && downloaded.value > 0);

function fmtSize(bytes: number) {
  if (bytes >= 1024 * 1024) return (bytes / 1024 / 1024).toFixed(1) + ' MB';
  if (bytes >= 1024) return (bytes / 1024).toFixed(0) + ' KB';
  return bytes + ' B';
}

async function loadVersion() {
  try {
    const v = await api.getVersion();
    version.value = String(v);
  } catch {
    version.value = appStore.version || '';
  }
}

async function checkUpdate() {
  checking.value = true;
  updateHint.value = '正在检查…';
  try {
    const info = await api.checkUpdate();
    if (info.error) {
      updateHint.value = '检查失败：' + info.error;
    } else if (info.available) {
      updateHint.value = '发现新版本 v' + info.version;
      hasUpdate.value = true;
    } else {
      updateHint.value = '已是最新版本。';
      hasUpdate.value = false;
    }
  } catch (err) {
    updateHint.value = '检查失败：' + err;
  } finally {
    checking.value = false;
  }
}

async function installUpdate() {
  updating.value = true;
  downloaded.value = 0;
  total.value = null;
  updateHint.value = '正在下载…';
  try {
    await api.installUpdate();
  } catch (err) {
    // 后端给的已经是「连不上更新服务器，检查网络或代理」这种自带语境的一句，别再叠前缀
    updateHint.value = err instanceof Error ? err.message : String(err);
    updating.value = false;
  }
}

function onProgress(p: UpdateProgress | null | undefined) {
  if (!p) return;
  if (p.phase === 'downloading') {
    if (typeof p.downloaded === 'number') downloaded.value = p.downloaded;
    if (typeof p.total === 'number' && p.total > 0) total.value = p.total;
    updateHint.value = '正在下载新版本…';
  }
  if (p.phase === 'closing') updateHint.value = '正在关闭所有页面，准备安装…';
}

let unlisten: (() => void) | null = null;

onMounted(() => {
  loadVersion();
  unlisten = api.onUpdateProgress((p) => onProgress(p));
});
onUnmounted(() => {
  if (unlisten) unlisten();
});
</script>

<template>
  <div class="st-page">
    <div class="st-page-bar">
      <div>
        <h2>关于</h2>
        <p class="st-sub">版本与开源信息</p>
      </div>
    </div>

    <div class="st-group">
      <SettingRow title="Aihub" :desc="'当前版本 ' + (version || appStore.version || '读取中…')">
        <button class="btn" type="button" :disabled="checking" @click="checkUpdate">检查更新</button>
        <button v-if="hasUpdate" class="btn primary" type="button" :disabled="updating" @click="installUpdate">
          下载并重启
        </button>
      </SettingRow>
      <div v-if="updateHint" class="st-status" :class="hasUpdate ? 'ok' : ''">
        <span>{{ updateHint }}</span>
        <span v-if="showProgress" class="st-status-note">
          <template v-if="percent !== null">{{ percent }}% · </template>{{ fmtSize(downloaded) }}<template v-if="total"> / {{ fmtSize(total) }}</template>
        </span>
      </div>
      <div v-if="showProgress" class="st-progress">
        <i :class="{ indet: percent === null }" :style="percent === null ? undefined : { width: percent + '%' }" />
      </div>
    </div>

    <div class="st-group">
      <div class="st-group-title">链接</div>
      <button class="st-link" type="button" @click="api.openExternal(REPO)">
        <span>GitHub 仓库</span>
        <span class="st-link-note">zhangyangeng/AIHub</span>
      </button>
      <button class="st-link" type="button" @click="api.openExternal(REPO + '/releases')">
        <span>更新日志</span>
        <span class="st-link-note">Releases</span>
      </button>
      <button class="st-link" type="button" @click="api.openExternal(REPO + '/blob/main/LICENSE')">
        <span>开源协议</span>
        <span class="st-link-note">MIT</span>
      </button>
    </div>
  </div>
</template>
