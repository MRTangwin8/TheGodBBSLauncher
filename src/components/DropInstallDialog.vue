<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useRoute } from "vue-router";
import { api } from "../api";
import type { Dropped } from "../api/types";
import { useVersionsStore } from "../stores/versions";
import { ask, formatBytes, loaderLabel } from "../utils";
import { errText, t } from "../i18n";

const props = defineProps<{ paths: string[]; selected: string }>();
const emit = defineEmits<{ close: []; pack: [path: string]; busy: [value: boolean] }>();
const route = useRoute();
const versions = useVersionsStore();
const versionId = ref("");
const rows = ref<Dropped[]>([]);
const checked = ref<boolean[]>([]);
const selectable = (r: Dropped) => !!r.hash && !r.installed;
const loading = ref(true);
const busy = ref(false);
const jobId = ref("");
const error = ref("");
const result = ref("");
const chosen = computed(() => rows.value.filter((_, i) => checked.value[i]));
const hasPack = computed(() => rows.value.some((r) => r.kind === "modpack"));
const conflict = computed(() => {
  const names = new Set<string>();
  const ids = new Set<string>();
  for (const r of chosen.value) {
    const key = `${r.kind === 'shader' ? 'shader' : 'resource'}:${r.filename.toLowerCase()}`;
    if (names.has(key)) return t("err.resource.duplicate", { name: r.filename });
    if (r.modId && ids.has(r.modId)) return t("err.resource.dropDuplicate", { id: r.modId });
    names.add(key);
    if (r.modId) ids.add(r.modId);
  }
  return "";
});

// 首次只读清单，单个整合包无需依赖当前选中版本的完整性。
let seq = 0;
onBeforeUnmount(() => { seq++; });
onMounted(async () => {
  const current = ++seq;
  try {
    const list = await api.inspectDropped(props.paths);
    if (current !== seq) return;
    if (list.length === 1 && list[0].kind === "modpack") {
      emit("pack", list[0].path);
      return;
    }
    rows.value = list;
    if (!versions.installed.length) await versions.loadInstalled();
    if (current !== seq) return;
    versionId.value = [route.params.id, props.selected, versions.installed[0]?.id]
      .find((id): id is string => typeof id === "string" && versions.installedIds.has(id)) ?? "";
    if (!versionId.value) loading.value = false;
  } catch (e) {
    error.value = errText(e);
    loading.value = false;
  }
});

watch(versionId, async (id) => {
  const current = ++seq;
  loading.value = true;
  checked.value = [];
  error.value = "";
  try {
    const list = await api.inspectDropped(props.paths, id);
    if (current !== seq) return;
    rows.value = list;
    checked.value = list.map((r) => selectable(r) && r.kind !== "unknownJar" && r.compat?.status !== "problem");
  } catch (e) {
    if (current === seq) {
      rows.value = [];
      error.value = errText(e);
    }
  } finally {
    if (current === seq) loading.value = false;
  }
});

async function install() {
  if (busy.value || loading.value || !chosen.value.length || conflict.value) return;
  busy.value = true;
  emit("busy", true);
  error.value = "";
  try {
    const unknown = chosen.value.filter((r) => r.kind === "unknownJar");
    if (unknown.length && !(await ask(t("drop.confirmUnknown", { files: unknown.map((r) => r.filename).join(t("common.listSep")) })))) return;
    if (chosen.value.some((r) => r.compat?.status === "problem") && !(await ask(t("resource.confirmProblem")))) return;
    jobId.value = `${t("drop.title")} · ${versionId.value}`;
    const job = versions.startJob(jobId.value);
    const items = chosen.value.map(({ path, kind, hash, replaces }) => ({ path, kind, hash, replaces, allowUnknown: kind === "unknownJar" }));
    const report = await api.installDropped(jobId.value, versionId.value, items);
    result.value = t("drop.result", { n: report.downloaded, skipped: report.skipped + rows.value.filter((r) => r.installed).length });
    job.status = "done";
    job.doneText = result.value;
    versions.resourcesRevision++;
  } catch (e) {
    error.value = errText(e);
    const job = versions.jobs[jobId.value];
    if (job) {
      job.status = "failed";
      job.error = error.value;
    }
  } finally {
    jobId.value = "";
    busy.value = false;
    emit("busy", false);
  }
}
</script>

<template>
  <div class="mask" @click.self="!busy && emit('close')">
    <section class="dialog box" role="dialog" aria-modal="true" aria-labelledby="drop-title">
      <div id="drop-title" class="box-title">{{ $t("drop.title") }}</div>
      <div v-if="result" class="box-body">{{ result }}</div>
      <template v-else>
        <label v-if="versions.installed.length" class="box-body target">
          {{ $t("resources.installTo") }}
          <select v-model="versionId" class="input" :disabled="busy || !versionId">
            <option v-for="v in versions.installed" :key="v.id" :value="v.id">{{ v.id }} · {{ v.loader ? loaderLabel[v.loader] : $t('common.vanilla') }}</option>
          </select>
        </label>
        <div v-else-if="!loading" class="box-body">
          <i18n-t keypath="resources.noVersion"><RouterLink to="/download" @click="emit('close')">{{ $t("nav.download") }}</RouterLink></i18n-t>
        </div>
        <div v-if="loading" class="box-body muted">{{ $t("resources.scanning") }}</div>
        <div v-else class="files">
          <label v-for="(r, i) in rows" :key="i" class="file" :title="r.path">
            <input v-model="checked[i]" type="checkbox" :disabled="busy || !selectable(r) || !versionId" />
            <span>
              <b>{{ r.name }}</b> <span v-if="r.name !== r.filename" class="muted">{{ r.filename }}</span>
              <span class="details muted">{{ $t(`drop.kind.${r.kind}`) }} · {{ formatBytes(r.size) }}
                <template v-if="r.loaders.length"> · {{ r.loaders.map((l) => loaderLabel[l]).join(' / ') }}</template>
                <template v-if="r.modId"> · {{ r.modId }}</template>
              </span>
              <span v-if="r.installed" class="details muted">{{ $t("drop.installed") }}</span>
              <span v-else-if="r.issue" class="details" :class="r.issue === 'shader' ? 'muted' : 'error-text'">{{ $t(`drop.issue.${r.issue}`) }}</span>
              <span v-if="r.replaces.length && selectable(r)" class="details replace">{{ $t("drop.replaces", { files: r.replaces.join($t('common.listSep')) }) }}</span>
              <span v-if="r.compat?.status === 'problem'" class="details error-text">{{ $t("resource.compatBad") }}<template v-if="r.compat.problems.length"> · {{ r.compat.problems.join($t('common.listSep')) }}</template></span>
              <span v-else-if="r.compat?.status === 'ok'" class="details ok">{{ $t("resource.compatOk") }}</span>
              <span v-else-if="r.compat" class="details muted">{{ $t("log.unknown") }}</span>
            </span>
          </label>
        </div>
      </template>
      <div v-if="hasPack" class="box-body muted">{{ $t("drop.pack") }}</div>
      <div v-if="error || conflict" class="box-body error-text">{{ error || conflict }}</div>
      <div class="actions">
        <button v-if="!busy" class="btn" @click="emit('close')">{{ $t("common.close") }}</button>
        <button v-else-if="jobId" class="btn" :disabled="versions.jobs[jobId]?.cancelling" @click="versions.cancel(jobId)">{{ $t("common.cancel") }}</button>
        <button v-if="!result && versionId" class="btn primary" :disabled="busy || loading || !chosen.length || !!conflict" @click="install">
          {{ busy ? $t("download.installing") : $t("drop.install", { n: chosen.length }) }}
        </button>
      </div>
    </section>
  </div>
</template>

<style scoped>
.mask { position: fixed; inset: 0; background: color-mix(in srgb, var(--wood-dark) 45%, transparent); display: grid; place-items: center; z-index: 30; }
.dialog { display: flex; flex-direction: column; width: min(620px, calc(100vw - 32px)); max-height: calc(100vh - 48px); margin: 0; background: var(--bg-box-solid); overflow-wrap: anywhere; }
.target, .actions, .file { display: flex; align-items: center; gap: 10px; }
.target select { min-width: 0; flex: 1; }
.files { overflow: auto; min-height: 0; }
.file { align-items: baseline; padding: 10px 14px; border-top: 1px dashed var(--border); }
.file:hover { background: var(--bg-box-alt); }
.file input { flex: none; accent-color: var(--grass); }
.details { display: block; margin-top: 3px; font-size: 12px; }
.ok { color: var(--grass); }
.replace { font-weight: bold; color: var(--brown-dark); }
.actions { justify-content: flex-end; padding: 10px 12px; border-top: 1px solid var(--border); }
</style>
