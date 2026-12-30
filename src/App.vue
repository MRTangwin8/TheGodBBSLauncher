<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import { api, inTauri, onCloseRequested, onLaunchRequest } from "./api";
import { useSettingsStore } from "./stores/settings";
import { useVersionsStore } from "./stores/versions";
import { useAccountsStore } from "./stores/accounts";
import { useModpackStore } from "./stores/modpack";
import { currentLayout, pendingThemeImport, setupAppearance } from "./appearance";
import { setupI18n, t } from "./i18n";
import { ask } from "./utils";
import ProgressFloat from "./components/ProgressFloat.vue";
import ModpackImportDialog from "./components/ModpackImportDialog.vue";
import ModpackReportDialog from "./components/ModpackReportDialog.vue";
import DropInstallDialog from "./components/DropInstallDialog.vue";
import ThemeImportDialog from "./components/ThemeImportDialog.vue";
import UpdateDialog from "./components/UpdateDialog.vue";
import OnboardingDialog from "./components/OnboardingDialog.vue";
import TextDialog from "./components/TextDialog.vue";
import ModHealthDialog from "./components/ModHealthDialog.vue";
import CrashNotice from "./components/CrashNotice.vue";
import { checkForUpdate, pendingUpdate, skipUpdate } from "./update";
import { loadAnnouncements } from "./announcements";
import { isStore } from "./edition";
import { useLauncher } from "./composables/useLauncher";
import ClassicShell from "./layouts/ClassicShell.vue";
import SidebarShell from "./layouts/SidebarShell.vue";
import ModernShell from "./layouts/ModernShell.vue";
import { getCurrentWebview } from "@tauri-apps/api/webview";

const settings = useSettingsStore();
const versions = useVersionsStore();
const accounts = useAccountsStore();
const modpack = useModpackStore();
const launcher = useLauncher();
const onboardClosed = ref(false);
const dropPaths = ref<string[]>([]);
const dropBusy = ref(false);
const batch = ref(0);

function dropped(paths: string[]) {
  if (dropBusy.value || !paths.length) return;
  const theme = paths.find((p) => /\.godtheme$/i.test(p));
  if (theme) pendingThemeImport.value = theme;
  dropPaths.value = paths.filter((p) => !/\.godtheme$/i.test(p));
  batch.value++;
}

function importPack(path: string) {
  dropPaths.value = [];
  modpack.importPath = path;
}

// Ctrl+Enter（macOS 是 ⌘+Enter）直接启动当前选中的版本。在输入框、弹窗里不触发，免得误启动
function onKey(e: KeyboardEvent) {
  if (e.key !== "Enter" || !(e.ctrlKey || e.metaKey) || e.repeat) return;
  if (settings.settings?.buttons?.launchShortcut === false) return;
  const el = e.target;
  if (el instanceof HTMLElement && (el.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(el.tagName))) return;
  if (document.querySelector('[role="dialog"], dialog[open], .mask')) return;
  if (launcher.runningRun.value || launcher.game.launching) return;
  e.preventDefault();
  launcher.launch();
}

async function launchFromShortcut(id: string) {
  await Promise.all([accounts.load(), versions.loadInstalled()]);
  if (launcher.game.launching) return;
  if (!versions.installed.some((v) => v.id === id)) {
    launcher.game.error = t("launch.shortcutGone", { id });
    return;
  }
  launcher.launch(id);
}

setupAppearance();
setupI18n();

// 布局在主题中心切换：经典（第一版，默认）/ 侧边栏 / 现代
const shell = computed(() => ({ classic: ClassicShell, sidebar: SidebarShell, modern: ModernShell })[currentLayout.value]);

onMounted(() => {
  window.addEventListener("keydown", onKey);
  // 设置读到之后，等界面稳定几秒再静默查一次更新，不拖慢启动
  settings.load().then(() => {
    // 商店版由商店负责更新
    if (!isStore && settings.settings?.autoCheckUpdate !== false) setTimeout(() => checkForUpdate(false), 4000);
    // 公告只在启动时拉一次，运行期间不再拉
    if (settings.settings?.announcementsEnabled !== false) loadAnnouncements();
  });
  versions.loadInstalled();
  accounts.load();
  // 桌面快捷方式：启动参数里带的版本（刚打开），或已经开着时又从快捷方式打开
  if (inTauri) {
    api.takePendingLaunch().then((id) => {
      if (id) launchFromShortcut(id);
    });
    onLaunchRequest(launchFromShortcut);
    // 有任务在跑时点了关闭：后端先拦下，这里问清楚
    onCloseRequested(async () => api.closeAnswer(await ask(t("win.closeBusy"))));
  }
  // 浏览器只能拿到文件名，走预览数据。桌面端由后端按内容判断。
  if (inTauri) {
    getCurrentWebview().onDragDropEvent((e) => {
      if (e.payload.type === "drop") dropped(e.payload.paths);
    });
  } else {
    window.addEventListener("dragover", (e) => e.preventDefault());
    window.addEventListener("drop", (e) => {
      e.preventDefault();
      dropped(Array.from(e.dataTransfer?.files ?? [], (f) => f.name));
    });
    if (location.search.includes("mockDrop")) dropped(["sodium.jar", "forge-example.jar", "old-core.jar", "shaders.zip", "assets.zip", "data.zip", "example.mrpack"]);
  }
});
</script>

<template>
  <component :is="shell" />
  <ProgressFloat />
  <CrashNotice />
  <TextDialog />
  <ModHealthDialog />
  <DropInstallDialog v-if="dropPaths.length && !pendingThemeImport" :key="batch" :paths="dropPaths" :selected="launcher.selected.value"
    @busy="dropBusy = $event" @pack="importPack" @close="dropPaths = []" />
  <ModpackImportDialog v-if="modpack.importPath" :key="modpack.importPath" :path="modpack.importPath" @close="modpack.importPath = null" />
  <ModpackReportDialog v-if="modpack.reports.length" :key="modpack.reports[0].backup" :report="modpack.reports[0]" @close="modpack.reports.shift()" />
  <ThemeImportDialog v-if="pendingThemeImport" :key="pendingThemeImport" :path="pendingThemeImport" @close="pendingThemeImport = null" />
  <OnboardingDialog v-if="settings.settings && !settings.settings.onboarded && !onboardClosed" @close="onboardClosed = true" />
  <UpdateDialog v-if="pendingUpdate && settings.settings?.onboarded" :info="pendingUpdate" @close="pendingUpdate = null" @skip="skipUpdate" />
</template>
