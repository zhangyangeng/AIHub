<script setup lang="ts">
// 「添加网站」对话框：顶栏 ＋ 用它，不强制先打开设置面板。
// 表单本身和站点列表末尾那份是同一个组件，两处入口看到的东西必须一致。
import { computed, onMounted, onUnmounted } from 'vue';
import { useOverlayStore } from '@/stores/overlay';
import SiteAddForm from '@/components/settings/SiteAddForm.vue';

const overlayStore = useOverlayStore();

/**
 * 「复制为自定义站点」会带一份预填：内置站点改不了，但可以照它的样子
 * 复制一份出来自己改地址。预填里一定有名字，空白预填则只是一次普通添加。
 */
const draft = overlayStore.customDraft;
const duplicating = computed(() => Boolean(draft && draft.name));

function close() {
  overlayStore.setCustomAdd(false);
}

function onKeydown(event: KeyboardEvent) {
  if (event.key !== 'Escape') return;
  event.stopPropagation();
  close();
}

onMounted(() => document.addEventListener('keydown', onKeydown, true));
onUnmounted(() => document.removeEventListener('keydown', onKeydown, true));
</script>

<template>
  <Teleport to="body">
    <div class="st-modal" @click.self="close">
      <div class="st-dialog" role="dialog" aria-modal="true" :aria-label="duplicating ? '复制为自定义站点' : '添加网站'">
        <h3>{{ duplicating ? '复制为自定义站点' : '添加网站' }}</h3>
        <p class="st-dialog-desc">
          {{
            duplicating
              ? '会新建一个独立标签，登录态和内置站点分开保存。网址可以直接改。'
              : '填个网址就能加一个标签，登录态单独保存在本机。'
          }}
        </p>

        <SiteAddForm :draft="draft" autofocus @done="close" @cancel="close" />
      </div>
    </div>
  </Teleport>
</template>
