<script setup lang="ts">
import { errText } from "../i18n";
import type { ModpackReport } from "../api/types";
defineProps<{ report: ModpackReport }>();
const emit = defineEmits<{ close: [] }>();
const groups = ["replaced", "conflicts", "duplicates", "incompatible", "disabled", "restored"] as const;
</script>

<template>
  <div class="mask" @click.self="emit('close')">
    <div class="box dialog" role="dialog" aria-modal="true">
      <div class="box-title">{{ $t("packUpdate.done") }} · {{ report.oldVersion }} → {{ report.newVersion }}</div>
      <div class="box-body">
        <p>{{ $t("packUpdate.summary", { name: report.backup, n: report.copied }) }}</p>
        <p v-for="warning in report.warnings" :key="warning" class="mod-tip warn">{{ $t("common.modTip") }}{{ errText(warning) }}</p>
        <template v-for="group in groups" :key="group">
          <details v-if="report[group].length" open>
            <summary>{{ $t(`packUpdate.${group}`) }} ({{ report[group].length }})</summary>
            <div v-for="file in report[group]" :key="file"><code>{{ file }}</code></div>
          </details>
        </template>
        <p class="muted">{{ $t("packUpdate.cleanup") }}</p>
        <button class="btn primary" @click="emit('close')">{{ $t("common.close") }}</button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.mask { position: fixed; inset: 0; display: grid; place-items: center; z-index: 35; background: color-mix(in srgb, var(--text) 28%, transparent); }
.dialog { width: min(600px, 94vw); margin: 0; }
.box-body { max-height: 72vh; overflow: auto; overflow-wrap: anywhere; }
details { margin: 10px 0; padding: 8px; background: var(--bg-box-alt); border-radius: var(--radius-sm); }
summary { cursor: pointer; color: var(--brown-dark); font-weight: bold; }
</style>
