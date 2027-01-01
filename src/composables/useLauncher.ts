// 首页启动用的公共逻辑：默认选中的版本、启动状态、启动动作。两种首页共用。
import { computed, ref, watch } from "vue";
import { useRouter } from "vue-router";
import { useVersionsStore } from "../stores/versions";
import { useAccountsStore } from "../stores/accounts";
import { useGameStore } from "../stores/game";
import { useSettingsStore } from "../stores/settings";
import { playLaunchSound } from "../buttons";
import { errText, t } from "../i18n";

// 选中的版本所有地方共用一份：首页下拉框里换了版本，Ctrl+Enter 启动的也要是它
const selected = ref("");
/** 已经跟过的「上次启动的版本」：它变了才切过去，用户之后自己换的选择不会被改回来 */
let followed: string | null = null;

export function useLauncher() {
  const versions = useVersionsStore();
  const accounts = useAccountsStore();
  const game = useGameStore();
  const settings = useSettingsStore();
  const router = useRouter();

  /** 最近玩过的在前，没玩过的按发布时间 */
  const byRecent = computed(() =>
    [...versions.installed].sort((a, b) => (b.lastPlayed ?? 0) - (a.lastPlayed ?? 0) || (b.releaseTime ?? "").localeCompare(a.releaseTime ?? "")),
  );
  const current = computed(() => versions.installed.find((v) => v.id === selected.value) ?? null);

  // 默认选上次启动的版本
  watch(
    () => [versions.installed, settings.settings?.lastVersion] as const,
    () => {
      const has = (id: string) => versions.installed.some((v) => v.id === id);
      const last = settings.settings?.lastVersion;
      if (last && last !== followed && has(last)) {
        followed = last;
        selected.value = last;
      } else if (!selected.value || !has(selected.value)) {
        selected.value = (last && has(last) ? last : byRecent.value[0]?.id) ?? "";
      }
    },
    { immediate: true },
  );

  const runningRun = computed(() => game.running.find((r) => r.versionId === selected.value));
  const launchingThis = computed(() => !!selected.value && game.launching === selected.value);
  const launchStage = computed(() => {
    const j = selected.value ? versions.jobs[selected.value] : undefined;
    if (!j || j.kind !== "launch" || j.status !== "running") return t("launch.preparing");
    if (j.stage === "java") return t("launch.downloadingJava");
    const p = j.progress;
    return p && p.totalFiles ? t("launch.completingFiles", { done: p.finishedFiles, total: p.totalFiles }) : t("launch.checkingFiles");
  });

  const accountError = ref("");
  /** 首页下拉框换账号。没换成时退回原来的选项：绑定的值没变，下拉框不会自己退 */
  async function pickAccount(e: Event) {
    const select = e.target as HTMLSelectElement;
    accountError.value = "";
    try {
      await accounts.select(select.value);
    } catch (err) {
      accountError.value = errText(err);
      select.value = accounts.selectedId ?? "";
    }
  }

  /** server：启动后直接进这个服务器（首页快捷按钮用） */
  async function launch(id = selected.value, server?: string | null) {
    if (!id) return;
    selected.value = id;
    if (!accounts.selected) {
      router.push("/account");
      return;
    }
    if (settings.settings?.buttons?.launchSound) playLaunchSound();
    if (await game.launch(id, server)) router.push("/log");
  }

  return { selected, byRecent, current, runningRun, launchingThis, launchStage, launch, accountError, pickAccount, versions, accounts, game, router };
}
