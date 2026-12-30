<script setup lang="ts">
import { ref, watch } from "vue";
import { useRouter } from "vue-router";
import { useGameStore } from "../stores/game";
import ModIssues from "./ModIssues.vue";

const game = useGameStore();
const router = useRouter();
const remember = ref(false);
const cancel = ref<HTMLButtonElement>();
watch(() => game.healthPrompt, () => {
  remember.value = false;
  cancel.value?.focus();
}, { flush: "post" });

function manage() {
  const prompt = game.healthPrompt;
  if (!prompt) return;
  prompt.answer(false, remember.value);
  router.push({ path: `/versions/${encodeURIComponent(prompt.versionId)}`, query: { tab: "mods", health: "1" } });
}
</script>

<template>
  <div v-if="game.healthPrompt" class="mask" @keyup.esc="game.healthPrompt?.answer(false, false)">
    <div class="box dialog" role="dialog" aria-modal="true" aria-labelledby="health-title">
      <div id="health-title" class="box-title">{{ $t("health.title", { id: game.healthPrompt.versionId }) }}</div>
      <div class="box-body list"><ModIssues :issues="game.healthPrompt.issues" /></div>
      <div class="box-body actions">
        <label><input v-model="remember" type="checkbox" /> {{ $t("health.remember") }}</label>
        <button ref="cancel" class="btn" @click="game.healthPrompt.answer(false, false)">{{ $t("common.cancel") }}</button>
        <button class="btn" @click="game.healthPrompt.answer(true, remember)">{{ $t("health.continue") }}</button>
        <button class="btn primary" @click="manage">{{ $t("health.manage") }}</button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.mask { position: fixed; inset: 0; background: color-mix(in srgb, var(--brown-dark) 45%, transparent); display: grid; place-items: center; z-index: 48; }
.dialog { width: min(670px, 94vw); max-height: 90vh; display: flex; flex-direction: column; margin: 0; overflow-wrap: anywhere; }
.list { overflow: auto; }
.actions { display: flex; align-items: center; justify-content: flex-end; gap: 8px; flex-wrap: wrap; }
label { margin-right: auto; }
</style>
