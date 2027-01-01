import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import ts from "typescript";
import * as vue from "vue";
import { parse } from "vue/compiler-sfc";

const tick = () => new Promise(resolve => setImmediate(resolve));
// CI 用 Node 20，还没有 Promise.withResolvers
function deferred() {
  let resolve, reject;
  const promise = new Promise((a, b) => { resolve = a; reject = b; });
  return { promise, resolve, reject };
}

// 直接运行组件的 setup，保留 Vue 的响应式和 watch，手动控制 IPC 返回顺序。
async function setup(file, expose, api, props = {}, game = { running: [] }) {
  const source = await readFile(new URL(`../src/${file}.vue`, import.meta.url), "utf8");
  const script = parse(source).descriptor.scriptSetup.content;
  const { outputText } = ts.transpileModule(script, { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS } });
  const mounted = [];
  const messages = [];
  const mocks = {
    api, useGameStore: () => game, useRoute: () => ({ query: {} }), useRouter: () => ({}),
    useVersionsStore: () => ({ installed: [{ id: "A" }], loadInstalled: async () => {} }),
    useSettingsStore: () => ({ load: async () => {} }), onMigrateProgress: async () => () => {},
    locale: vue.ref("en"), t: key => key, errText: String, errKey: e => JSON.parse(e).i18n, ask: async () => true, isChineseModQuery: () => false,
  };
  const imports = name => name === "vue" ? { ...vue, onMounted: fn => mounted.push(fn), onUnmounted() {} } : mocks;
  const run = new Function("require", "exports", "defineProps", "defineEmits", `${outputText}\nreturn { ${expose} };`);
  const state = run(imports, {}, () => props, () => (...args) => messages.push(args));
  for (const fn of mounted) fn();
  await tick();
  return { ...state, messages };
}

test("目录统计中或失败仍按选择搬迁，确认空目录才跳过", async () => {
  for (const state of ["pending", "cancelled", "failed", "empty", "missing", "noMove"]) {
    const old = deferred();
    let moved;
    const dialog = await setup("components/GameDirDialog", "run, cancel, busy, moveFiles", {
      dirStats: path => path === "old" ? old.promise : Promise.resolve(null),
      gameDirMigrate: async (_, move) => { moved = move; },
    }, { info: { current: "old", recommended: "new" } });
    if (state === "failed") old.reject(Error());
    if (state === "empty" || state === "missing") old.resolve({ exists: state === "empty", empty: state === "empty" });
    if (state === "noMove") dialog.moveFiles.value = false;
    await tick();
    const running = dialog.run();
    await tick();
    if (state === "pending" || state === "cancelled") {
      assert.equal(moved, undefined, "统计占着文件夹时不能开始搬");
      if (state === "cancelled") dialog.cancel();
      old.resolve({ exists: true, empty: false });
    }
    await running;
    assert.equal(dialog.busy.value, false);
    assert.equal(moved, state === "cancelled" ? undefined : state === "pending" || state === "failed", state);
  }
});

test("目录只统计一次来源，忽略过期目标", async () => {
  const calls = [];
  const slow = deferred();
  const dialog = await setup("components/GameDirDialog", "target, dest, refresh", {
    dirStats: async path => { calls.push(path); return path === "slow" ? slow.promise : { files: 2 }; },
  }, { info: { current: "old", recommended: "slow" } });
  dialog.target.value = "fast";
  await dialog.refresh();
  slow.resolve({ files: 1 });
  await tick();
  assert.deepEqual(calls, ["old", "slow", "fast"]);
  assert.equal(dialog.dest.value.files, 2);
});

test("资源包晚返回不能结束光影的读取或覆盖列表", async () => {
  const props = vue.reactive({ versionId: "A", kind: "resourcepack" });
  const old = deferred(), current = deferred();
  const list = await setup("components/instance/PackList", "busy, items", {
    localResources: (_, kind) => kind === "shader" ? current.promise : old.promise,
  }, props);
  props.kind = "shader";
  await tick();
  old.resolve([{ filename: "old" }]);
  await tick();
  assert.equal(list.busy.value, true);
  assert.equal(list.items.value, null);
  current.resolve([{ filename: "new" }]);
  await tick();
  assert.equal(list.items.value[0].filename, "new");
  assert.equal(list.busy.value, false);
});

async function resources(api, game) {
  const view = await setup("views/ResourcesView", "versionId, kind, tab, local, localLoading, error, compat, checkCompat, toggle, remove, loadLocal", {
    resourceTarget: async () => ({}), resourceSearch: async () => ({ hits: [] }),
    localResources: async id => [{ filename: id }], ...api,
  }, {}, game);
  view.tab.value = "installed";
  await tick();
  return view;
}

test("切换版本立即清空本地列表，目标失败时不接受旧体检", async () => {
  const target = deferred(), check = deferred();
  const view = await resources({ resourceTarget: async id => id === "B" ? target.promise : {}, localCompat: () => check.promise });
  assert.equal(view.local.value[0].filename, "A");
  const checking = view.checkCompat();
  view.versionId.value = "B";
  await vue.nextTick();
  assert.deepEqual(view.local.value, []);
  assert.equal(view.localLoading.value, true);
  target.reject("unavailable");
  check.resolve([{ filename: "A", report: {} }]);
  await checking;
  await tick();
  assert.deepEqual(view.compat.value, {});
  assert.equal(view.error.value, "unavailable");
  assert.equal(view.localLoading.value, false);
});

test("切换类型后旧请求和操作错误不写回新列表", async () => {
  const old = deferred(), toggle = deferred();
  const view = await resources({ localResourceToggle: () => toggle.promise, localResources: async (_, kind) => kind === "shader" ? old.promise : [{ filename: kind }] });
  const action = view.toggle(view.local.value[0]);
  view.kind.value = "shader";
  await tick();
  view.kind.value = "resourcepack";
  await tick();
  old.resolve([{ filename: "old" }]);
  toggle.reject("stale");
  await action;
  await tick();
  assert.equal(view.local.value[0].filename, "resourcepack");
  assert.equal(view.error.value, null);
});

test("目标读取失败后刷新可以重新读取", async () => {
  let available = false;
  const view = await resources({ resourceTarget: async () => {
    if (!available) throw "unavailable";
    return {};
  } });
  assert.equal(view.error.value, "unavailable");
  available = true;
  await view.loadLocal();
  assert.equal(view.error.value, null);
  assert.equal(view.local.value[0].filename, "A");
});

test("只限制当前启动或运行版本的开关和删除", async () => {
  const calls = [];
  const game = vue.reactive({ running: [{ versionId: "B" }], launching: "A" });
  const view = await resources({ localResourceToggle: async () => calls.push("toggle"), localResourceDelete: async () => calls.push("remove") }, game);
  const row = view.local.value[0];
  await view.toggle(row);
  game.launching = null;
  game.running.push({ versionId: "A" });
  await view.remove(row);
  assert.deepEqual(calls, []);
  game.running.pop();
  await view.toggle(row);
  await view.remove(row);
  assert.deepEqual(calls, ["toggle", "remove"]);
});

test("服务器行过期和游戏退出都会重读并退出编辑", async () => {
  const props = vue.reactive({ versionId: "A", running: false });
  let loads = 0;
  const list = await setup("components/instance/ServerList", "editing, saveEdit, servers", {
    serverList: async () => [{ name: String(++loads), ip: "localhost" }], serverPing: async () => ({}),
    serverUpdate: async () => { throw JSON.stringify({ i18n: "err.serversChanged" }); },
  }, props);
  list.editing.value = { index: 0, name: "new", address: "new", original: list.servers.value[0] };
  await list.saveEdit();
  assert.equal(list.editing.value, null);
  assert.equal(loads, 2);
  props.running = true;
  await tick();
  props.running = false;
  await tick();
  assert.equal(loads, 3);
});
