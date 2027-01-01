<script setup lang="ts">
import { ask } from "../utils";
import { computed, onMounted, ref, shallowRef, watch } from "vue";
import type { ModName } from "../mod-search";
import { useRoute } from "vue-router";
import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
import { api, inTauri } from "../api";
import type { CompatReport, LocalResource, Project, ResourceKind, ResourceSource, SearchPage, SortBy, TargetInfo } from "../api/types";
import { useVersionsStore } from "../stores/versions";
import { useGameStore } from "../stores/game";
import { formatBytes, formatDate, loaderLabel } from "../utils";
import ResourceDialog from "../components/ResourceDialog.vue";
import CommunitySources from "../components/CommunitySources.vue";
import ModpackVersionDialog from "../components/ModpackVersionDialog.vue";
import { browseCommunity } from "../community";
import { errText, locale, t } from "../i18n";
import { isChineseModQuery } from "../mod-query";

const versions = useVersionsStore();
const game = useGameStore();
const route = useRoute();

const versionId = ref<string>("");
const kind = ref<ResourceKind>("mod");
const source = ref<ResourceSource | "klpbbs">("modrinth");
const tab = ref<"browse" | "installed" | "community">("browse");
const query = ref(typeof route.query.q === "string" ? route.query.q : "");
const names = shallowRef<typeof import("../mod-search")>();
const candidates = ref<ModName[]>([]);
const translated = ref("");
const searched = ref("");
const suggestEnglish = ref(false);
// undefined 自动选择，空串明确按原文搜。翻页和切来源时保留用户的选择。
const choice = ref<string>();
watch(query, () => { choice.value = undefined; }, { flush: "sync" });
watch([kind, locale], async () => {
  if (kind.value === "mod" && locale.value === "zh-CN") names.value = await import("../mod-search");
}, { immediate: true });

function title(text: string, slug: string | null) {
  const zh = kind.value === "mod" && locale.value === "zh-CN" && slug && names.value?.displayName(slug);
  return zh && !text.includes(zh) ? `${zh} ${text}` : text;
}

function choose(en: string) {
  query.value = searched.value;
  choice.value = en;
  offset.value = 0;
  search();
}
const sort = ref<SortBy>("relevance");
const PAGE = 20;
const offset = ref(0);

const target = ref<TargetInfo | null>(null);
const page = ref<SearchPage | null>(null);
const searching = ref(false);
const error = ref<string | null>(null);
const dialog = ref<Project | null>(null);
const modpackDialog = ref<Project | null>(null);
// CurseForge 是否走镜像；整合包不选安装目标，沿用最近一次读到的值
const cfMirror = ref(false);

const local = ref<LocalResource[]>([]);
const localLoading = ref(false);
const locked = computed(() => game.launching === versionId.value || game.running.some(r => r.versionId === versionId.value));
const compat = ref<Record<string, CompatReport>>({});
const checking = ref(false);

async function checkCompat() {
  const seq = localSeq;
  checking.value = true;
  error.value = null;
  try {
    const list = await api.localCompat(versionId.value);
    if (seq !== localSeq) return;
    compat.value = Object.fromEntries(list.map((c) => [c.filename, c.report]));
  } catch (e) {
    if (seq === localSeq) error.value = errText(e);
  } finally {
    if (seq === localSeq) checking.value = false;
  }
}

const kinds: ResourceKind[] = ["mod", "resourcepack", "shader", "modpack"];

// 整合包自带游戏版本：不选安装目标、不按已装版本筛选，下载后走整合包导入
const isModpack = computed(() => kind.value === "modpack");
const placeholder = computed(() => t(`resources.search.${kind.value}`));

async function openMemorial() {
  error.value = null;
  try {
    await browseCommunity("memorialResources");
  } catch (e) {
    error.value = errText(e);
  }
}

onMounted(async () => {
  if (!versions.installed.length) await versions.loadInstalled();
  // 从首页「管理模组」进来时带着版本；否则选第一个装了加载器的版本
  const wanted = route.query.version as string | undefined;
  // 从版本管理的「资源包 / 光影」进来时带着类型
  const wantedKind = kinds.find((k) => k === route.query.kind);
  if (wantedKind) kind.value = wantedKind;
  versionId.value = (versions.installed.find((v) => v.id === wanted) ?? versions.installed.find((v) => v.loader) ?? versions.installed[0])?.id ?? "";
  if (!versionId.value) await search();
});

const isVanillaMod = computed(() => kind.value === "mod" && target.value && !target.value.loader);

let localSeq = 0;
watch([versionId, kind], loadTarget);

async function loadTarget() {
  ++searchSeq;
  const seq = ++localSeq;
  local.value = [];
  compat.value = {};
  checking.value = false;
  localLoading.value = !!versionId.value && !isModpack.value;
  target.value = null;
  error.value = null;
  if (isModpack.value || !versionId.value) {
    if (isModpack.value && tab.value === "installed") tab.value = "browse";
    offset.value = 0;
    await refresh();
    return;
  }
  try {
    const next = await api.resourceTarget(versionId.value, kind.value);
    if (seq !== localSeq) return;
    target.value = next;
    cfMirror.value = target.value.curseforgeViaMirror;
  } catch (e) {
    if (seq !== localSeq) return;
    error.value = errText(e);
    searching.value = false;
    localLoading.value = false;
    return;
  }
  offset.value = 0;
  await refresh();
}

watch([source, sort], () => {
  offset.value = 0;
  search();
});

watch(tab, refresh);
watch(() => versions.resourcesRevision, () => { if (tab.value === "installed") loadLocal(); });

async function refresh() {
  if (tab.value === "browse") await search();
  else if (tab.value === "installed") await loadLocal();
}

// 连着换条件时，先发的请求可能后回来：只认最后一次的结果
let searchSeq = 0;
async function search() {
  if (tab.value !== "browse") return;
  const seq = ++searchSeq;
  searching.value = true;
  error.value = null;
  const original = query.value;
  const chosen = choice.value;
  const chinese = kind.value === "mod" && isChineseModQuery(original, locale.value);
  suggestEnglish.value = false;
  translated.value = "";
  try {
    const matches = chinese ? (await import("../mod-search")).matchModName(original) : [];
    if (seq !== searchSeq) return;
    const en = matches.length ? chosen ?? matches[0].en : "";
    const searchQuery = {
      query: en || original,
      kind: kind.value,
      gameVersion: isModpack.value ? null : target.value?.mcVersion ?? null,
      loader: kind.value === "mod" ? target.value?.loader ?? null : null,
      sort: sort.value,
      offset: offset.value,
      limit: PAGE,
    };
    const got = source.value === "klpbbs"
      ? await api.klpbbsSearch(searchQuery)
      : await api.resourceSearch(source.value, searchQuery);
    if (seq !== searchSeq) return;
    page.value = got;
    searched.value = original;
    translated.value = en;
    candidates.value = matches.filter((m) => m.en !== en);
    suggestEnglish.value = chinese && !matches.length && source.value !== "klpbbs" && !got.hits.length;
  } catch (e) {
    if (seq !== searchSeq) return;
    error.value = errText(e);
    page.value = null;
  } finally {
    if (seq === searchSeq) searching.value = false;
  }
}

function go(delta: number) {
  offset.value = Math.max(0, offset.value + delta * PAGE);
  search();
}

async function loadLocal() {
  if (!versionId.value || isModpack.value) return;
  if (!target.value) {
    if (!localLoading.value) await loadTarget();
    return;
  }
  const seq = ++localSeq;
  error.value = null;
  checking.value = false;
  compat.value = {};
  localLoading.value = true;
  try {
    const list = await api.localResources(versionId.value, kind.value);
    if (seq === localSeq) local.value = list;
  } catch (e) {
    if (seq === localSeq) error.value = errText(e);
  } finally {
    if (seq === localSeq) localLoading.value = false;
  }
}

async function toggle(r: LocalResource) {
  const id = versionId.value, type = kind.value, seq = localSeq;
  if (locked.value) return;
  try {
    const filename = await api.localResourceToggle(id, type, r.filename, !r.enabled);
    if (seq !== localSeq) return;
    r.filename = filename;
    r.enabled = !r.enabled;
  } catch (e) {
    if (seq === localSeq) error.value = errText(e);
  }
}

async function remove(r: LocalResource) {
  const id = versionId.value, type = kind.value, seq = localSeq;
  if (locked.value) return;
  if (!(await ask(t("resources.confirmDelete", { name: r.title ?? r.filename })))) return;
  if (seq !== localSeq || locked.value) return;
  try {
    await api.localResourceDelete(id, type, r.filename);
    if (seq !== localSeq) return;
    local.value = local.value.filter((x) => x !== r);
  } catch (e) {
    if (seq === localSeq) error.value = errText(e);
  }
}

function open(url: string) {
  if (inTauri) openUrl(url);
  else window.open(url, "_blank");
}

function openFolder() {
  if (target.value && inTauri) revealItemInDir(target.value.dir);
}

function formatCount(n: number) {
  if (locale.value !== "zh-CN") return new Intl.NumberFormat(locale.value, { notation: "compact", maximumFractionDigits: 1 }).format(n);
  return n >= 10000 ? `${(n / 10000).toFixed(n >= 1e6 ? 0 : 1)} 万` : String(n);
}
</script>

<template>
  <div class="box">
    <div class="box-title">
      {{ $t("nav.resources") }}
      <span v-if="tab !== 'community' && !isModpack && versions.installed.length" class="extra target">
        {{ $t("resources.installTo") }}
        <select v-model="versionId" class="input small-select">
          <option v-for="v in versions.installed" :key="v.id" :value="v.id">
            {{ v.id }} ({{ v.loader ? loaderLabel[v.loader] : $t("common.vanilla") }}{{ v.mcVersion && v.mcVersion !== v.id ? ` · ${v.mcVersion}` : "" }})
          </option>
        </select>
        <template v-if="target">
          <span class="muted">MC {{ target.mcVersion }} · {{ target.loader ? loaderLabel[target.loader] : $t("common.vanilla") }}</span>
        </template>
      </span>
    </div>

    <div class="toolbar">
      <div v-if="tab !== 'community'" class="tabs">
        <a v-for="k in kinds" :key="k" :class="{ active: kind === k }" @click="kind = k">{{ $t(`resources.kind.${k}`) }}</a>
      </div>
      <div class="tabs">
        <a :class="{ active: tab === 'browse' }" @click="tab = 'browse'">{{ $t("resources.browse") }}</a>
        <a v-if="!isModpack" :class="{ active: tab === 'installed' }" @click="tab = 'installed'">{{ $t("download.installed") }}</a>
        <a :class="{ active: tab === 'community' }" @click="tab = 'community'">{{ $t("resources.community") }}</a>
      </div>
    </div>
    <CommunitySources v-if="tab === 'community'" />
    <div v-else-if="tab === 'installed' && !versions.installed.length" class="box-body muted">
      <i18n-t keypath="resources.noVersion"><RouterLink to="/download">{{ $t("nav.download") }}</RouterLink></i18n-t>
    </div>

    <template v-else>
      <div v-if="isVanillaMod" class="box-body">
        <div class="mod-tip">{{ $t("common.modTip") }}{{ $t("resources.vanillaMod", { id: versionId }) }}</div>
      </div>

      <!-- 找资源 -->
      <template v-if="tab === 'browse'">
        <form class="search" @submit.prevent="offset = 0; search()">
          <div class="tabs src">
            <a :class="{ active: source === 'modrinth' }" @click="source = 'modrinth'">Modrinth</a>
            <a :class="{ active: source === 'curseforge' }" @click="source = 'curseforge'">
              CurseForge<span v-if="cfMirror" class="muted mirror">{{ $t("resources.mirror") }}</span>
            </a>
            <a :class="{ active: source === 'klpbbs' }" @click="source = 'klpbbs'">{{ $t("resources.klpbbs") }}</a>
          </div>
          <input v-model="query" class="input grow" :placeholder="placeholder" />
          <select v-model="sort" class="input">
            <option value="relevance">{{ $t("resources.sort.relevance") }}</option>
            <option value="downloads">{{ $t("resources.sort.downloads") }}</option>
            <option value="updated">{{ $t("resources.sort.updated") }}</option>
          </select>
          <button class="btn primary">{{ $t("resources.searchBtn") }}</button>
        </form>

        <div v-if="translated && kind === 'mod'" class="search">
          <span>{{ $t("resources.translated", { en: translated }) }}</span>
          <button class="btn small" @click="choose('')">{{ $t("resources.original") }}</button>
          <template v-if="candidates.length">
            <span class="muted">{{ $t("resources.alternatives") }}</span>
            <button v-for="m in candidates" :key="m.zh" class="btn small" @click="choose(m.en)">{{ locale === 'zh-CN' ? `${m.zh} · ${m.en}` : m.en }}</button>
          </template>
        </div>
        <div v-else-if="suggestEnglish" class="search">
          {{ $t("resources.englishHint") }}
          <button class="btn small" @click="source = 'klpbbs'">{{ $t("resources.klpbbs") }}</button>
        </div>

        <div v-if="isModpack" class="memorial">
          <span>{{ $t("resources.memorialAsk") }}</span>
          <button class="btn small primary" @click="openMemorial">{{ $t("resources.memorialGo") }} →</button>
          <span class="muted small">{{ $t("resources.memorialHint") }}</span>
        </div>

        <p v-if="error" class="box-body error-text">{{ error }}</p>
        <div v-else-if="searching && !page" class="box-body muted">{{ $t("resources.searching") }}</div>

        <table v-if="page" class="thread-table results" :class="{ dim: searching }">
          <tbody>
            <tr v-for="p in page.hits" :key="`${p.source}:${p.id}`">
              <td class="icon-cell">
                <img v-if="p.iconUrl" :src="p.iconUrl" alt="" loading="lazy" />
                <div v-else class="icon-placeholder">{{ p.title.slice(0, 1) }}</div>
              </td>
              <td>
                <a class="title" @click="open(p.pageUrl)">{{ source === 'klpbbs' ? p.title : title(p.title, p.slug) }}</a>
                <span class="muted by">{{ $t("themeImport.by", { author: p.author }) }}</span>
                <span v-if="source === 'klpbbs'" class="muted by">{{ p.source === "curseforge" ? "CurseForge" : "Modrinth" }}</span>
                <div class="desc">{{ p.description }}</div>
                <div class="cats">
                  <span v-for="c in p.categories.slice(0, 4)" :key="c" class="cat">{{ c }}</span>
                </div>
              </td>
              <td class="num stats">
                <div>⬇ {{ formatCount(p.downloads) }}</div>
                <div class="muted">{{ formatDate(p.updated) }}</div>
              </td>
              <td class="num">
                <button v-if="isModpack" class="btn small primary" @click="modpackDialog = p">{{ $t("resources.downloadImport") }}</button>
                <button v-else class="btn small primary" :disabled="!versionId || !!isVanillaMod" :title="!versionId ? $t('resources.needVersion') : undefined" @click="dialog = p">{{ $t("download.install") }}</button>
              </td>
            </tr>
            <tr v-if="!page.hits.length"><td colspan="4" class="muted">{{ $t("resources.noResult") }}</td></tr>
          </tbody>
        </table>
        <div v-if="page && page.total > PAGE" class="pager">
          <button class="btn small" :disabled="offset === 0 || searching" @click="go(-1)">{{ $t("resources.prev") }}</button>
          <span class="muted">{{ $t("resources.page", { i: offset / PAGE + 1, n: Math.ceil(page.total / PAGE), total: page.total }) }}</span>
          <button class="btn small" :disabled="offset + PAGE >= page.total || searching" @click="go(1)">{{ $t("resources.next") }}</button>
        </div>
      </template>

      <!-- 已安装 -->
      <template v-else>
        <div class="search">
          <span class="muted grow">{{ target?.dir }}</span>
          <button v-if="kind === 'mod' && target?.loader" class="btn small" :disabled="checking" @click="checkCompat">
            {{ checking ? $t("settings.checking") : $t("resources.checkCompat") }}
          </button>
          <button class="btn small" @click="loadLocal">{{ $t("common.refresh") }}</button>
          <button class="btn small" @click="openFolder">{{ $t("launchHome.openFolder") }}</button>
        </div>
        <p v-if="error" class="box-body error-text">{{ error }}</p>
        <div v-if="localLoading" class="box-body muted">{{ $t("resources.scanning") }}</div>
        <table v-else class="thread-table">
          <tbody>
            <tr v-for="r in local" :key="r.filename" :class="{ disabled: !r.enabled }">
              <td>
                <b>{{ r.title ? title(r.title, r.slug) : r.filename }}</b>
                <span v-if="r.version" class="muted ver">{{ r.version }}</span>
                <span v-if="!r.enabled" class="tag off">{{ $t("resources.disabledTag") }}</span>
                <span v-if="compat[r.filename]" class="compat" :class="'st-' + compat[r.filename].status" :title="compat[r.filename].notes.join($t('common.listSep'))">
                  {{ compat[r.filename].status === "ok" ? `✔ ${$t("resource.compatOk")}` : compat[r.filename].status === "problem" ? `✘ ${$t("resource.compatBad")}` : `? ${$t("log.unknown")}` }}
                </span>
                <div v-for="p in compat[r.filename]?.problems ?? []" :key="p" class="problem">✘ {{ p }}</div>
                <div v-if="r.title" class="muted small">{{ r.filename }}</div>
              </td>
              <td class="num muted">{{ r.size ? formatBytes(r.size) : $t("buttons.folder") }}</td>
              <td class="num actions">
                <button class="btn small" :disabled="locked" :title="locked ? $t('instance.quitFirst') : ''" @click="toggle(r)">{{ r.enabled ? $t("resources.disable") : $t("resources.enable") }}</button>
                <button class="btn small" :disabled="locked" :title="locked ? $t('instance.quitFirst') : ''" @click="remove(r)">{{ $t("common.delete") }}</button>
              </td>
            </tr>
            <tr v-if="target && !error && !local.length"><td colspan="3" class="muted">{{ $t("resources.empty") }}</td></tr>
          </tbody>
        </table>
      </template>
    </template>
  </div>

  <ResourceDialog
    v-if="dialog"
    :project="dialog"
    :kind="kind"
    :version-id="versionId"
    @close="dialog = null"
  />
  <ModpackVersionDialog v-if="modpackDialog" :project="modpackDialog" @close="modpackDialog = null" />
</template>

<style scoped>
.target { display: flex; align-items: center; gap: 6px; }
.small-select { padding: 2px 6px; font-size: 12px; max-width: 260px; }
.toolbar { display: flex; flex-wrap: wrap; gap: 8px; justify-content: space-between; padding: 8px 12px; border-bottom: 1px solid var(--border); }
.tabs { display: flex; }
.tabs a { padding: 4px 12px; border: 1px solid var(--border); margin-right: -1px; background: var(--bg-box-alt); color: var(--text); white-space: nowrap; }
.tabs a:hover { text-decoration: none; background: var(--bg-title); }
.tabs a.active { background: var(--bg-box); font-weight: bold; color: var(--brown-dark); }
.search { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; padding: 8px 12px; border-bottom: 1px dashed var(--border); }
.grow { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.mirror { font-size: 11px; font-weight: normal; }
.results.dim { opacity: 0.6; }
.icon-cell { width: 56px; }
.icon-cell img, .icon-placeholder { width: 44px; height: 44px; border-radius: 4px; border: 1px solid var(--border); display: block; object-fit: cover; }
.icon-placeholder { display: flex; align-items: center; justify-content: center; background: var(--bg-title); color: var(--brown); font-weight: bold; font-size: 18px; }
.title { font-weight: bold; font-size: 14px; }
.by { font-size: 12px; margin-left: 6px; }
.desc { margin: 3px 0; color: var(--text); }
.cats { display: flex; gap: 4px; flex-wrap: wrap; }
.cat { font-size: 11px; padding: 0 5px; border: 1px solid var(--border); border-radius: 2px; color: var(--text-muted); }
.stats { font-size: 12px; }
.pager { display: flex; justify-content: center; align-items: center; gap: 12px; padding: 10px; }
.actions { display: flex; gap: 6px; justify-content: flex-end; }
.small { font-size: 12px; }
tr.disabled b { color: var(--text-muted); text-decoration: line-through; }
.tag.off { background: #8b8b8b; margin-left: 6px; }
.compat { font-size: 11px; padding: 0 5px; border-radius: 2px; color: #fff; margin-left: 6px; cursor: help; }
.compat.st-ok { background: var(--grass); }
.compat.st-problem { background: var(--red); }
.compat.st-unknown { background: #8b8b8b; }
.problem { color: var(--red); font-size: 12px; }
.ver { margin-left: 6px; }
.memorial { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; padding: 10px 12px; border-bottom: 1px dashed var(--border); background: var(--bg-box-alt); }
</style>
