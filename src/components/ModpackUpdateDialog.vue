<script setup lang="ts">
import { computed, ref } from "vue";
import { open } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { api, inTauri } from "../api";
import type { InstalledVersion, ModpackInfo, ModpackOrigin, Project, ResourceSource, ResourceVersion } from "../api/types";
import { useModpackStore } from "../stores/modpack";
import { useVersionsStore } from "../stores/versions";
import { ask, formatDate, loaderLabel, releaseType } from "../utils";
import { notice } from "../dialogs";
import { errKey, errText, t } from "../i18n";

const props = defineProps<{ instance: InstalledVersion; pack: ModpackOrigin; baseline: boolean; dirty: boolean }>();
const store = useModpackStore();
const versions = useVersionsStore();
const mode = ref<"link" | "update" | null>(null);
const loading = ref(false);
const error = ref("");
const source = ref<ResourceSource>(props.pack.source ?? "modrinth");
const query = ref(props.pack.name);
const projects = ref<Project[]>([]);
const project = ref("");
const list = ref<ResourceVersion[]>([]);
const selected = ref("");
const recommended = ref<string | null>();
const missing = ref(false);
const local = ref("");
const preview = ref<ModpackInfo>();
const linked = computed(() => props.baseline && props.pack.source && props.pack.projectId && props.pack.versionId);
const busy = computed(() => store.updating.includes(props.instance.id));
const chosen = computed(() => list.value.find(v => v.id === selected.value));
const mc = computed(() => props.instance.mcVersion ?? props.instance.inheritsFrom ?? props.instance.id);
const targetMc = computed(() => preview.value?.mc ?? chosen.value?.gameVersions.join(", ") ?? "");
const targetLoader = computed(() => preview.value ? (preview.value.loader ? `${loaderLabel[preview.value.loader]} ${preview.value.loaderVersion ?? ""}` : t("common.vanilla"))
  : chosen.value?.loaders.map(l => loaderLabel[l] ?? l).join(", ") || t("log.unknown"));
const changed = computed(() => preview.value ? preview.value.mc !== mc.value : !chosen.value?.gameVersions.includes(mc.value));
const changelogs = ref<Record<string, string>>({});
const changesUrl = computed(() => changelogs.value[selected.value]);
function changes() {
  if (inTauri) void openUrl(changesUrl.value).catch(e => notice(errText(e)));
  else window.open(changesUrl.value, "_blank", "noopener,noreferrer");
}
let request = 0;
function reset() {
  request++;
  loading.value = false;
  error.value = local.value = selected.value = "";
  list.value = [];
  preview.value = undefined;
  recommended.value = null;
  missing.value = false;
  changelogs.value = {};
}
async function load(search = false) {
  reset();
  const seq = request;
  loading.value = true;
  try {
    if (mode.value === "link") {
      if (search) {
        projects.value = [];
        project.value = "";
        const page = await api.resourceSearch(source.value, { query: query.value, kind: "modpack", gameVersion: null, loader: null, sort: "relevance", offset: 0, limit: 30 });
        if (seq !== request) return;
        projects.value = page.hits;
        project.value = page.hits[0]?.id ?? "";
      }
      const hit = projects.value.find(p => p.id === project.value);
      if (!hit) return;
      const items = await api.modpackVersions(hit.source, hit.id);
      if (seq !== request) return;
      list.value = items;
      selected.value = items.find(v => v.versionNumber === props.pack.version || v.name === props.pack.version)?.id ?? "";
    } else {
      const data = await api.modpackUpdates(props.instance.id);
      if (seq !== request) return;
      list.value = data.versions;
      missing.value = data.currentMissing;
      changelogs.value = data.changelogs;
      recommended.value = data.recommended;
      selected.value = data.recommended ?? "";
    }
  } catch (e) { if (seq === request) error.value = errText(e); }
  finally { if (seq === request) loading.value = false; }
}
function show(next: "link" | "update") {
  mode.value = next;
  void load(true);
}
async function pick(old: boolean) {
  if (!old && !props.baseline) { show("link"); return; }
  try {
    const file = inTauri ? await open({ multiple: false, filters: [{ name: t("common.modpack"), extensions: ["mrpack", "zip"] }] }) : old ? "old.zip" : "update.zip";
    if (typeof file !== "string") return;
    reset();
    const seq = request;
    const data = await api.modpackPreview(file);
    if (seq !== request) return;
    local.value = file;
    preview.value = data.info;
    mode.value = old ? "link" : "update";
  } catch (e) { await notice(errText(e)); }
}
function close() { reset(); mode.value = null; }
async function start() {
  const v = chosen.value, file = local.value, link = mode.value === "link", id = props.instance.id;
  if (busy.value || (!file && !v?.file)) return;
  if (!(await ask(t(link ? "packUpdate.confirmLink" : "packUpdate.confirm", { name: id, version: preview.value?.version || v?.versionNumber || file })))) return;
  close();
  store.updating.push(id);
  const jobId = t(link ? "packUpdate.linking" : "packUpdate.updating", { name: id });
  const job = versions.startJob(jobId);
  try {
    if (link) {
      await api.modpackLink(jobId, id, v, file || undefined);
    } else {
      store.reports.push(await api.modpackUpdate(jobId, id, v, file || undefined));
      versions.resourcesRevision++;
    }
    versions.dismiss(jobId);
    await versions.loadInstalled().catch(e => notice(errText(e)));
    store.revision.set(id, (store.revision.get(id) ?? 0) + 1);
    if (link) await notice(t("packUpdate.linked"));
  } catch (e) {
    job.status = "failed";
    job.error = errText(e);
    if (errKey(e) === "err.install.renameStuck") {
      job.cancelling = false;
      await versions.loadInstalled().catch(error => notice(errText(error)));
    }
  }
  finally { store.updating = store.updating.filter(item => item !== id); }
}
</script>

<template>
  <section class="pack">
    <div class="line"><b>{{ $t("common.modpack") }}</b><span>{{ pack.name }} · {{ pack.version || pack.format }}</span>
      <button class="btn small primary" :disabled="dirty || busy" @click="show(linked ? 'update' : 'link')">{{ linked ? $t("settings.checkUpdate") : $t("packUpdate.link") }}</button>
      <button class="btn small" :disabled="dirty || busy" @click="pick(false)">{{ $t("packUpdate.local") }}</button>
    </div>
    <p v-if="dirty" class="muted">{{ $t("packUpdate.save") }}</p>
    <p v-else-if="!linked" class="muted">{{ $t(baseline ? "packUpdate.noPlatform" : "packUpdate.noBase") }}</p>
  </section>
  <Teleport to="body">
    <div v-if="mode" class="mask" @click.self="close">
      <div class="box dialog" role="dialog" aria-modal="true">
        <div class="box-title">{{ $t(mode === 'link' ? 'packUpdate.link' : 'packUpdate.title') }} · {{ pack.name }} {{ pack.version }}<a class="extra" @click="close">×</a></div>
        <div class="box-body content">
          <template v-if="mode === 'link'">
            <p>{{ $t("packUpdate.hint") }}</p>
            <form class="line" @submit.prevent="load(true)">
              <select v-model="source" class="input" @change="load(true)"><option value="modrinth">Modrinth</option><option value="curseforge">CurseForge</option></select>
              <input v-model="query" class="input grow" :placeholder="$t('resources.search.modpack')" />
              <button class="btn">{{ $t("resources.searchBtn") }}</button>
            </form>
            <button class="btn small" @click="pick(true)">{{ $t("packUpdate.oldFile") }}</button>
            <select v-if="projects.length && !local" v-model="project" class="input wide" @change="load()">
              <option v-for="p in projects" :key="p.id" :value="p.id">{{ p.title }} · {{ p.author }}</option>
            </select>
          </template>
          <p v-if="error" class="error-text">{{ error }}</p>
          <p v-else-if="loading" class="muted">{{ $t("download.loading") }}</p>
          <template v-else>
            <p v-if="missing" class="mod-tip">{{ $t("packUpdate.missing", { version: pack.version || pack.name }) }}</p>
            <p v-if="preview">{{ preview.name }} {{ preview.version }} · {{ local }}</p>
            <p v-else-if="!list.length" class="muted">{{ $t(mode === 'link' || missing ? 'modpackVersion.none' : 'packUpdate.latest') }}</p>
            <select v-else v-model="selected" class="input wide">
              <option value="" disabled>{{ $t("packUpdate.choose") }}</option>
              <option v-for="v in list" :key="v.id" :value="v.id">{{ v.id === recommended ? $t("packUpdate.recommended") : "" }} {{ v.versionNumber }} · MC {{ v.gameVersions.join(", ") || $t("log.unknown") }} · {{ releaseType(v.releaseType) }} · {{ formatDate(v.published) }}</option>
            </select>
            <template v-if="chosen || preview">
              <p v-for="warning in preview?.warnings" :key="warning" class="mod-tip warn">{{ $t("common.modTip") }}{{ errText(warning) }}</p>
              <p class="env">{{ mc }} · {{ instance.loader ? loaderLabel[instance.loader] : $t("common.vanilla") }} → {{ targetMc || $t("log.unknown") }} · {{ targetLoader }}</p>
              <a v-if="changesUrl" @click="changes">{{ $t("packUpdate.changes") }}</a>
              <p v-if="chosen && !chosen.file" class="error-text">{{ $t("resource.restricted") }}</p>
              <template v-if="mode === 'update'">
                <p>{{ $t("packUpdate.explain") }}</p>
                <p v-if="changed" class="mod-tip">{{ $t("packUpdate.world") }}</p>
              </template>
            </template>
          </template>
          <div class="line actions"><button class="btn" @click="close">{{ $t("common.cancel") }}</button>
            <button class="btn primary" :disabled="loading || (!local && !chosen?.file)" @click="start">{{ $t(mode === 'link' ? 'packUpdate.set' : 'packUpdate.start') }}</button>
          </div>
        </div>
      </div>
    </div>
  </Teleport>
</template>

<style scoped>
.pack, .env { padding: 10px 12px; background: var(--bg-box-alt); border-radius: var(--radius); }
.pack p { margin: 6px 0 0; }
.line { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
.line span, .grow { flex: 1; min-width: 100px; overflow-wrap: anywhere; }
.mask { position: fixed; inset: 0; background: color-mix(in srgb, var(--text) 28%, transparent); z-index: 30; display: grid; place-items: center; }
.dialog { width: min(560px, 94vw); margin: 0; }
.content { max-height: 72vh; overflow: auto; overflow-wrap: anywhere; }
.content > * { margin: 0 0 12px; }
.content .actions { justify-content: end; margin: 14px 0 0; }
.wide { display: block; width: 100%; }
</style>
