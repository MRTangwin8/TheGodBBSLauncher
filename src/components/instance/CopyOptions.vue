<script setup lang="ts">
import { ref } from "vue";
import { api } from "../../api";
import type { OptionsSource } from "../../api/types";
import { notice } from "../../dialogs";
import { errText, locale, t } from "../../i18n";

const props = defineProps<{ versionId: string; disabled: boolean }>();
const sources = ref<OptionsSource[] | null>(null);
const selected = ref("");
const common = ref(false);
const busy = ref(false);

async function open() {
  busy.value = true;
  common.value = false;
  try {
    const list = await api.optionsSources(props.versionId);
    if (!list.length) return await notice(t("keys.empty"));
    sources.value = list;
    selected.value = list[0].id;
  } catch (e) { await notice(errText(e)); }
  finally { busy.value = false; }
}

async function copy() {
  if (busy.value || props.disabled || !selected.value) return;
  busy.value = true;
  try {
    const r = await api.copyOptions(props.versionId, selected.value, common.value);
    sources.value = null;
    const lines = [t("keys.done", { ...r })];
    if (r.skipped) lines.push(t("keys.skipped"));
    if (r.copied || r.common) lines.push(t("keys.backup"));
    await notice(lines.join("\n"));
  } catch (e) { await notice(errText(e)); }
  finally { busy.value = false; }
}
</script>

<template>
  <button class="btn small" :disabled="disabled || busy" @click="open">{{ $t('keys.open') }}</button>
  <Teleport to="body">
    <div v-if="sources" class="mask" @keyup.esc="!busy && (sources = null)">
      <form class="box dialog" role="dialog" aria-modal="true" aria-labelledby="copy-title" @submit.prevent="copy">
        <div id="copy-title" class="box-title">{{ $t('keys.title', { id: versionId }) }}</div>
        <div class="box-body fields">
          <label for="copy-from">{{ $t('keys.from') }}</label>
          <select id="copy-from" v-model="selected" class="input" :disabled="busy">
            <option v-for="s in sources" :key="s.id" :value="s.id">{{ $t('keys.source', { id: s.id, n: s.keys, time: new Date(s.modified * 1000).toLocaleString(locale) }) }}</option>
          </select>
          <label><input v-model="common" type="checkbox" :disabled="busy" /> {{ $t('keys.common') }}</label>
          <div class="muted">{{ $t('keys.hint') }}</div>
          <div class="actions">
            <button type="button" class="btn" :disabled="busy" @click="sources = null">{{ $t('common.cancel') }}</button>
            <button class="btn primary" :disabled="busy || disabled || !selected">{{ $t('keys.copy') }}</button>
          </div>
        </div>
      </form>
    </div>
  </Teleport>
</template>

<style scoped>
.mask { position: fixed; inset: 0; z-index: 45; display: grid; place-items: center; background: color-mix(in srgb, var(--brown-dark) 45%, transparent); }
.dialog { width: min(520px, 94vw); margin: 0; overflow-wrap: anywhere; }
.fields { display: flex; flex-direction: column; gap: 10px; }
.actions { display: flex; justify-content: flex-end; gap: 8px; }
</style>
