<script setup lang="ts">
import { onBeforeUnmount, ref, watch } from "vue";
import { useRoute } from "vue-router";
import { api } from "../../api";
import type { ModHealth, ModHealthFile, ModIssue } from "../../api/types";
import { ask } from "../../utils";
import { notice } from "../../dialogs";
import { t, errKey, errText } from "../../i18n";
import { useVersionsStore } from "../../stores/versions";
import ModIssues from "../ModIssues.vue";

const props = defineProps<{ versionId: string; blocked: boolean; revision: number }>();
const emit = defineEmits<{ busy: [boolean] }>();
const versions = useVersionsStore();
const route = useRoute();
const result = ref<ModHealth | null>(null);
const checking = ref(false);
const busy = ref(false);
const error = ref("");
let seq = 0;
let active = true;
onBeforeUnmount(() => { active = false; });

async function check() {
  const request = ++seq;
  checking.value = true;
  error.value = "";
  try {
    const report = await api.modHealth(props.versionId);
    if (request === seq) result.value = report;
  } catch (e) {
    if (request === seq) { error.value = errText(e); result.value = null; }
  } finally {
    if (request === seq) checking.value = false;
  }
}
watch(() => route.query.health, (show) => { if (show) check(); }, { immediate: true });
watch(() => props.revision, () => { if (result.value || checking.value) check(); });

function newest(files: ModHealthFile[]) {
  const parts = files.map((f) => f.version.split("+")[0].split("."));
  const comparable = parts.every((v) => v.every((n) => /^\d+$/.test(n) && Number.isSafeInteger(+n)));
  let best = 0;
  for (let i = 1; i < files.length; i++) {
    let diff = 0;
    if (comparable) {
      for (let j = 0; !diff && j < Math.max(parts[i].length, parts[best].length); j++) {
        diff = Number(parts[i][j] ?? 0) - Number(parts[best][j] ?? 0);
      }
    }
    if ((diff || files[i].modified - files[best].modified) > 0) best = i;
  }
  return files[best];
}

async function install(issue: ModIssue) {
  const id = props.versionId;
  const jobId = t("health.job", { id });
  if (versions.jobs[jobId]?.status === "running") return;
  const job = versions.startJob(jobId, true);
  try {
    const plan = await api.modFixPlan(jobId, id, issue.files.map((f) => f.filename));
    if (!active || job.cancelling) return;
    job.cancellable = false;
    const details = [];
    if (plan.unknownFiles.length && !plan.items.length) details.push(t("health.unrecognized", { list: plan.unknownFiles.join(t("common.listComma")) }));
    if (plan.unresolved.length) details.push(t("resource.unresolved", { list: plan.unresolved.join(t("common.listComma")) }));
    if (plan.incompatible.length) details.push(t("resource.incompatible", { list: plan.incompatible.join(t("common.listComma")) }));
    if (!plan.items.length) {
      await notice([...details, t("health.manual", { id: issue.modId })].join("\n"));
      return;
    }
    const list = plan.items.map((i) => `${i.title} ${i.versionNumber} · ${i.file.filename}${i.compat?.status === 'problem' ? ` (${t('resource.compatBad')})` : ''}`).join("\n");
    if (!(await ask([...details, t("health.confirm", { list })].join("\n\n")))) return;
    if (!active || props.blocked || job.cancelling) return;
    job.cancellable = true;
    job.progress = null;
    job.report = await api.resourceInstall(jobId, "mod", id, plan);
    const failed = job.report.failed;
    if (failed.length && job.cancelling) {
      job.status = "failed";
      return;
    }
    if (failed.length) throw new Error(t("progress.filesFailed", { n: failed.length, reason: failed[0].reason }));
    job.status = "done";
    versions.resourcesRevision++;
  } catch (e) {
    if (errKey(e) === "err.cancelled") return;
    versions.failJob(job, e);
    throw e;
  } finally {
    if (job.status === "running") versions.dismiss(jobId);
  }
}

async function fix(issue: ModIssue, enable?: string) {
  if (busy.value || props.blocked || checking.value) return;
  busy.value = true;
  emit("busy", true);
  let changed = false;
  try {
    if (issue.kind === "duplicate") {
      const keep = newest(issue.files);
      if (!(await ask(t("health.confirmKeep", { file: keep.filename })))) return;
      for (const file of issue.files) {
        if (file === keep) continue;
        await api.localResourceToggle(props.versionId, "mod", file.filename, false);
        changed = true;
      }
    } else if (enable) {
      await api.localResourceToggle(props.versionId, "mod", enable, true);
      changed = true;
    } else await install(issue);
  } catch (e) {
    await notice(errText(e));
  } finally {
    if (changed) versions.resourcesRevision++;
    busy.value = false;
    emit("busy", false);
  }
}
</script>

<template>
  <div class="box-body health">
    <div class="summary">
      <button class="btn small" :disabled="checking || busy" @click="check">{{ checking ? $t('settings.checking') : $t('health.check') }}</button>
      <span v-if="error" class="error-text">{{ error }}</span>
      <template v-else-if="result">
        <span v-if="result.pending">{{ $t('err.resource.pending') }}</span>
        <b v-else-if="!result.issues.length" class="ok">{{ $t('health.clean') }}</b>
        <span v-if="!result.pending" class="muted">{{ $t('health.scope', { n: result.checked }) }}</span>
        <button class="btn small" :disabled="checking || busy" @click="result = null">{{ $t('common.collapse') }}</button>
      </template>
    </div>
    <ModIssues v-if="result && !result.pending" v-slot="{ issue }" :issues="result.issues">
      <button v-if="issue.kind === 'duplicate'" class="btn small" :disabled="blocked || busy || checking" @click="fix(issue)">{{ $t('health.keep') }}</button>
      <template v-else-if="issue.kind === 'missing'">
        <button v-for="file in issue.disabled" :key="file" class="btn small filename" :disabled="blocked || busy || checking" @click="fix(issue, file)">{{ $t('resources.enable') }} {{ file }}</button>
        <template v-if="!issue.disabled.length">
          <button class="btn small" :disabled="blocked || busy || checking" @click="fix(issue)">{{ $t('health.fix') }}</button>
          <RouterLink :to="{ path: '/resources', query: { version: versionId, kind: 'mod', q: issue.modId } }">{{ $t('health.search') }}</RouterLink>
        </template>
      </template>
    </ModIssues>
  </div>
</template>

<style scoped>
.health { padding-top: 0; }
.summary { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
.ok { color: var(--grass); }
.filename { white-space: normal; overflow-wrap: anywhere; }
</style>
