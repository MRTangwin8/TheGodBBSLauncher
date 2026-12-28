<script setup lang="ts">
import { nextTick, ref, watch } from "vue";
import { textDialog } from "../dialogs";

const value = ref("");
const input = ref<HTMLInputElement | null>(null);
const okButton = ref<HTMLButtonElement | null>(null);

watch(
  textDialog,
  async (d) => {
    if (!d) return;
    value.value = d.initial ?? "";
    await nextTick();
    if (d.initial === null) okButton.value?.focus();
    else input.value?.select();
  },
  { immediate: true },
);

function ok() {
  const d = textDialog.value;
  if (d) d.resolve(d.initial === null ? null : value.value);
}
const cancel = () => textDialog.value?.resolve(null);
</script>

<template>
  <div v-if="textDialog" class="mask" @click.self="cancel" @keyup.esc="cancel">
    <form class="dialog box" role="dialog" aria-modal="true" @submit.prevent="ok">
      <div class="box-body">
        <p class="message">{{ textDialog.message }}</p>
        <input v-if="textDialog.initial !== null" ref="input" v-model="value" class="input" :aria-label="textDialog.message" />
        <div class="actions">
          <button v-if="textDialog.initial !== null" type="button" class="btn" @click="cancel">{{ $t("common.cancel") }}</button>
          <button ref="okButton" class="btn primary" :disabled="textDialog.initial !== null && !value.trim()">
            {{ textDialog.initial === null ? $t("common.ok") : $t("common.confirm") }}
          </button>
        </div>
      </div>
    </form>
  </div>
</template>

<style scoped>
.mask { position: fixed; inset: 0; background: rgba(40, 28, 14, 0.45); display: flex; align-items: center; justify-content: center; z-index: 50; }
.dialog { width: 460px; max-width: calc(100vw - 32px); margin: 0; }
.message { margin: 0 0 10px; white-space: pre-line; overflow-wrap: anywhere; line-height: 1.6; }
.input { width: 100%; box-sizing: border-box; }
.actions { display: flex; justify-content: flex-end; gap: 8px; margin-top: 12px; }
</style>
