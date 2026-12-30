<script setup lang="ts">
import { onMounted } from "vue";
import { useRouter } from "vue-router";
import { useVersionsStore } from "../stores/versions";
import { api } from "../api";
import { ref } from "vue";
import ModpackExportDialog from "../components/ModpackExportDialog.vue";
import { useGameStore } from "../stores/game";
import { useAccountsStore } from "../stores/accounts";
import { ask, formatBytes, formatDate, kindLabel, loaderLabel, reservedVersionName } from "../utils";
import { askText, notice } from "../dialogs";
import { useSettingsStore } from "../stores/settings";
import { errKey, errText, t } from "../i18n";
import { isMac } from "../platform";
import { isStore } from "../edition";

/** 桌面快捷方式：Windows / Linux 的普通版 */
const canShortcut = !isMac && !isStore;
async function shortcut(id: string) {
  try {
    const path = await api.createShortcut(id);
    await notice(t("versions.shortcutDone", { path }));
  } catch (e) {
    await notice(errText(e));
  }
}

const versions = useVersionsStore();
const game = useGameStore();
const accounts = useAccountsStore();
const router = useRouter();
const exportFor = ref<string | null>(null);
/** 展开了「更多」的那一行：不常用的操作放在行下面，窗口再窄也点得到 */
const expanded = ref<string | null>(null);
const settings = useSettingsStore();
onMounted(() => versions.loadInstalled());

async function rename(id: string) {
  const next = (await askText(t("versions.renamePrompt", { id }), id))?.trim();
  if (!next || next === id) return;
  if (reservedVersionName(next)) return notice(t("err.install.reserved", { name: next }));
  try {
    await api.renameVersion(id, next);
    if (expanded.value === id) expanded.value = next;
    // 「上次启动的版本」和首页快捷按钮里的名字由后端一起改了
    await settings.load();
    await versions.loadInstalled();
  } catch (e) {
    await notice(errText(e));
  }
}

/** 复制版本：大的整合包可能要复制一阵，借进度浮窗显示 */
async function copy(id: string) {
  const next = (await askText(t("versions.copyPrompt", { id }), `${id} (2)`))?.trim();
  if (!next || next === id) return;
  if (reservedVersionName(next)) return notice(t("err.install.reserved", { name: next }));
  const job = versions.startJob(t("versions.copyJob", { id, name: next }), false);
  try {
    await api.copyVersion(id, next);
    job.status = "done";
    job.resultId = next;
  } catch (e) {
    job.status = "failed";
    job.error = errText(e);
  }
  await versions.loadInstalled();
}

/** 删除：先说清楚里面有什么，默认进回收站；进不了回收站再单独确认一次彻底删除 */
async function remove(id: string) {
  try {
    const info = await api.versionDeleteInfo(id);
    if (info.dependents.length) {
      await notice(t("err.install.hasDependents", { id, list: info.dependents.join(t("common.listComma")) }));
      return;
    }
    const lines = [t("versions.deleteConfirm", { id, size: formatBytes(info.bytes) })];
    if (info.worlds) lines.push(t("versions.deleteWorlds", { n: info.worlds }));
    if (info.backups) lines.push(t("versions.deleteBackups", { n: info.backups }));
    lines.push(t("versions.deleteTrash"));
    if (!(await ask(lines.join("\n\n")))) return;
    try {
      await api.deleteVersion(id, false);
    } catch (e) {
      if (errKey(e) !== "err.install.trash") throw e;
      if (!(await ask(t("versions.deletePermanent", { id, err: errText(e) })))) return;
      await api.deleteVersion(id, true);
    }
    expanded.value = null;
    await settings.load();
  } catch (e) {
    await notice(errText(e));
  }
  await versions.loadInstalled();
}

const isRunning = (id: string) => game.running.some((r) => r.versionId === id);
const isBusy = (id: string) => versions.jobs[id]?.status === "running";

async function launch(id: string) {
  if (!accounts.selected) {
    router.push("/account");
    return;
  }
  if (await game.launch(id)) router.push("/log");
}
</script>

<template>
  <div class="box">
    <div class="box-title">
      {{ $t("nav.versions") }}
      <span class="extra">
        <template v-if="accounts.selected"><i18n-t keypath="versions.currentAccount"><b>{{ accounts.selected.name }}</b></i18n-t> · </template>
        <a @click="versions.loadInstalled()">{{ $t("common.refresh") }}</a>
      </span>
    </div>
    <div v-if="game.error" class="box-body">
      <div class="mod-tip">{{ $t("common.modTip") }}{{ $t("common.launchFailed", { err: errText(game.error) }) }}</div>
    </div>
    <table class="thread-table">
      <thead>
        <tr><th>{{ $t("common.thread") }}</th><th>{{ $t("versions.gameVersion") }}</th><th class="num">{{ $t("common.released") }}</th><th class="num">{{ $t("common.actions") }}</th></tr>
      </thead>
      <tbody>
        <template v-for="v in versions.installed" :key="v.id">
        <tr>
          <td>
            <span v-if="v.loader" class="tag" :class="'ld-' + v.loader">{{ loaderLabel[v.loader] }}</span>
            <span v-else class="tag" :class="v.kind">{{ kindLabel(v.kind) }}</span>
            <span v-if="v.optifine" class="tag ld-optifine" :title="v.optifine">OptiFine</span>
            <RouterLink :to="`/versions/${encodeURIComponent(v.id)}`" class="name" :title="$t('versions.manageTip')"><b>{{ v.id }}</b></RouterLink>
            <span v-if="!v.hasJar" class="error-text"> {{ $t("versions.noJar") }}</span>
            <span v-else-if="v.incomplete" class="error-text" :title="$t('download.incompleteTip')"> {{ $t("download.incomplete") }}</span>
            <span v-if="game.running.some((r) => r.versionId === v.id)" class="playing">● {{ $t("versions.playing") }}</span>
          </td>
          <td class="muted">{{ v.mcVersion ?? v.inheritsFrom ?? "-" }}</td>
          <td class="num">{{ formatDate(v.releaseTime) }}</td>
          <td class="num actions">
            <button
              class="btn small primary"
              :disabled="!!game.launching"
              :title="accounts.selected ? '' : $t('versions.addAccountFirst')"
              @click="launch(v.id)"
            >
              {{ game.launching === v.id ? $t("launchHome.launching") : $t("common.launch") }}
            </button>
            <button v-if="v.incomplete" class="btn small" :disabled="isBusy(v.id)" @click="versions.repair(v.id)">{{ $t("download.resume") }}</button>
            <RouterLink :to="`/versions/${encodeURIComponent(v.id)}`" class="btn small">{{ $t("versions.manage") }}</RouterLink>
            <button class="btn small" :aria-expanded="expanded === v.id" @click="expanded = expanded === v.id ? null : v.id">
              {{ $t("versions.more") }} {{ expanded === v.id ? "▴" : "▾" }}
            </button>
          </td>
        </tr>
        <tr v-if="expanded === v.id" class="more-row">
          <td colspan="4">
            <div class="more">
              <button class="btn small" :title="$t('versions.repairTip')" :disabled="isBusy(v.id) || isRunning(v.id)" @click="versions.repair(v.id)">{{ $t("common.completeFiles") }}</button>
              <button class="btn small" :disabled="isRunning(v.id) || isBusy(v.id)" @click="rename(v.id)">{{ $t("versions.rename") }}</button>
              <button class="btn small" :disabled="isRunning(v.id) || isBusy(v.id)" @click="copy(v.id)">{{ $t("versions.copy") }}</button>
              <button v-if="canShortcut" class="btn small" :title="$t('versions.shortcutTip')" @click="shortcut(v.id)">{{ $t("versions.shortcut") }}</button>
              <button class="btn small" @click="exportFor = v.id">{{ $t("versions.export") }}</button>
              <button class="btn small danger" :disabled="isRunning(v.id) || isBusy(v.id)" @click="remove(v.id)">{{ $t("common.delete") }}</button>
            </div>
          </td>
        </tr>
        </template>
        <tr v-if="!versions.installed.length">
          <td colspan="4" class="muted"><i18n-t keypath="versions.empty"><RouterLink to="/download">{{ $t("nav.download") }}</RouterLink></i18n-t></td>
        </tr>
      </tbody>
    </table>
  </div>
  <ModpackExportDialog v-if="exportFor" :version-id="exportFor" @close="exportFor = null" />
</template>

<style scoped>
.actions { display: flex; gap: 6px; justify-content: flex-end; }
.more { display: flex; flex-wrap: wrap; gap: 6px; justify-content: flex-end; }
.danger { color: var(--red); }
.playing { color: var(--grass); font-size: 12px; margin-left: 6px; }
.name { color: var(--text); }
.tag.ld-fabric { background: #b39b72; }
.tag.ld-quilt { background: #8e5fb4; }
.tag.ld-forge { background: #3e4b61; }
.tag.ld-neoforge { background: #d2691e; }
.tag.ld-optifine { background: #a33b3b; margin-left: 4px; }
</style>
