<script setup lang="ts">
import { computed, watch } from "vue";
import { useRoute, useRouter } from "vue-router";
import { useGameStore } from "../stores/game";

// 游戏崩溃时人不在日志页：弹一条提示，点进去看版主分析。在日志页就不用弹，那里直接看得到
const game = useGameStore();
const route = useRoute();
const router = useRouter();
const run = computed(() => (game.crashed ? (game.runs[game.crashed] ?? null) : null));

watch(
  [() => route.path, () => game.crashed],
  ([path]) => {
    if (path === "/log" && game.crashed) {
      game.current = game.crashed;
      game.crashed = null;
    }
  },
  { immediate: true },
);
</script>

<template>
  <div v-if="run" class="crash-notice box" role="alert">
    <span>💥 {{ $t(run.code === 0 ? "log.loadNotice" : "log.crashNotice", { id: run.versionId }) }}</span>
    <button class="btn small primary" @click="router.push('/log')">{{ $t("log.viewReason") }}</button>
    <a class="close" :title="$t('common.close')" @click="game.crashed = null">×</a>
  </div>
</template>

<style scoped>
.crash-notice { position: fixed; top: 52px; left: 50%; transform: translateX(-50%); z-index: 15; margin: 0; display: flex; align-items: center; gap: 12px; padding: 8px 14px; max-width: calc(100vw - 32px); background: var(--bg-box-solid); border-color: var(--red); }
.crash-notice span { overflow-wrap: anywhere; }
.close { font-size: 16px; line-height: 1; color: var(--text-muted); }
</style>
