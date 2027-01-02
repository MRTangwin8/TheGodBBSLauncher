import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { createPinia, setActivePinia } from "pinia";
import ts from "typescript";

const moduleUrl = (source) => `data:text/javascript;base64,${Buffer.from(source).toString("base64")}`;
const aliases = new Map([
  ["pinia", import.meta.resolve("pinia")],
  ["vue", import.meta.resolve("vue")],
  ["../api", moduleUrl(`
    export const api = {
      installVersion: (...args) => globalThis.__gameTestBridge.installVersion(...args),
      listInstalledVersions: async () => [],
      oldSaves: (...args) => globalThis.__gameTestBridge.oldSaves(...args),
      oldSavesMove: (...args) => globalThis.__gameTestBridge.oldSavesMove(...args),
      modHealth: (...args) => globalThis.__gameTestBridge.modHealth(...args),
      javaCheck: (...args) => globalThis.__gameTestBridge.javaCheck(...args),
      launchGame: (...args) => globalThis.__gameTestBridge.launchGame(...args),
      killGame: (...args) => globalThis.__gameTestBridge.killGame(...args),
    };
    export const onInstallProgress = () => {};
    export const onGameLog = (callback) => { globalThis.__gameTestBridge.log = callback; };
    export const onGameExit = (callback) => { globalThis.__gameTestBridge.exit = callback; };
  `)],
  ["../utils", moduleUrl(`export const loaderLabel = {}; export const ask = (...args) => globalThis.__gameTestBridge.ask(...args);`)],
  ["../i18n", moduleUrl(`
    export const t = (key) => key;
    export const errKey = e => { try { return JSON.parse(e).i18n; } catch { return ''; } };
  `)],
  ["./versions", moduleUrl(`
    export const useVersionsStore = () => globalThis.__gameTestBridge.versions;
  `)],
  ["./settings", moduleUrl(`
    export const useSettingsStore = () => globalThis.__gameTestBridge.settingsStore;
  `)],
]);

// 用真实 Pinia 运行两个 store，只有 IPC 和界面依赖用替身。
async function loadStore(name) {
  const source = await readFile(new URL(`../src/stores/${name}.ts`, import.meta.url), "utf8");
  const compiled = ts.transpileModule(source, {
    compilerOptions: { target: ts.ScriptTarget.ES2020, module: ts.ModuleKind.ESNext },
    transformers: {
      before: [(context) => (root) => ts.visitNode(root, function visit(node) {
        if (ts.isImportDeclaration(node) && ts.isStringLiteral(node.moduleSpecifier)) {
          const alias = aliases.get(node.moduleSpecifier.text);
          if (alias) {
            return context.factory.updateImportDeclaration(
              node, node.modifiers, node.importClause, context.factory.createStringLiteral(alias), node.attributes,
            );
          }
        }
        return ts.visitEachChild(node, visit, context);
      })],
    },
  });
  return import(moduleUrl(compiled.outputText));
}
const { useGameStore } = await loadStore("game");
const { useVersionsStore, totalPlayTime } = await loadStore("versions");

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

function setup() {
  const pending = deferred();
  const jobs = [];
  const dismissed = [];
  const killed = [];
  const bridge = {
    oldSaves: async () => null,
    modHealth: async () => ({ issues: [], checked: 0 }),
    javaCheck: async () => null,
    launchGame: () => pending.promise,
    settingsStore: { settings: { lastVersion: "old-version" } },
    killGame: async (runId) => { killed.push(runId); },
    versions: {
      resourcesRevision: 0,
      jobs: {},
      trackLaunch(versionId) {
        const job = { versionId, status: "running" };
        jobs.push(job);
        this.jobs[versionId] = job;
        return job;
      },
      dismiss(versionId) { dismissed.push(versionId); delete this.jobs[versionId]; },
      loadInstalled: async () => { bridge.reloads = (bridge.reloads ?? 0) + 1; },
    },
  };
  globalThis.__gameTestBridge = bridge;
  setActivePinia(createPinia());
  bridge.versions.failJob = useVersionsStore().failJob;
  return { store: useGameStore(), bridge, pending, jobs, dismissed, killed };
}

const result = (runId = "run") => ({ runId, versionId: "test-version", player: "Steve" });
const exit = (runId = "run", patch = {}) => ({
  runId, versionId: "test-version", code: 0, killed: false, analysis: null, ...patch,
});

test("preserves an exit and its diagnostics arriving before launch returns", async () => {
  const { store, bridge, pending, dismissed } = setup();
  const launching = store.launch("test-version");
  const analysis = { exitCode: 1, findings: [], files: ["crash.txt"] };
  bridge.log({ runId: "run", lines: ["first line"] });
  bridge.exit(exit("run", { code: 1, analysis }));
  pending.resolve(result());
  assert.equal(await launching, true);
  assert.equal(store.runs.run.status, "exited");
  assert.equal(store.runs.run.code, 1);
  assert.deepEqual(store.runs.run.analysis, analysis);
  assert.deepEqual(store.runs.run.lines, ["first line"]);
  assert.equal(store.running.length, 0);
  assert.deepEqual(dismissed, ["test-version"]);
});

const tick = () => new Promise((resolve) => setImmediate(resolve));

const oldSaves = { path: "other", worlds: 2, shared: false };

test("旧存档：等待确认期间保持启动任务，搬完再体检", async () => {
  const { store, bridge, pending } = setup();
  const reply = deferred();
  const calls = [];
  bridge.oldSaves = async () => oldSaves;
  bridge.ask = (key) => { calls.push(key); return reply.promise; };
  bridge.oldSavesMove = async (id) => { calls.push(id); };
  bridge.modHealth = async () => { calls.push(bridge.versions.resourcesRevision); return null; };
  pending.resolve(result());
  const launching = store.launch("v");
  await tick();
  assert.deepEqual(calls, ["launch.oldSaves.move"]);
  assert.equal(store.launching, "v");
  assert.equal(bridge.versions.jobs.v.status, "running");
  reply.resolve(true);
  assert.equal(await launching, true);
  assert.deepEqual(calls, ["launch.oldSaves.move", "v", 1]);
});

test("旧存档：搬迁失败显示原因，清掉任务并停止启动", async () => {
  const { store, bridge, pending } = setup();
  bridge.oldSaves = async () => oldSaves;
  bridge.ask = async () => true;
  bridge.oldSavesMove = async () => { throw "搬迁失败"; };
  pending.resolve(result());
  assert.equal(await store.launch("v"), false);
  assert.equal(store.error, "搬迁失败");
  assert.equal(store.launching, null);
  assert.deepEqual(bridge.versions.jobs, {});
  assert.equal(bridge.versions.resourcesRevision, 0);
});

test("旧存档：取消搬迁照常启动，下次还问；检查出错照常启动", async () => {
  const { store, bridge, pending } = setup();
  let asked = 0;
  bridge.oldSaves = async () => oldSaves;
  bridge.ask = async () => { asked++; return false; };
  pending.resolve(result());
  assert.equal(await store.launch("v"), true);
  assert.equal(await store.launch("v"), true);
  bridge.oldSaves = async () => { throw new Error("检查失败"); };
  assert.equal(await store.launch("v"), true);
  assert.equal(asked, 2);
  assert.equal(bridge.versions.resourcesRevision, 0);
});

test("旧存档：共享目录取消时停止，确认后记住，存储不可用仍可启动", async () => {
  const { store, bridge, pending } = setup();
  const saved = new Map();
  globalThis.localStorage = { getItem: k => saved.get(k), setItem: (k, v) => saved.set(k, v), removeItem: k => saved.delete(k) };
  try {
    const asked = [];
    bridge.oldSaves = async () => ({ ...oldSaves, shared: true });
    bridge.ask = async (key) => asked.push(key) > 1;
    pending.resolve(result());
    assert.equal(await store.launch("v"), false);
    assert.equal(store.launching, null);
    assert.deepEqual(bridge.versions.jobs, {});
    assert.equal(await store.launch("v"), true);
    assert.ok(saved.has("oldSaves:v"));
    assert.equal(await store.launch("v"), true);
    assert.deepEqual(asked, ["launch.oldSaves.shared", "launch.oldSaves.shared"]);
    delete globalThis.localStorage;
    assert.equal(await store.launch("v"), true);
    assert.equal(asked.length, 3);
  } finally {
    delete globalThis.localStorage;
  }
});

test("指定的 Java 不合适：问过再启动，坚持用的记住不再问", async () => {
  const saved = new Map();
  globalThis.localStorage = { getItem: (k) => saved.get(k) ?? null, setItem: (k, v) => saved.set(k, v), removeItem: (k) => saved.delete(k) };
  try {
    const { store, bridge, dismissed } = setup();
    const launched = [];
    let asked = 0;
    let reply = true;
    let issue = { kind: "tooOld", required: 21, actual: 17, path: "C:/17/java.exe" };
    bridge.javaCheck = async () => issue;
    bridge.ask = async () => (asked++, reply);
    bridge.launchGame = async (id, server, autoJava) => (launched.push(autoJava), result(`run${launched.length}`));
    assert.equal(await store.launch("test-version"), true);
    assert.deepEqual([asked, launched], [1, [true]], "同意：这次改用自动选择");
    reply = false;
    await store.launch("test-version");
    assert.deepEqual([asked, launched], [2, [true, false]], "同意不算坚持，下次还问；坚持：照指定的启动");
    await store.launch("test-version");
    assert.deepEqual([asked, launched], [2, [true, false, false]], "坚持过就不再问");
    issue = { ...issue, path: "C:/8/java.exe" };
    await store.launch("test-version");
    assert.equal(asked, 3, "换了别的 Java 要重新问");
    issue = { kind: "missing", required: 21, actual: null, path: "C:/gone/java.exe" };
    for (const n of [4, 5]) {
      assert.equal(await store.launch("test-version"), false, "Java 没了又不肯自动选：不启动");
      assert.equal(asked, n, "不启动不能记住");
    }
    assert.equal(launched.length, 4);
    assert.equal(store.launching, null);
    assert.equal(dismissed.length, 6, "不启动也要收掉任务");
    bridge.javaCheck = async () => { throw new Error("坏了"); };
    assert.equal(await store.launch("test-version"), true, "检查失败照常启动");
  } finally {
    delete globalThis.localStorage;
  }
});

test("launching a version remembers it after preflight, before the game starts", async () => {
  const { store, bridge, pending } = setup();
  const launching = store.launch("test-version");
  await tick();
  assert.equal(bridge.settingsStore.settings.lastVersion, "test-version", "不用等启动完成，首页回来就该选中它");
  pending.resolve(result());
  await launching;
  bridge.settingsStore.settings = null;
  pending.promise = Promise.resolve(result("run2"));
  assert.equal(await store.launch("test-version"), true, "设置还没读到时也能启动");
});

test("bounds logs both before and after the launch response", async () => {
  const { store, bridge, pending } = setup();
  const launching = store.launch("test-version");
  for (let i = 0; i < 5010; i++) bridge.log({ runId: "run", lines: [`early-${i}`] });
  pending.resolve(result());
  await launching;
  assert.equal(store.runs.run.lines.length, 5000);
  assert.equal(store.runs.run.lines[0], "early-10");
  bridge.log({ runId: "run", lines: ["late"] });
  assert.equal(store.runs.run.lines.length, 5000);
  assert.equal(store.runs.run.lines[0], "early-11");
  assert.equal(store.runs.run.lines[4999], "late");
});

test("takes log lines in batches and keeps a stable numbering when old lines drop", async () => {
  const { store, bridge, pending } = setup();
  const launching = store.launch("test-version");
  pending.resolve(result());
  await launching;
  bridge.log({ runId: "run", lines: ["a", "b", "c"] });
  assert.deepEqual(store.runs.run.lines, ["a", "b", "c"]);
  assert.equal(store.runs.run.dropped, 0);
  bridge.log({ runId: "run", lines: Array.from({ length: 4999 }, (_, i) => `x${i}`) });
  assert.equal(store.runs.run.lines.length, 5000);
  assert.equal(store.runs.run.dropped, 2, "开头丢了 a、b");
  assert.equal(store.runs.run.lines[0], "c");
  // 一批就超过上限：只留这批的结尾
  bridge.log({ runId: "run", lines: Array.from({ length: 6000 }, (_, i) => `y${i}`) });
  assert.equal(store.runs.run.lines.length, 5000);
  assert.equal(store.runs.run.lines[0], "y1000");
  assert.equal(store.runs.run.lines[4999], "y5999");
  assert.equal(store.runs.run.dropped, 2 + 5000 + 1000);
});

test("a non-zero exit that the backend judged normal is not shown as a crash", async () => {
  const { store, bridge, pending } = setup();
  const launching = store.launch("test-version");
  pending.resolve(result());
  await launching;
  bridge.exit(exit("run", { code: 1, normal: true }));
  assert.equal(store.runs.run.normal, true);
  assert.equal(store.runs.run.code, 1);
});

test("handles normal and manually killed exits after registration", async () => {
  const { store, bridge, pending, killed } = setup();
  const launching = store.launch("test-version");
  pending.resolve(result());
  await launching;
  assert.equal(store.running.length, 1);
  await store.kill("run");
  assert.deepEqual(killed, ["run"]);
  bridge.exit(exit("run", { code: null, killed: true }));
  assert.equal(store.runs.run.status, "exited");
  assert.equal(store.runs.run.killed, true);
  assert.equal(store.running.length, 0);
});

test("failed launches discard buffered events and allow another launch", async () => {
  const { store, bridge, pending, jobs } = setup();
  const launching = store.launch("test-version");
  bridge.log({ runId: "run", lines: ["stale"] });
  bridge.exit(exit("run", { code: 1 }));
  pending.reject(new Error("launch failed"));
  assert.equal(await launching, false);
  assert.equal(store.launching, null);
  assert.equal(jobs[0].status, "failed");
  assert.match(store.error, /launch failed/);

  bridge.launchGame = async () => result();
  assert.equal(await store.launch("test-version"), true);
  assert.equal(store.runs.run.status, "running");
  assert.deepEqual(store.runs.run.lines, []);
});

test("a crash is flagged once, normal and killed exits are not, and play time is refreshed", async () => {
  const { store, bridge, pending } = setup();
  const launching = store.launch("test-version");
  pending.resolve(result());
  await launching;
  bridge.exit(exit("run", { code: 1, normal: false }));
  assert.equal(store.crashed, "run");
  assert.equal(bridge.reloads, 1);
  store.clear("run");
  assert.equal(store.crashed, null);
  for (const [id, patch] of [["ok", { code: 0, normal: true }], ["killed", { code: null, killed: true, normal: false }]]) {
    bridge.launchGame = async () => result(id);
    await store.launch("test-version");
    bridge.exit(exit(id, patch));
    assert.equal(store.crashed, null, id);
  }
});

test("a cancelled launch is not reported as an error", async () => {
  const { store, pending, jobs } = setup();
  const launching = store.launch("test-version");
  await tick();
  jobs[0].cancelling = true;
  pending.reject(JSON.stringify({ i18n: "err.cancelled" }));
  assert.equal(await launching, false);
  assert.equal(store.error, null);
});

test("取消后启动仍显示真正的错误", async () => {
  const { store, pending, jobs } = setup();
  const launching = store.launch("pack");
  await tick();
  jobs[0].cancelling = true;
  pending.reject("launch failed");
  assert.equal(await launching, false);
  assert.equal(store.error, "launch failed");
  assert.equal(jobs[0].cancelling, false);
});

test("安装只把后端取消当作取消，保留下载报告路径", async () => {
  const { bridge } = setup();
  const versions = useVersionsStore();
  for (const key of ["err.resource.rollback", "err.install.renameStuck", "err.cancelled", "report"]) {
    const task = deferred();
    bridge.installVersion = () => task.promise;
    const installing = versions.install("pack");
    const job = versions.jobs.pack;
    job.cancelling = key !== "err.cancelled";
    if (key === "report") task.resolve({ failed: [{ reason: "cancelled" }] });
    else task.reject(JSON.stringify({ i18n: key }));
    await installing;
    assert.equal(job.status, "failed");
    assert.equal(job.cancelling, key === "err.cancelled" || key === "report", key);
    assert.ok(job.error);
  }
});

test("总时长：连续更新、删除中间备份、再玩新旧实例", () => {
  const version = (...secs) => ({ playTimeSecs: secs.reduce((s, n) => s + n, 0), playSegments: secs.map((n, i) => ({ id: String(i), secs: n })) });
  const a = version(22), b = version(22, 7), c = version(22, 7, 0);
  assert.equal(totalPlayTime([a, version(22, 0)]), 22);
  assert.equal(totalPlayTime([a, b, c]), 29);
  assert.equal(totalPlayTime([a, c]), 29);
  assert.equal(totalPlayTime([version(27), c]), 34);
  assert.equal(totalPlayTime([version(22, 7, 3), version(27)]), 37);
});

test("does not accept a second concurrent launch", async () => {
  const { store, pending, jobs } = setup();
  const first = store.launch("test-version");
  assert.equal(await store.launch("another-version"), false);
  await tick();
  assert.equal(jobs.length, 1);
  pending.resolve(result());
  assert.equal(await first, true);
});

const issue = (modId, severity = "error") => ({ kind: "missing", severity, modId, range: "*", current: "", disabled: [], files: [{ filename: "a.jar", version: "1" }] });

test("preflight reserves the version immediately and releases it on cancellation", async () => {
  const { store, bridge, jobs } = setup();
  bridge.modHealth = async () => ({ issues: [issue("lib")] });
  const pending = store.launch("pack");
  assert.equal(bridge.versions.jobs.pack.status, "running");
  assert.equal(bridge.versions.jobs.pack.cancellable, false);
  await tick();
  assert.equal(await store.launch("another"), false);
  assert.equal(jobs.length, 1);
  store.healthPrompt.answer(false, false);
  assert.equal(await pending, false);
  assert.equal(bridge.versions.jobs.pack, undefined);
  assert.equal(store.launching, null);
  assert.equal(bridge.settingsStore.settings.lastVersion, "old-version");
});

test("preflight never replaces a running repair and skips pending pack issues", async () => {
  const { store, bridge } = setup();
  const repair = { status: "running" };
  bridge.versions.jobs.pack = repair;
  assert.equal(await store.launch("pack"), false);
  assert.equal(bridge.versions.jobs.pack, repair);
  delete bridge.versions.jobs.pack;
  bridge.modHealth = async () => ({ pending: true, issues: [issue("lib")] });
  bridge.launchGame = async () => result();
  assert.equal(await store.launch("pack"), true);
  assert.equal(store.healthPrompt, null);
});

test("remembered health issues are scoped by version and set, not order", async (t) => {
  const { store, bridge } = setup();
  const data = new Map();
  const original = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  Object.defineProperty(globalThis, "localStorage", { configurable: true, value: {
    setItem: (k,v) => data.set(k,v), getItem: (k) => data.get(k), removeItem: (k) => data.delete(k),
  } });
  t.after(() => original ? Object.defineProperty(globalThis, "localStorage", original) : delete globalThis.localStorage);
  bridge.launchGame = async (version, server) => { assert.equal(server, "localhost"); return result(version); };
  let issues = [issue("lib"), issue("second")];
  bridge.modHealth = async () => ({ issues });
  const first = store.launch("pack", "localhost");
  await tick();
  store.healthPrompt.answer(true, true);
  assert.equal(await first, true);
  issues.reverse();
  assert.equal(await store.launch("pack", "localhost"), true);
  for (const version of ["another", "pack"]) {
    if (version === "pack") issues = [issue("new")];
    const next = store.launch(version);
    await tick();
    store.healthPrompt.answer(false, false);
    assert.equal(await next, false);
  }
});

test("warnings, scan failures and a 5s timeout all allow launch; late errors stay silent", async (t) => {
  const { store, bridge } = setup();
  bridge.launchGame = async () => result();
  bridge.modHealth = async () => ({ issues: [issue("lib", "warning")] });
  assert.equal(await store.launch("pack"), true);
  bridge.modHealth = async () => { throw Error("broken"); };
  assert.equal(await store.launch("pack"), true);
  const slow = deferred();
  bridge.modHealth = () => slow.promise;
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const next = store.launch("pack");
  await tick(); // 先等旧存档检查结束，体检才开始计时
  t.mock.timers.tick(4999);
  await tick();
  assert.equal(store.launching, "pack");
  t.mock.timers.tick(1);
  assert.equal(await next, true);
  slow.resolve({ issues: [issue("late")] });
  await tick();
  assert.equal(store.healthPrompt, null);

  const saves = deferred();
  bridge.oldSaves = () => saves.promise;
  bridge.modHealth = async () => null;
  const launch = store.launch("pack");
  t.mock.timers.tick(4999);
  await tick();
  assert.equal(store.launching, "pack");
  t.mock.timers.tick(1);
  assert.equal(await launch, true);
  saves.resolve(oldSaves);
  await tick();
  assert.equal(store.error, null);
});

test("late events from a cleared run do not contaminate subsequent launches", async () => {
  const { store, bridge, pending } = setup();
  const launching = store.launch("test-version");
  pending.resolve(result());
  await launching;
  bridge.exit(exit());
  store.clear("run");
  bridge.log({ runId: "run", lines: ["stale"] });
  bridge.exit(exit("run", { code: 1 }));
  bridge.launchGame = async () => result();
  await store.launch("test-version");
  assert.equal(store.runs.run.status, "running");
  assert.deepEqual(store.runs.run.lines, []);
});
