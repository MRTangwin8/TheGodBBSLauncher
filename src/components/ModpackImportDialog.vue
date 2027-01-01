<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import { useRouter } from "vue-router";
import { api } from "../api";
import type { MemoryInfo, ModpackPreview } from "../api/types";
import { useVersionsStore } from "../stores/versions";
import { useModpackStore } from "../stores/modpack";
import { loaderLabel, reservedVersionName } from "../utils";
import { errText, t } from "../i18n";

const props = defineProps<{ path: string }>();
const emit = defineEmits<{ close: [] }>();
const versions = useVersionsStore();
const modpack = useModpackStore();
const origin = modpack.downloaded?.path === props.path ? modpack.downloaded.origin : undefined;
modpack.downloaded = undefined;
const router = useRouter();

const preview = ref<ModpackPreview | null>(null);
const error = ref<string | null>(null);
const name = ref("");
const memory = ref<MemoryInfo | null>(null);

const formatLabel = { modrinth: "Modrinth (.mrpack)", curseforge: "CurseForge", mcbbs: "MCBBS" };
const fileName = computed(() => props.path.split(/[\\/]/).pop());

onMounted(async () => {
  const memoryPromise = api.memoryInfo().catch(() => null);
  try {
    preview.value = await api.modpackPreview(props.path);
    name.value = preview.value.suggestedName;
  } catch (e) {
    error.value = errText(e);
  }
  memory.value = await memoryPromise;
});

const nameError = computed(() => {
  const n = name.value.trim();
  if (!n) return t("install.nameEmpty");
  if (reservedVersionName(n)) return t("err.install.reserved", { name: n });
  if (/[\\/:*?"<>|]/.test(n)) return t("install.nameChars", { chars: '\\ / : * ? " < > |' });
  if (versions.installed.some((v) => v.id === n)) return t("install.nameTaken");
  return null;
});

async function start() {
  const n = name.value.trim();
  const job = versions.startJob(t("modpackImport.job", { name: n }));
  job.stage = "versionJson";
  emit("close");
  router.push("/download");
  try {
    job.resultId = await api.modpackImport(job.versionId, props.path, n, origin);
    job.status = "done";
  } catch (e) {
    versions.failJob(job, e);
  }
  await versions.loadInstalled();
}
</script>

<template>
  <div class="mask" @click.self="emit('close')">
    <div class="dialog box">
      <div class="box-title">
        {{ $t("download.importModpack") }}
        <a class="extra close" @click="emit('close')">×</a>
      </div>
      <div class="box-body">
        <p class="muted small">{{ fileName }}</p>
        <p v-if="error" class="error-text">{{ error }}</p>
        <div v-else-if="!preview" class="muted">{{ $t("modpackImport.reading") }}</div>
        <template v-else>
          <h3 class="pack-name">
            {{ preview.info.name || $t("modpackImport.unnamed") }} <span class="muted">{{ preview.info.version }}</span>
          </h3>
          <p v-if="preview.info.summary" class="summary">{{ preview.info.summary }}</p>
          <dl class="facts">
            <dt>{{ $t("modpackImport.format") }}</dt><dd>{{ formatLabel[preview.info.format] }}</dd>
            <dt>{{ $t("modpackImport.game") }}</dt>
            <dd>
              Minecraft {{ preview.info.mc }}
              <template v-if="preview.info.loader"> + {{ loaderLabel[preview.info.loader] }} {{ preview.info.loaderVersion }}</template>
            </dd>
            <dt v-if="preview.info.author">{{ $t("export.author") }}</dt><dd v-if="preview.info.author">{{ preview.info.author }}</dd>
            <dt>{{ $t("modpackImport.files") }}</dt><dd>{{ $t("modpackImport.fileCounts", { download: preview.info.fileCount, bundled: preview.info.overrideCount }) }}</dd>
            <dt v-if="preview.info.minMemoryMb">{{ $t("modpackImport.memory") }}</dt><dd v-if="preview.info.minMemoryMb">{{ $t("modpackImport.minMemory", { mb: preview.info.minMemoryMb }) }}</dd>
          </dl>
          <p v-if="memory && preview.info.minMemoryMb && preview.info.minMemoryMb > memory.totalMb * 0.75" class="mod-tip warn">
            {{ $t("modpackImport.memoryWarn", { mb: preview.info.minMemoryMb, total: memory.totalMb }) }}
          </p>
          <div v-for="w in preview.info.warnings" :key="w" class="mod-tip warn">{{ $t("common.modTip") }}{{ errText(w) }}</div>
          <div class="name-row">
            <label>{{ $t("install.name") }}</label>
            <input v-model="name" class="input" />
          </div>
          <p v-if="nameError" class="error-text small">{{ nameError }}</p>
          <p v-else class="muted small">{{ $t("modpackImport.isolated", { name: name.trim() }) }}</p>
        </template>
      </div>
      <div class="actions">
        <button class="btn" @click="emit('close')">{{ $t("common.cancel") }}</button>
        <button class="btn primary" :disabled="!preview || !!nameError" @click="start">{{ $t("modpackImport.start") }}</button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.mask { position: fixed; inset: 0; background: rgba(40, 28, 14, 0.45); display: flex; align-items: center; justify-content: center; z-index: 20; }
.dialog { width: 560px; max-width: calc(100vw - 32px); margin: 0; }
.close { font-size: 18px; line-height: 1; color: var(--text-muted); }
.small { font-size: 12px; margin: 4px 0; }
.pack-name { font-size: 18px; color: var(--brown-dark); margin: 4px 0; }
.summary { margin: 4px 0 10px; }
.facts { display: grid; grid-template-columns: 60px 1fr; gap: 4px 10px; margin: 8px 0; padding: 8px 10px; background: var(--bg-box-alt); border-radius: var(--radius); }
.facts dt { color: var(--text-muted); }
.facts dd { margin: 0; }
.warn { margin: 8px 0; }
.name-row { display: flex; align-items: center; gap: 8px; margin-top: 10px; }
.name-row label { color: var(--text-muted); white-space: nowrap; }
.name-row .input { flex: 1; font-family: var(--font-pixel); }
.actions { display: flex; justify-content: flex-end; gap: 8px; padding: 10px 12px; border-top: 1px solid var(--border); }
</style>
