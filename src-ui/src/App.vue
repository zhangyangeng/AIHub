<script setup lang="ts">
// 根组件：外壳窗口的整体骨架。
// 自上而下是 bar（标签栏 + 主机名 + 工具栏）、拖拽投放区、分隔条、stage、toast、设置面板、添加网站对话框。
import { computed, onMounted, onUnmounted, watch } from 'vue';
import { useAppStore, useStatusStore } from '@/stores/app';
import { useLayoutStore } from '@/stores/layout';
import { useOverlayStore } from '@/stores/overlay';
import { useToast } from '@/composables/useToast';
import { api } from '@/api';
import { IS_MAC, prettyAccel } from '@/utils/env';
import TabBar from '@/components/TabBar.vue';
import Toolbar from '@/components/Toolbar.vue';
import DropZones from '@/components/DropZones.vue';
import SplitDividers from '@/components/SplitDividers.vue';
import SettingsPanel from '@/components/SettingsPanel.vue';
import BroadcastPanel from '@/components/BroadcastPanel.vue';
import BottomBar from '@/components/BottomBar.vue';
import CustomAddDialog from '@/components/settings/CustomAddDialog.vue';

const appStore = useAppStore();
const statusStore = useStatusStore();
const layoutStore = useLayoutStore();
const overlayStore = useOverlayStore();
const { visible, isError, sticky, message, actionLabel, dismiss, hide, toast, toastAction } = useToast();

/**
 * 提示停在哪。
 *
 * 站点视图是原生窗口，盖在外壳之上——窗口下半部分的外壳元素一律看不见。
 * 有站点时，底部那条提示实际上等于隐形；而顶部标签栏是外壳唯一露在外面的地方，
 * 所以这时改成整条覆盖标签栏。
 *
 * 判据用 panes 而不是自己猜：设置面板打开、添加对话框弹出、拖拽分屏时，
 * Rust 端会把站点视图让开并把 panes 广播成空数组，提示自然回到原来的底部位置，
 * 设置面板里那几十处调用一处都不用改。
 */
const toastDockTop = computed(() => layoutStore.panes.length > 0);

/** 中央提示文字（无服务/加载失败/加载中） */
const stageMsg = computed(() => {
  const svc = appStore.services.find((s) => s.id === appStore.activeId);
  // 站点区平时就显示这条稳定引导，不随有没有焦点来回跳；
  // 只有「加载中」和「出错」两种实时的运行反馈需要临时覆盖它。
  const guide = (() => {
    const acc = prettyAccel((appStore.hotkey && appStore.hotkey.accelerator) || 'Alt+Space');
    return '点上方标签切换站点 · ' + acc + ' 全局唤出 · F5 刷新当前标签';
  })();
  if (!svc) {
    return appStore.services.length > 0 ? guide : '还没有任何服务，点右上角的 ＋ 添加一个吧。';
  }
  const st = statusStore.statusOf(svc.id);
  if (st.error) {
    return '「' + svc.name + '」加载失败：' + (st.error.desc || st.error.code) + '。按 F5 重试，或在设置里检查网址。';
  }
  if (st.loading) {
    return '正在打开「' + svc.name + '」…';
  }
  return guide;
});

// 标签栏收起时，站点视图顶边从 44 变 0，外壳要同步撤掉顶栏
watch(
  () => appStore.tabBarVisible,
  (visibleVal) => {
    document.body.classList.toggle('no-tabbar', visibleVal === false);
  },
  { immediate: true },
);

// 多栏时隐藏中央占位文字，避免从缝隙里露出来
watch(
  () => layoutStore.isMulti,
  (multi) => {
    const stage = document.getElementById('stage');
    if (stage) stage.style.visibility = multi ? 'hidden' : '';
  },
  { immediate: true },
);

// ---- 全局键盘：F5 / Ctrl+R 刷新、Esc 关闭面板 ----
function onKeydown(event: KeyboardEvent) {
  const mod = IS_MAC ? event.metaKey : event.ctrlKey;

  // F5 / Ctrl+R 刷新当前标签，按住 Shift 硬刷新（只在焦点位于外壳时生效）
  const wantsReload = event.key === 'F5' || (mod && (event.key === 'r' || event.key === 'R'));
  if (wantsReload && !event.repeat) {
    event.preventDefault();
    if (event.shiftKey) api.reloadHard(null);
    else api.reload(null);
    return;
  }

  // Esc：先关添加对话框，再关广播面板，最后关设置面板
  if (event.key === 'Escape') {
    if (overlayStore.customAddOpen) {
      overlayStore.setCustomAdd(false);
      return;
    }
    if (overlayStore.broadcastOpen) {
      overlayStore.setBroadcast(false);
      return;
    }
    if (overlayStore.settingsOpen) {
      overlayStore.setSettings(false);
    }
    return;
  }

  // Ctrl+, / ⌘, 打开设置。
  //
  // 这条只是兜底：站点视图是叠在外壳上的独立 webview，键盘焦点在站点那边时
  // 这里根本收不到 keydown。真正生效的是 Rust 端在窗口有焦点期间注册的同名
  // 系统级快捷键（lib.rs 的 sync_settings_shortcut），它通过 ui:open-settings
  // 事件回来。两者不会重复触发——系统级快捷键会把按键吃掉。
  if (mod && (event.key === ',' || event.code === 'Comma') && !event.shiftKey && !event.altKey) {
    event.preventDefault();
    overlayStore.setSettings(true);
  }
}

// ---- 页面空白处右键 ----
// 外壳右键菜单（ui_shell_menu）之前是个空壳：命令返回 fallback，前端没有回退实现，
// 等于吃掉右键却不弹任何东西。已移除，右键恢复浏览器默认行为（或交给站点 webview）。

let unlistenOpenSettings: (() => void) | null = null;
let unlistenUpdate: (() => void) | null = null;

onMounted(async () => {
  appStore.subscribe();
  statusStore.subscribe();
  layoutStore.subscribe();

  // 主进程要求打开设置（托盘/菜单栏触发）
  unlistenOpenSettings = api.onOpenSettings(() => overlayStore.setSettings(true));

  // 启动自动查更新，发现新版本弹提示（点「立即更新」走强制更新）
  unlistenUpdate = api.onUpdateAvailable((info) => {
    const v = info && info.version ? ` v${info.version}` : '';
    toastAction(
      `发现新版本${v}，可立即更新`,
      '立即更新',
      async () => {
        // 下载成功会直接重启，走不到下一行；失败得让人看见，否则就是点了没反应
        try {
          await api.installUpdate();
        } catch (err) {
          toast(String(err), true);
        }
      },
    );
  });

  document.addEventListener('keydown', onKeydown);

  try {
    const initial = await api.getState();
    appStore.apply(initial);
    // 首屏 layout 事件可能在页面加载完成前就发过了，主动补拉一次几何
    await layoutStore.refresh();
  } catch (err) {
    console.error('[aihub] getState 失败:', err);
  }
});

onUnmounted(() => {
  if (unlistenOpenSettings) unlistenOpenSettings();
  if (unlistenUpdate) unlistenUpdate();
  document.removeEventListener('keydown', onKeydown);
});
</script>

<template>
  <div class="shell-root">
    <div id="bar">
      <TabBar />
      <div class="spacer"></div>
      <Toolbar />
    </div>

    <!-- 拖标签到页面区域时浮出来的投放区 -->
    <DropZones />

    <!-- 添加网站对话框（顶栏 ＋ 打开） -->
    <CustomAddDialog v-if="overlayStore.customAddOpen" />

    <div id="stage">
      <img class="brand-mark" src="/build/icon.png" alt="" width="72" height="72" />
      <h1>Aihub</h1>
      <p id="stage-msg">{{ stageMsg }}</p>
    </div>

    <!-- 分屏分隔条 -->
    <SplitDividers />

    <!-- 设置面板 -->
    <SettingsPanel />

    <!-- 广播消息面板 -->
    <BroadcastPanel />

    <!-- 底部广播输入条（分屏时出现） -->
    <BottomBar />

    <!-- Toast：有站点时压在标签栏上（底部被站点视图盖着），否则贴底 -->
    <div
      id="toast"
      role="status"
      aria-live="polite"
      :class="{ show: visible, err: isError, sticky, 'dock-top': toastDockTop }"
    >
      <span id="toast-text">{{ message }}</span>
      <button v-if="actionLabel" id="toast-action" type="button" @click="dismiss">
        {{ actionLabel }}
      </button>
      <!-- 压在标签栏上的常驻提示得留个退出口：否则不点按钮它就永远挡着标签栏 -->
      <button
        v-if="sticky && toastDockTop"
        id="toast-close"
        type="button"
        aria-label="收起提示"
        @click="hide"
      >×</button>
    </div>
  </div>
</template>
