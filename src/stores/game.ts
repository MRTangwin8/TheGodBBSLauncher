import { defineStore } from "pinia";
import { computed, reactive, ref } from "vue";
import { api, onGameExit, onGameLog } from "../api";
import { useVersionsStore } from "./versions";
import { useSettingsStore } from "./settings";
import type { CrashAnalysis, GameExit, ModIssue } from "../api/types";
import { ask } from "../utils";
import { t } from "../i18n";

export interface GameRun {
  runId: string;
  versionId: string;
  player: string;
  startedAt: number;
  lines: string[];
  /** 因为超过上限从开头丢掉的行数：界面用「丢掉的行数 + 下标」当每一行的固定编号 */
  dropped: number;
  status: "running" | "exited";
  code: number | null;
  killed: boolean;
  /** 正常退出（见 GameExit.normal） */
  normal: boolean;
  analysis: CrashAnalysis | null;
  /** 登录服务器连不上，离线启动的 */
  offline: boolean;
}

/** 每个进程最多保留的日志行数 */
const MAX_LINES = 5000;

export const useGameStore = defineStore("game", () => {
  const runs = reactive<Record<string, GameRun>>({});
  const current = ref<string | null>(null);
  const launching = ref<string | null>(null);
  const error = ref<string | null>(null);
  const healthPrompt = ref<{ versionId: string; issues: ModIssue[]; answer: (launch: boolean, remember: boolean) => void } | null>(null);
  /** 刚崩溃、用户还没看过分析的那次运行（CrashNotice 用） */
  const crashed = ref<string | null>(null);

  const runList = computed(() => Object.values(runs).sort((a, b) => b.startedAt - a.startedAt));
  const running = computed(() => runList.value.filter((r) => r.status === "running"));

  // 进程还没登记前就可能来日志，先暂存
  const early: Record<string, string[]> = {};
  const earlyExits: Record<string, GameExit> = {};

  /** 追加一批日志，只留最后 MAX_LINES 行；返回丢掉了多少行 */
  function appendLines(lines: string[], batch: string[]): number {
    // 一批就超过上限时只要它的结尾，不用先全塞进去再删
    const tail = batch.length > MAX_LINES ? batch.slice(batch.length - MAX_LINES) : batch;
    const over = lines.length + tail.length - MAX_LINES;
    if (over > 0) lines.splice(0, Math.min(over, lines.length));
    lines.push(...tail);
    return Math.max(over, 0) + (batch.length - tail.length);
  }

  function applyExit(run: GameRun, event: GameExit) {
    run.status = "exited";
    run.code = event.code;
    run.killed = event.killed;
    run.normal = event.normal ?? event.code === 0;
    run.analysis = event.analysis;
    if (!run.normal && !run.killed) crashed.value = run.runId;
    // 游玩时长、最近玩过的顺序变了，首页和版本列表跟着更新
    useVersionsStore().loadInstalled().catch(() => {});
  }

  onGameLog(({ runId, lines }) => {
    const run = runs[runId];
    if (!run) {
      if (launching.value) appendLines(early[runId] ??= [], lines);
      return;
    }
    run.dropped += appendLines(run.lines, lines);
  });

  onGameExit((event) => {
    const run = runs[event.runId];
    if (run) {
      applyExit(run, event);
    } else if (launching.value) {
      earlyExits[event.runId] = event;
    }
  });

  async function checkOldSaves(versionId: string) {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const old = await Promise.race([
      api.oldSaves(versionId).catch(() => null),
      new Promise<null>((resolve) => { timer = setTimeout(() => resolve(null), 5000); }),
    ]);
    clearTimeout(timer);
    if (!old) return true;
    const args = { id: versionId, n: old.worlds, path: old.path };
    if (old.shared) {
      const key = `oldSaves:${versionId}`;
      try {
        if (localStorage.getItem(key)) return true;
      } catch { /* 存储不可用就每次都问 */ }
      if (!(await ask(t("launch.oldSaves.shared", args)))) return false;
      try { localStorage.setItem(key, "1"); } catch { /* 不影响这次启动 */ }
      return true;
    }
    if (!(await ask(t("launch.oldSaves.move", args)))) return true;
    try {
      await api.oldSavesMove(versionId);
      useVersionsStore().resourcesRevision++;
      return true;
    } catch (e) {
      error.value = String(e);
      return false;
    }
  }

  async function preflight(versionId: string) {
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      const report = await Promise.race([
        api.modHealth(versionId),
        new Promise<null>((resolve) => { timer = setTimeout(() => resolve(null), 5000); }),
      ]);
      if (!report || report.pending) return true;
      const key = `modHealth:${versionId}`;
      const issues = report.issues;
      // 文件时间、显示名和扫描顺序不改变问题本身。
      const fingerprint = JSON.stringify([...new Set(issues.map((i) => JSON.stringify([
        i.kind, i.severity, i.modId, i.range, i.current, i.files.map((f) => [f.filename, f.version]), [...i.disabled].sort(),
      ])))].sort());
      try {
        if (localStorage.getItem(key) === fingerprint) return true;
        localStorage.removeItem(key);
      } catch { /* 存储不可用时仍可手动选择 */ }
      if (!issues.some((i) => i.severity === "error")) return true;
      return new Promise<boolean>((resolve) => {
        healthPrompt.value = { versionId, issues, answer: (launch, remember) => {
          healthPrompt.value = null;
          if (remember) {
            try { localStorage.setItem(key, fingerprint); } catch { /* 不影响这次启动 */ }
          }
          resolve(launch);
        } };
      });
    } catch {
      return true;
    } finally {
      clearTimeout(timer);
    }
  }

  /** 玩家指定的 Java 不适合这个版本时问一声。auto：这次改用自动选择；keep：照旧；stop：不启动 */
  async function checkJava(versionId: string): Promise<"auto" | "keep" | "stop"> {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const issue = await Promise.race([
      api.javaCheck(versionId).catch(() => null),
      new Promise<null>((resolve) => { timer = setTimeout(() => resolve(null), 5000); }),
    ]);
    clearTimeout(timer);
    if (!issue) return "keep";
    const key = `javaKeep:${versionId}:${issue.kind}:${issue.path}`;
    try {
      if (localStorage.getItem(key)) return "keep";
    } catch { /* 存储不可用就每次都问 */ }
    if (await ask(t(`launch.javaIssue.${issue.kind}`, { required: issue.required, actual: issue.actual ?? "", path: issue.path }))) return "auto";
    // 指定的 Java 都没了，没法照旧
    if (issue.kind === "missing") return "stop";
    try { localStorage.setItem(key, "1"); } catch { /* 不影响这次启动 */ }
    return "keep";
  }

  async function launch(versionId: string, server?: string | null): Promise<boolean> {
    if (launching.value) return false;
    const versions = useVersionsStore();
    if (versions.jobs[versionId]?.status === "running") {
      error.value = JSON.stringify({ i18n: "err.install.busy", args: { id: versionId } });
      return false;
    }
    const job = versions.trackLaunch(versionId);
    job.cancellable = false;
    launching.value = versionId;
    error.value = null;
    // 搬过来的模组也要参加体检。
    if (!(await checkOldSaves(versionId)) || !(await preflight(versionId))) {
      versions.dismiss(versionId);
      launching.value = null;
      return false;
    }
    const java = await checkJava(versionId);
    if (java === "stop") {
      versions.dismiss(versionId);
      launching.value = null;
      return false;
    }
    // 后端一开始启动就把它记成「上次启动的版本」，界面这份设置也要跟上：
    // 不然回到首页选中的还是旧版本，之后保存别的设置时还会把旧值写回去
    const settings = useSettingsStore().settings;
    if (settings) settings.lastVersion = versionId;
    job.cancellable = true;
    try {
      const r = await api.launchGame(versionId, server, java === "auto");
      runs[r.runId] = {
        ...r,
        offline: r.offline ?? false,
        startedAt: Date.now(),
        lines: early[r.runId] ?? [],
        dropped: 0,
        status: "running",
        code: null,
        killed: false,
        normal: false,
        analysis: null,
      };
      if (earlyExits[r.runId]) applyExit(runs[r.runId], earlyExits[r.runId]);
      delete early[r.runId];
      delete earlyExits[r.runId];
      current.value = r.runId;
      versions.dismiss(job.versionId);
      return true;
    } catch (e) {
      // 用户自己取消的不算启动失败，不用红字报错
      versions.failJob(job, e);
      if (!job.cancelling) error.value = String(e);
      return false;
    } finally {
      launching.value = null;
      for (const id of Object.keys(early)) delete early[id];
      for (const id of Object.keys(earlyExits)) delete earlyExits[id];
    }
  }

  async function kill(runId: string) {
    await api.killGame(runId);
  }

  function clear(runId: string) {
    delete runs[runId];
    if (crashed.value === runId) crashed.value = null;
    if (current.value === runId) current.value = runList.value[0]?.runId ?? null;
  }

  return { runs, runList, running, current, launching, healthPrompt, error, crashed, launch, kill, clear };
});
