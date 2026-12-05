<script setup lang="ts">
// 添加网站：对话框里的表单本体。
//
// 只问网址一件事。名称能从网址猜出来就不该让人再打一遍，猜错了也在列表里改得到。
// 判重放在输入过程中：同一域名已经在列表里（哪怕收起着）就当场说明，不让用户
// 糊里糊涂造出第二份登录态。
import { computed, nextTick, onMounted, ref, watch } from 'vue';
import type { Service } from '@/api/types';
import { api } from '@/api';
import { useAppStore } from '@/stores/app';
import { useToast } from '@/composables/useToast';

const props = defineProps<{
  /** 预填内容：「复制为自定义站点」拿内置站点的名字和网址开一份 */
  draft?: { name: string; url: string } | null;
  /** 展开后直接把焦点放进网址框 */
  autofocus?: boolean;
}>();

const emit = defineEmits<{ (e: 'done'): void; (e: 'cancel'): void }>();

const appStore = useAppStore();
const { toast } = useToast();

const url = ref(props.draft?.url || '');
const name = ref(props.draft?.name || '');
const busy = ref(false);
/** 用户动过名称就不再跟着网址改，免得边打字边被覆盖 */
const nameTouched = ref(Boolean(props.draft?.name));
const urlEl = ref<HTMLInputElement | null>(null);

/** 补协议：用户多半直接粘 example.com，不带 https:// */
function withScheme(raw: string): string {
  const text = raw.trim();
  if (!text) return '';
  return /^[a-z][a-z0-9+.-]*:\/\//i.test(text) ? text : 'https://' + text.replace(/^\/+/, '');
}

/** 判重和猜名字都只看站点本体，端口和路径不参与 */
function hostOnly(raw: string): string {
  try {
    return new URL(withScheme(raw)).hostname.toLowerCase();
  } catch {
    return '';
  }
}

/** 这些是很常见的子域名前缀，本身不是品牌名，猜名字时跳过 */
const GENERIC_PREFIX = new Set(['www', 'www2', 'm', 'chat', 'app', 'ai', 'web', 'home', 'console', 'login', 'new', 'open']);

/**
 * 从网址猜个名字。
 *
 * 只取一段：有子域时取子域那段（gemini.google.com -> gemini），因为各家把品牌
 * 放在子域上比放在主域上更常见；子域是 www、chat 这类通用词时退到主域那一段
 * （chat.deepseek.com -> deepseek）。猜不出就给空，让人自己填。
 */
function guessName(raw: string): string {
  const host = hostOnly(raw);
  if (!host) return '';
  const parts = host.split('.').filter(Boolean);
  if (parts.length === 0) return '';
  const core = parts.length >= 3 && GENERIC_PREFIX.has(parts[0]) ? parts[1] : parts[0];
  if (!core) return '';
  return core.charAt(0).toUpperCase() + core.slice(1);
}

const urlHost = computed(() => hostOnly(url.value));

/** 输入框里的域名已经在列表里时，指向那一条 */
const conflict = computed<Service | null>(() => {
  const target = urlHost.value.replace(/^www\./, '');
  if (!target) return null;
  return (
    appStore.services.find((svc) => {
      const host = hostOnly(svc.url).replace(/^www\./, '');
      return host !== '' && host === target;
    }) || null
  );
});

const hint = computed(() => {
  const hit = conflict.value;
  if (!hit) return '';
  if (hit.custom) return '「' + hit.name + '」已经在列表里了，要换地址去那一条上改。';
  if (hit.hidden) return '「' + hit.name + '」是内置站点，现在收起着。';
  return '「' + hit.name + '」是内置站点，已经在顶栏上了。';
});

const canSubmit = computed(() => urlHost.value !== '' && !conflict.value && !busy.value);

watch(url, (now) => {
  if (nameTouched.value) return;
  name.value = guessName(now);
});

async function restore(svc: Service) {
  const res = await api.setServiceHidden(svc.id, false);
  if (!res || !res.ok) return toast((res && res.error) || '操作失败', true);
  toast('已放回「' + svc.name + '」');
}

async function submit() {
  if (!canSubmit.value) return;
  const target = withScheme(url.value);
  const finalName = name.value.trim() || guessName(target) || hostOnly(target);
  busy.value = true;
  const res = await api.addService({ name: finalName, url: target });
  busy.value = false;
  if (!res || !res.ok) return toast((res && res.error) || '添加失败', true);
  toast('已添加「' + finalName + '」');
  if (res.id) api.activate(res.id);
  emit('done');
}

onMounted(async () => {
  if (!props.autofocus) return;
  await nextTick();
  urlEl.value?.focus();
});
</script>

<template>
  <div class="st-addform" @keydown.esc.stop="emit('cancel')">
    <div class="st-field">
      <label for="svc-add-url">网址</label>
      <input
        id="svc-add-url"
        ref="urlEl"
        v-model="url"
        type="url"
        placeholder="粘贴网址，比如 yuanbao.tencent.com"
        @keydown.enter="submit"
      />
    </div>

    <div class="st-field">
      <label for="svc-add-name">名称</label>
      <input
        id="svc-add-name"
        v-model="name"
        type="text"
        maxlength="40"
        placeholder="按网址自动填，可以改"
        @input="nameTouched = true"
        @keydown.enter="submit"
      />
    </div>

    <p v-if="hint" class="st-addform-hint">
      {{ hint }}
      <button v-if="conflict && !conflict.custom && conflict.hidden" class="st-linkbtn" type="button" @click="restore(conflict)">
        放回顶栏
      </button>
    </p>

    <div class="st-addform-actions">
      <button class="btn ghost" type="button" @click="emit('cancel')">取消</button>
      <button class="btn primary" type="button" :disabled="!canSubmit" @click="submit">添加</button>
    </div>
  </div>
</template>

<style scoped>
.st-addform-hint {
  margin: -2px 0 0;
  font-size: 12px;
  line-height: 1.6;
  color: var(--fg-dim);
}
.st-addform-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  margin-top: 14px;
}
.st-linkbtn {
  padding: 0;
  margin-left: 4px;
  border: none;
  background: none;
  color: var(--accent);
  font: inherit;
  font-size: 12px;
  text-decoration: underline;
  cursor: pointer;
}
</style>
