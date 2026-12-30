<script setup lang="ts">
import type { ModIssue } from "../api/types";
import { locale, t } from "../i18n";

defineProps<{ issues: ModIssue[] }>();
const SHOWN = 4;
/** 几十个模组要求的范围可能各不相同，全列出来没法看 */
function need(i: ModIssue) {
  return i.range && i.range !== "*" && i.range.split(" / ").length <= 2 ? `${i.modId} ${i.range}` : i.modId;
}
/** 需要同一个前置的模组可能有几十个，只列前几个 */
function names(i: ModIssue) {
  const list = i.files.slice(0, SHOWN).map((f) => f.name || f.filename).join(t("common.listComma"));
  return i.files.length > SHOWN ? t("health.more", { list, n: i.files.length }) : list;
}
</script>

<template>
  <div v-for="(i, index) in issues" :key="index" class="issue">
    <div class="detail">
      <b :class="i.severity">{{ $t(`health.${i.severity}`) }}</b>
      {{ $t(`health.${i.kind}`, { name: i.kind === 'missing' ? names(i) : i.files[0].name || i.files[0].filename, id: i.modId, need: need(i), current: i.current }) }}
      <div v-if="i.disabled.length">{{ $t("health.disabled", { list: i.disabled.join($t('common.listComma')) }) }}</div>
      <div v-if="i.kind === 'duplicate'" class="muted">
        <div v-for="f in i.files" :key="f.filename">{{ f.filename }} · {{ f.version || $t('health.unknown') }} · {{ new Date(f.modified).toLocaleString(locale) }}</div>
      </div>
      <div v-else-if="i.files[0].name || i.files.length > 1" class="muted">{{ i.files.slice(0, SHOWN).map(f => f.filename).join($t('common.listComma')) }}</div>
    </div>
    <slot :issue="i" />
  </div>
</template>

<style scoped>
.issue { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; padding: 9px 0; border-bottom: 1px solid var(--border); }
.detail { flex: 1 1 260px; overflow-wrap: anywhere; line-height: 1.6; }
.error { color: var(--red); }
.warning { color: var(--gold); }
.muted { font-size: 12px; }
</style>
