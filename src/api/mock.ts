// 浏览器预览用的假数据，只为看界面，不做任何真实下载或登录
import type { AccountList, InstalledVersion, MpState, Settings, VersionManifest } from "./types";
import type { Dropped, DropSelection, LocalResource, SearchQuery } from "./types";
import type { ModpackOrigin, PackPlatform, ResourceVersion } from "./types";

const ids: [string, VersionManifest["versions"][number]["type"], string][] = [
  ["24w44a", "snapshot", "2024-10-30"],
  ["1.21.3", "release", "2024-10-23"],
  ["1.21.1", "release", "2024-08-08"],
  ["1.20.6", "release", "2024-04-29"],
  ["1.20.1", "release", "2023-06-12"],
  ["1.16.5", "release", "2021-01-14"],
  ["1.12.2", "release", "2017-09-18"],
  ["1.8.9", "release", "2015-12-03"],
  ["b1.7.3", "old_beta", "2011-07-07"],
  ["a1.2.6", "old_alpha", "2010-12-02"],
];

const manifest: VersionManifest = {
  latest: { release: "1.21.3", snapshot: "24w44a" },
  versions: ids.map(([id, type, d]) => ({ id, type, url: "", time: d, releaseTime: `${d}T10:00:00+00:00` })),
};

let settings: Settings = {
  gameDir: "C:\\Users\\Steve\\AppData\\Roaming\\GodBBSLauncher\\.minecraft",
  downloadSource: "auto",
  concurrency: 8,
  javaPath: null,
  memoryMb: null,
  jvmArgs: "",
  gameArgs: "",
  isolateVersions: true,
  windowWidth: null,
  windowHeight: null,
  crashRulesUrl: "",
  curseforgeApiKey: "",
  layout: "classic",
  palette: "mcbbs",
  theme: "light",
  backgroundImage: null,
  lastVersion: "fabric-loader-0.16.9-1.21.1",
  autoCheckUpdate: true,
  skippedUpdate: null,
  announcementsEnabled: true,
  dismissedAnnouncements: [],
  // 预览默认不弹首次引导；地址加 ?mockOnboard 可以看到
  onboarded: !location.search.includes("mockOnboard"),
  buttons: { launchLabel: "", launchStyle: "stone", launchColor: "", launchSound: false, launchShortcut: true, navOrder: [], navHidden: [], quick: [] },
  customPalette: { accent: "#5e9c35", surface: "#fbf2db", text: "#3d2f1f", wood: "#6b4a2b" },
  tweaks: { radius: null, cardOpacity: null, cardBlur: null, bgBlur: 0, bgDim: 0, fontSize: 13, font: "", animations: true },
  // 地址加 ?lang=en / ?lang=ja 可以预览别的语言
  language: (new URLSearchParams(location.search).get("lang") as Settings["language"] | null) ?? "auto",
};
const installed: InstalledVersion[] = ([
  { id: "fabric-loader-0.16.9-1.21.1", kind: "release", releaseTime: "2024-08-08T10:00:00+00:00", hasJar: true, loader: "fabric", inheritsFrom: "1.21.1", mcVersion: "1.21.1", playTimeSecs: 45000, lastPlayed: 1792850000, modpack: null, incomplete: false, optifine: null },
  { id: "1.20.1", kind: "release", releaseTime: "2023-06-12T10:00:00+00:00", hasJar: true, loader: null, mcVersion: null, playTimeSecs: 3600, lastPlayed: 1792700000, modpack: null, incomplete: false, optifine: null },
  { id: "1.12.2", kind: "release", releaseTime: "2017-09-18T10:00:00+00:00", hasJar: true, loader: null, mcVersion: null, playTimeSecs: 3600, lastPlayed: 1792700000, modpack: null, incomplete: true, optifine: null },
] as Omit<InstalledVersion, "playSegments">[]).map(v => ({ ...v, playSegments: [{ id: v.id, secs: v.playTimeSecs }] }));
const accounts: AccountList = {
  accounts: [
    { id: "a1", kind: "microsoft", name: "神权玩家", uuid: "0a1b2c3d4e5f40718293a4b5c6d7e8f9" },
    { id: "a2", kind: "offline", name: "Steve", uuid: "5627dd98e6be3c21b8a8e92344183641" },
    { id: "a3", kind: "yggdrasil", name: "Alex", uuid: "x", server: "https://littleskin.cn/api/yggdrasil", serverName: "LittleSkin" },
  ],
  selected: "a1",
};

const mockSkins = new Map<string, import("./types").Skin>();
async function mockSkinPreview() {
  const dataUrl = mockSkin();
  const bytes = Uint8Array.from(atob(dataUrl.split(",")[1]), (c) => c.charCodeAt(0));
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-1", bytes));
  const sha1 = Array.from(digest, (b) => b.toString(16).padStart(2, "0")).join("");
  return { dataUrl, width: 64, height: 64, sha1 };
}

function mockSkin() {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 64;
  const ctx = canvas.getContext("2d")!;
  const colors = getComputedStyle(document.documentElement);
  const paint = (color: string, x: number, y: number, w: number, h: number) => {
    ctx.fillStyle = colors.getPropertyValue(`--${color}`).trim();
    ctx.fillRect(x, y, w, h);
  };
  paint("wood", 8, 8, 8, 8);
  paint("gold", 8, 8, 8, 2);
  paint("grass-light", 9, 12, 2, 1);
  paint("grass-light", 13, 12, 2, 1);
  paint("grass", 20, 20, 8, 12);
  paint("gold", 23, 20, 2, 8);
  for (const [x, y] of [[44, 20], [36, 52]]) {
    paint("grass-dark", x, y, 4, 12);
    paint("gold", x, y + 9, 4, 2);
  }
  for (const [x, y] of [[4, 20], [20, 52]]) {
    paint("wood", x, y, 4, 12);
    paint("grass-dark", x, y + 9, 4, 3);
  }
  return canvas.toDataURL();
}

const modpackPage = {
  total: 2,
  hits: [
    { source: "modrinth", id: "1KVo5zza", slug: "fabulously-optimized", title: "Fabulously Optimized", description: "Beautiful graphics, speedy performance and familiar features in one simple package.", author: "robotkoer", iconUrl: null, downloads: 9800000, categories: ["optimization", "lightweight"], updated: "2026-10-20T00:00:00Z", pageUrl: "https://modrinth.com/modpack/fabulously-optimized" },
    { source: "curseforge", id: "285109", slug: "rlcraft", title: "RLCraft", description: "一个专门设计的整合包，旨在带来极度硬核且半现实的生存挑战。", author: "Shivaxi", iconUrl: null, downloads: 22000000, categories: ["Adventure and RPG", "Hardcore"], updated: "2026-09-12T00:00:00Z", pageUrl: "https://www.curseforge.com/minecraft/modpacks/rlcraft" },
  ],
};

const packs = new Map<string, ModpackOrigin & { baseline: boolean }>();
for (const [id, baseline] of [["Fabulously Optimized", true], ["Fabulously Optimized (Legacy)", false]] as const) {
  installed.push({ ...installed[0], id, playSegments: [{ id, secs: installed[0].playTimeSecs }], modpack: "Fabulously Optimized", mcVersion: "1.21", inheritsFrom: "1.21" });
  packs.set(id, { name: "Fabulously Optimized", format: "Modrinth", version: "6.4.1", baseline,
    ...(baseline ? { source: "modrinth", projectId: "1KVo5zza", versionId: "fo0" } as const : {}) });
}
let instanceSettings: Record<string, unknown> = {};
let mockServers = [
  { name: "神权生存服", ip: "play.example.com", icon: null, hidden: false },
  { name: "朋友的小服", ip: "192.168.1.20:25570", icon: null, hidden: false },
];

/** 预览用的假截图：画一张渐变图 */
async function mockShot(seed: number): Promise<ArrayBuffer> {
  const c = document.createElement("canvas");
  c.width = 320;
  c.height = 180;
  const g = c.getContext("2d")!;
  const grad = g.createLinearGradient(0, 0, 320, 180);
  grad.addColorStop(0, `hsl(${(seed * 67) % 360} 60% 60%)`);
  grad.addColorStop(1, `hsl(${(seed * 67 + 120) % 360} 50% 35%)`);
  g.fillStyle = grad;
  g.fillRect(0, 0, 320, 180);
  g.fillStyle = "#5d9b3a";
  g.fillRect(0, 130, 320, 50);
  const blob = await new Promise<Blob>((r) => c.toBlob((b) => r(b!), "image/png"));
  return blob.arrayBuffer();
}

// 联机：按开始后的秒数推进一个假状态机；地址加 ?mockMpError 会在加入后几秒进入异常
const mp = { installed: false, mode: null as "host" | "guest" | null, since: 0 };
function mpState(): MpState {
  const base: MpState = { state: "waiting", index: 0, room: null, profiles: [], difficulty: null, address: null, error: null };
  const e = (Date.now() - mp.since) / 1000;
  const me = { name: accounts.accounts.find((a) => a.id === accounts.selected)?.name ?? "神权玩家", kind: "HOST" as const };
  if (mp.mode === "host") {
    if (e < 3) return { ...base, state: "host-scanning", index: 1 };
    if (e < 4) return { ...base, state: "host-starting", index: 2, room: "U/YNZE-U61D-2206-HXRG" };
    const profiles = e < 8 ? [me] : [me, { name: "Steve", kind: "GUEST" as const }];
    return { ...base, state: "host-ok", index: profiles.length + 2, room: "U/YNZE-U61D-2206-HXRG", profiles };
  }
  if (mp.mode === "guest") {
    if (e < 2) return { ...base, state: "guest-connecting", index: 1, room: "U/YNZE-U61D-2206-HXRG" };
    if (e < 4) return { ...base, state: "guest-starting", index: 2, room: "U/YNZE-U61D-2206-HXRG", difficulty: "MEDIUM" };
    if (e > 8 && location.search.includes("mockMpError")) return { ...base, state: "exception", index: 4, error: 4 };
    return { ...base, state: "guest-ok", index: 3, address: "127.0.0.1:25566", profiles: [{ name: "房主阿祖", kind: "HOST" }, { ...me, kind: "LOCAL" }] };
  }
  return base;
}

const mockLocal = new Map<string, LocalResource[]>();
const mockRuns = new Map<string, string>();
function endRun(runId: string, killed: boolean) {
  const versionId = mockRuns.get(runId);
  if (!versionId) return;
  mockRuns.delete(runId);
  window.dispatchEvent(new CustomEvent("mock-game-exit", { detail: { runId, versionId, killed, code: 0, normal: true, analysis: null } }));
}
const healthPreview = new URLSearchParams(location.search).has("mockHealth");
const pendingPreview = new URLSearchParams(location.search).get("mockHealth") === "pending";
if (pendingPreview) installed[0].incomplete = true;
if (healthPreview) {
  mockLocal.set(`${installed[0].id}:mod`, ["map-1.jar", "map-2.jar", "atlas.jar", "icons.jar.disabled", "guide.jar"].map((filename) => ({
    filename, enabled: !filename.endsWith(".disabled"), size: 120000, projectId: null, slug: null, title: null, version: filename === "map-2.jar" ? "2.0" : "1.0",
  })));
}

function mockHealth(versionId: string) {
  if (pendingPreview && installed[0]?.id === versionId && installed[0].incomplete) return { pending: true, checked: 0, issues: [] };
  const list = mockLocal.get(`${versionId}:mod`) ?? [];
  const active = list.filter((m) => m.enabled);
  const files = active.map((m, i) => ({ filename: m.filename, name: m.title ?? "", version: m.version ?? "", modified: 1792700000000 + i * 60000 }));
  const issues: import("./types").ModIssue[] = [];
  const maps = files.filter((f) => f.filename.startsWith("map-"));
  if (maps.length > 1) issues.push({ kind: "duplicate", severity: "error", modId: "map", files: maps, disabled: [], range: "", current: "" });
  for (const [root, modId] of [["atlas.jar", "icons"], ["guide.jar", "library"]]) {
    const file = files.find((f) => f.filename === root);
    if (!file || active.some((m) => m.filename === `${modId}.jar`)) continue;
    const disabled = list.filter((m) => m.filename === `${modId}.jar.disabled`).map((m) => m.filename);
    issues.push({ kind: "missing", severity: "error", modId, files: [file], disabled, range: ">=1", current: "" });
  }
  return { checked: active.length, issues, pending: false };
}
function mockModSearch(q: SearchQuery, source: unknown) {
  if (q.kind !== "mod") return;
  if (source !== "klpbbs" && /\p{Script=Han}/u.test(q.query)) return { total: 0, hits: [] };
  if (q.query.toLowerCase() !== "create") return;
  const cf = source === "curseforge";
  return { total: 1, hits: [{
    source: cf ? "curseforge" : "modrinth", id: cf ? "328085" : "LNytGWDc", slug: "create", title: "Create", author: "simibubi",
    description: "A mod for building, decoration and aesthetic automation.", iconUrl: null, downloads: 100000000, categories: ["Technology"],
    updated: "2026-10-01T00:00:00Z", pageUrl: cf ? "https://www.curseforge.com/minecraft/mc-mods/create" : "https://modrinth.com/mod/create",
  }] };
}

function mockDrop(path: string, versionId: string | null): Dropped {
  const filename = path.split(/[\\/]/).pop()!;
  const jar = /\.jar$/i.test(filename);
  const kind = /\.mrpack$/i.test(filename) ? "modpack" : jar ? /optifine/i.test(filename) ? "optifine" : /installer/i.test(filename) ? "installer"
    : /core|unknown/i.test(filename) ? "unknownJar" : "mod" : !/\.zip$/i.test(filename) ? "unsupported"
    : /shader/i.test(filename) ? "shader" : /data/i.test(filename) ? "datapack" : /world/i.test(filename) ? "world" : "resourcepack";
  const loader = installed.find((v) => v.id === versionId)?.loader;
  const sodium = jar && /sodium/i.test(filename);
  const forge = /forge/i.test(filename);
  const issue = jar && !loader && versionId && kind !== "installer" ? "vanilla" : kind === "optifine" && loader !== "forge" ? "forge"
    : ["mod", "resourcepack", "modpack", "optifine"].includes(kind) ? null : kind;
  const local = mockLocal.get(`${versionId}:${jar ? 'mod' : kind}`);
  return {
    path, filename, kind, issue, name: sodium ? "Sodium" : filename, modId: sodium ? "sodium" : null, size: 2100000,
    hash: versionId && (!issue || issue === "shader" || issue === "unknownJar") && kind !== "modpack" ? "mock" : "",
    loaders: kind === "mod" ? [forge ? "forge" : "fabric"] : kind === "optifine" ? ["forge"] : [],
    compat: kind === "mod" && loader ? { status: forge ? "problem" : "ok", problems: forge ? ["Forge → Fabric"] : [], notes: [] } : null,
    installed: !!local?.some((r) => r.filename === filename), replaces: sodium ? ["sodium-fabric-0.8.13.jar"] : [],
  };
}

export async function mock<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  await new Promise((r) => setTimeout(r, 200));
  if (["server_update", "server_remove", "server_move"].includes(cmd)) {
    const row = mockServers[Number(args!.index ?? args!.from)];
    if (!row || row.name !== args!.expectedName || row.ip !== args!.expectedIp || (cmd === "server_move" && !mockServers[Number(args!.to)])) {
      throw JSON.stringify({ i18n: "err.serversChanged" });
    }
  }
  const unsupported = () => {
    throw "浏览器预览模式不支持这个操作，请用 npm run tauri dev 启动";
  };
  const table: Record<string, () => unknown> = {
    get_settings: () => settings,
    save_settings: () => void (settings = args!.settings as Settings),
    background_image: () => null,
    // 预览默认没有公告；地址加 ?mockNotice 可以看到有公告时的样子
    get_announcements: () => ({
      fetchedAt: Math.floor(Date.now() / 1000),
      stale: false,
      items: location.search.includes("mockNotice")
        ? [
            { id: "welcome", title: "欢迎使用神权论坛启动器", body: ["这里会显示 GitHub 上发布的公告。", "不用更新启动器就能收到。"].join(String.fromCharCode(10)), date: "2026-10-27", level: "info", pinned: true, link: "https://github.com/MRTangwin8/TheGodBBSLauncher", linkText: "项目主页", expires: null },
            { id: "warn1", title: "<b>这段不会被当成 HTML</b>", body: "旧版本的整合包导出有问题，请更新到 0.3.3。", date: "2026-10-26", level: "warn", pinned: false, link: null, linkText: "", expires: null },
          ]
        : [],
    }),
    quick_open_folder: () => undefined,
    game_dir_info: () => ({
      current: "C:\Users\Steve\AppData\Roaming\GodBBSLauncher\.minecraft",
      recommended: "C:\Users\Steve\GodBBSLauncher\.minecraft",
      legacy: "C:\Users\Steve\AppData\Roaming\GodBBSLauncher\.minecraft",
      currentIsLegacy: true,
      legacyHasData: false,
    }),
    dir_stats: () => (String(args?.path ?? "").includes("AppData") ? { exists: true, empty: false, files: 14236, bytes: 2_900_000_000 } : { exists: false, empty: false, files: 0, bytes: 0 }),
    game_dir_migrate: () => ({ moved: true, renamed: true, bytes: 0, files: 8, leftover: [] }),
    game_dir_migrate_cancel: () => undefined,
    quick_run_program: () => undefined,
    instance_info: () => ({
      settings: { isolated: packs.has(String(args?.versionId)), javaPath: null, memoryMb: null, jvmArgs: packs.get(String(args?.versionId))?.version === "6.5.0" ? "-XX:+UseG1GC" : "", gameArgs: "", ...instanceSettings },
      minMemoryMb: null,
      modpack: packs.get(String(args?.versionId)) ?? null,
      modpackBaseline: packs.get(String(args?.versionId))?.baseline ?? false,
      gameDir: "C:\\Users\\Steve\\GodBBSLauncher\\.minecraft\\versions\\" + String(args?.versionId ?? ""),
      globalIsolate: settings.isolateVersions,
      playTimeSecs: 45000,
      lastPlayed: 1792850000,
    }),
    instance_save: () => {
      instanceSettings = args!.settings as Record<string, unknown>;
      return table.instance_info();
    },
    world_list: () => [
      { folder: "新的世界", size: 48_000_000, modified: Math.floor(Date.now() / 1000) - 7200, hasIcon: true },
      { folder: "生存_1", size: 312_000_000, modified: 1792700000, hasIcon: false },
    ],
    world_backups: () => [{ file: "生存_1_1792700100.zip", world: "生存_1", size: 120_000_000, created: 1792700100 }],
    world_backup: () => ({ file: `${args!.world}_${Math.floor(Date.now() / 1000)}.zip`, world: args!.world, size: 20_000_000, created: Math.floor(Date.now() / 1000) }),
    world_restore: unsupported,
    world_backup_delete: () => undefined,
    server_list: () => mockServers,
    server_add: () => (mockServers = [...mockServers, { name: String(args!.name || "Minecraft 服务器"), ip: String(args!.address), icon: null, hidden: false }]),
    server_update: () =>
      (mockServers = mockServers.map((s, i) => (i === args!.index ? { ...s, name: String(args!.name), ip: String(args!.address) } : s))),
    server_remove: () => (mockServers = mockServers.filter((_, i) => i !== args!.index)),
    server_move: () => {
      const list = [...mockServers];
      const [s] = list.splice(args!.from as number, 1);
      list.splice(args!.to as number, 0, s);
      return (mockServers = list);
    },
    server_ping: () => {
      // 地址里带 down 的模拟连不上，用来看出错时的样子
      if (String(args!.address).includes("down")) throw new Error("连不上服务器：连接被拒绝");
      if (String(args!.address).startsWith("192.168"))
        return { version: "Fabric 1.21.1", protocol: 767, online: 3, max: 10, motd: "朋友们的周末小服", sample: ["Steve"], favicon: null, latencyMs: 8 };
      return { version: "Paper 1.21.1", protocol: 767, online: 12, max: 100, motd: "欢迎来到神权生存服\n今天也要好好挖矿", sample: ["Steve", "Alex"], favicon: null, latencyMs: 46 };
    },
    screenshot_list: () =>
      Array.from({ length: 7 }, (_, i) => ({ name: `2026-10-2${i}_20.1${i}.0${i}.png`, size: 2_400_000 + i * 1000, modified: Math.floor(Date.now() / 1000) - i * 86400 })),
    screenshot_data: () => mockShot(String(args!.name).length + Number(String(args!.name).slice(9, 10))),
    screenshot_open: () => undefined,
    screenshot_reveal: () => undefined,
    screenshot_delete: () => undefined,
    options_sources: () => !settings.isolateVersions ? [] : installed.filter((v) => v.id !== args!.versionId).map((v, i) => ({ id: v.id, keys: 38 + i, modified: v.lastPlayed })),
    copy_options: () => ({ copied: 37, skipped: 1, common: args!.common ? 9 : 0 }),
    old_saves: () => null,
    old_saves_move: () => undefined,
    launch_game: () => {
      if (pendingPreview && installed[0]?.id === args!.versionId) installed[0].incomplete = false;
      const runId = `mock-${Date.now()}`;
      mockRuns.set(runId, String(args!.versionId));
      setTimeout(() => endRun(runId, false), 15000);
      return { runId, versionId: args!.versionId, player: accounts.accounts.find((a) => a.id === accounts.selected)?.name, offline: false };
    },
    kill_game: () => endRun(String(args!.runId), true),
    local_resource_toggle: () => {
      const f = String(args!.filename);
      return args!.enabled ? f.replace(/\.disabled$/, "") : `${f}.disabled`;
    },
    local_resource_delete: () => undefined,
    mod_updates: () => ({
      unknown: 1,
      updates: [{
        filename: "sodium-fabric-0.8.13.jar", enabled: true, projectId: "AANobbMI", title: "Sodium", current: "0.8.13",
        latest: {
          source: "modrinth", id: "mockSodium", projectId: "AANobbMI", name: "Sodium 0.8.14", versionNumber: "0.8.14",
          gameVersions: ["1.21.1"], loaders: ["fabric"], published: "2026-10-20T00:00:00Z", releaseType: "beta",
          file: { url: "https://cdn.modrinth.com/mock.jar", filename: "sodium-fabric-0.8.14.jar", sha1: null, size: 2100000 }, dependencies: [],
        },
      }],
    }),
    mod_update_plan: () => ({
      items: (args!.updates as import("./types").UpdateRoot[]).map(({ resource, filename, enabled }) => ({
        source: resource.source, projectId: resource.projectId, title: resource.name, versionId: resource.id, versionNumber: resource.versionNumber,
        file: { ...resource.file, filename: resource.file!.filename + (enabled ? "" : ".disabled") }, requiredBy: null, replaces: [filename],
        compat: { status: "ok", problems: [], notes: [] }, note: null, alternative: null, roots: [filename], incompatible: [], unresolved: [],
      })),
      alreadyInstalled: [], unresolved: [], optional: [], incompatible: [],
    }),
    resource_install: () => ({ total: 1, downloaded: 1, skipped: 0, failed: [] }),
    inspect_dropped: () => (args!.paths as string[]).map((p) => mockDrop(p, args!.versionId as string | null)),
    install_dropped: async () => {
      const items = args!.items as DropSelection[];
      for (const item of items) {
        const r = mockDrop(item.path, args!.versionId as string);
        const kind = r.filename.toLowerCase().endsWith(".jar") ? "mod" : r.kind;
        const list = await mock<LocalResource[]>("local_resources", { versionId: args!.versionId, kind });
        const kept = list.filter((x) => !r.replaces.includes(x.filename) && x.filename !== r.filename);
        kept.push({ filename: r.filename, enabled: true, size: r.size, projectId: null, slug: r.modId, title: r.name, version: null });
        mockLocal.set(`${args!.versionId}:${kind}`, kept);
      }
      return { total: items.length, downloaded: items.length, skipped: 0, failed: [] };
    },
    // 预览默认"已是最新"，免得弹窗盖住截图；地址加 ?mockUpdate 可以看到有更新时的样子
    check_update: () => {
      const has = location.search.includes("mockUpdate");
      return {
        current: "0.2.0",
        latest: has ? "0.3.0" : "0.2.0",
        hasUpdate: has,
        url: "https://github.com/MRTangwin8/TheGodBBSLauncher/releases/tag/" + (has ? "v0.3.0" : "v0.2.0"),
        notes: has ? ["## 更新内容", "- 资源中心新增整合包分类", "- 启动时检查更新，有新版本会提示", "- CI 输出安装包的 SHA256 / MD5"].join(String.fromCharCode(10)) : "",
        published: "2026-10-26T00:00:00Z",
        prerelease: true,
        canInstall: has,
      };
    },
    install_update: () => {
      throw "浏览器预览模式不能在应用内更新";
    },
    account_skin: () => mockSkins.get(String(args!.id)) ?? null,
    probe_mirrors: () => [{ source: "official", millis: 812 }, { source: "bmclapi", millis: 96 }],
    get_version_manifest: () => manifest,
    list_installed_versions: () => installed,
    list_accounts: () => accounts,
    select_account: () => void (accounts.selected = args!.id as string),
    rename_offline_account: () => {
      const a = accounts.accounts.find((x) => x.id === args!.id && x.kind === "offline");
      if (!a) throw "找不到这个离线账号";
      a.name = String(args!.name).trim();
      return a;
    },
    skin_file_preview: mockSkinPreview,
    account_skin_upload: async () => {
      const { dataUrl, sha1 } = await mockSkinPreview();
      if (args!.sha1 !== sha1) throw JSON.stringify({ i18n: "err.skin.changed" });
      const skin = { dataUrl, slim: Boolean(args!.slim) };
      mockSkins.set(String(args!.id), skin);
      return skin;
    },
    account_skin_reset: () => {
      mockSkins.delete(String(args!.id));
      return null;
    },
    list_java: () => [
      { path: "C:\\Program Files\\Eclipse Adoptium\\jdk-21\\bin\\java.exe", major: 21, version: "21.0.4", arch: "x86_64", vendor: "Eclipse Adoptium" },
      { path: "C:\\Program Files\\Java\\jre1.8.0_421\\bin\\java.exe", major: 8, version: "1.8.0_421", arch: "x86_64", vendor: "Oracle Corporation" },
    ],
    list_loader_versions: () =>
      args!.kind === "quilt"
        ? []
        : [
            { id: "0.16.9", version: "0.16.9", stable: true },
            { id: "0.16.8", version: "0.16.8", stable: true },
            { id: "0.17.0-beta.1", version: "0.17.0-beta.1", stable: false },
          ],
    resource_target: () => ({ mcVersion: "1.21.1", loader: "fabric", dir: "C:/mc/versions/fabric-loader-0.16.9-1.21.1/mods", curseforgeViaMirror: true }),
    klpbbs_search: () => mockModSearch(args!.query as SearchQuery, "klpbbs") ?? ({
      total: 2,
      hits: [
        { source: "curseforge", id: "238222", slug: "jei", title: "JEI 物品管理器", description: "查询物品、配方与用途。", author: "mezz", iconUrl: null, downloads: 460000000, categories: ["物品管理"], updated: "2026-10-01T00:00:00Z", pageUrl: "https://www.curseforge.com/minecraft/mc-mods/jei" },
        { source: "modrinth", id: "AANobbMI", slug: "sodium", title: "钠 Sodium", description: "Minecraft 客户端渲染优化模组。", author: "jellysquid3", iconUrl: null, downloads: 80000000, categories: ["优化"], updated: "2026-10-01T00:00:00Z", pageUrl: "https://modrinth.com/mod/sodium" },
      ],
    }),
    resource_search: () => mockModSearch(args!.query as SearchQuery, args!.source) ?? ((args?.query as SearchQuery)?.kind === "modpack" ? modpackPage : {
      total: 2,
      hits: [
        { source: "modrinth", id: "PtjYWJkn", slug: "sodium-extra", title: "Sodium Extra", description: "A Sodium addon that adds features that shouldn't be in Sodium.", author: "FlashyReese", iconUrl: null, downloads: 29000000, categories: ["optimization", "utility"], updated: "2026-09-01T00:00:00Z", pageUrl: "https://modrinth.com/mod/sodium-extra" },
        { source: "modrinth", id: "AANobbMI", slug: "sodium", title: "Sodium", description: "The fastest rendering optimization mod for Minecraft.", author: "jellysquid3", iconUrl: null, downloads: 80000000, categories: ["optimization"], updated: "2026-10-01T00:00:00Z", pageUrl: "https://modrinth.com/mod/sodium" },
      ],
    }),
    resource_versions: () => [
      { source: "modrinth", id: "v1", projectId: "PtjYWJkn", name: "0.9.4", versionNumber: "mc1.21.1-0.9.4+fabric", gameVersions: ["1.21.1"], loaders: ["fabric"], published: "2026-09-01T00:00:00Z", releaseType: "release", file: { url: "", filename: "sodium-extra-0.9.4.jar", sha1: null, size: 1024000 }, dependencies: [] },
      { source: "modrinth", id: "v0", projectId: "PtjYWJkn", name: "0.9.3", versionNumber: "mc1.21.1-0.9.3+fabric", gameVersions: ["1.21.1"], loaders: ["fabric"], published: "2026-08-01T00:00:00Z", releaseType: "beta", file: { url: "", filename: "sodium-extra-0.9.3.jar", sha1: null, size: 1000000 }, dependencies: [] },
    ],
    resource_plan: () => ({
      items: [
        { source: "modrinth", projectId: "PtjYWJkn", title: "Sodium Extra", versionId: "v1", versionNumber: "mc1.21.1-0.9.4+fabric", file: { url: "", filename: "sodium-extra-0.9.4.jar", sha1: null, size: 1024000 }, requiredBy: null, replaces: [], compat: { status: "ok", problems: [], notes: ["已核对 76 个必需的 Mixin 注入点"] }, note: null, alternative: null, roots: [], incompatible: [], unresolved: [] },
        { source: "modrinth", projectId: "AANobbMI", title: "Sodium", versionId: "s1", versionNumber: "mc1.21.1-0.8.13-fabric", file: { url: "", filename: "sodium-fabric-0.8.13.jar", sha1: null, size: 2048000 }, requiredBy: "Sodium Extra", replaces: [], compat: { status: "ok", problems: [], notes: ["已核对 75 个必需的 Mixin 注入点"] }, note: "原定的 mc1.21.1-0.8.12 不兼容（CameraMixin 要修改的 Camera.setup 在当前游戏里不存在），已自动换成 mc1.21.1-0.8.13", alternative: null, roots: [], incompatible: [], unresolved: [] },
      ],
      alreadyInstalled: [],
      unresolved: [],
      optional: ["Iris Shaders", "Reese's Sodium Options"],
      incompatible: [],
    }),
    local_resources: () => mockLocal.get(`${args?.versionId}:${args?.kind}`) ?? (
      args?.kind === "resourcepack"
        ? [
            { filename: "Faithful 32x.zip", enabled: true, size: 15728640, projectId: null, slug: null, title: null, version: null },
            { filename: "my-pack", enabled: true, size: 0, projectId: null, slug: null, title: null, version: null },
          ]
        : args?.kind === "shader"
          ? [{ filename: "ComplementaryReimagined_r5.5.zip.disabled", enabled: false, size: 1048576, projectId: null, slug: null, title: null, version: null }]
          : [
              { filename: "sodium-fabric-0.8.13.jar", enabled: true, size: 2048000, projectId: "AANobbMI", slug: "sodium", title: "Sodium", version: "0.8.13" },
              { filename: "old-mod.jar.disabled", enabled: false, size: 51200, projectId: null, slug: null, title: null, version: null },
            ]),
    local_compat: () => [
      { filename: "sodium-fabric-0.8.13.jar", report: { status: "ok", problems: [], notes: ["已核对 75 个必需的 Mixin 注入点"] } },
      { filename: "old-mod.jar.disabled", report: { status: "problem", problems: ["需要 Minecraft [1.20,1.21)，当前是 1.21.1"], notes: [] } },
    ],
    mod_health: () => mockHealth(String(args!.versionId)),
    mod_fix_plan: () => {
      if (mockHealth(String(args!.versionId)).pending) throw JSON.stringify({ i18n: "err.resource.pending" });
      const files = args!.filenames as string[];
      const known = files.includes("guide.jar") && !location.search.includes("mockUnknown");
      return {
        items: known ? [{ source: "modrinth", projectId: "library", title: "Library", versionId: "1", versionNumber: "1.0",
          file: { url: "", filename: "library.jar", size: 130000, sha1: null }, requiredBy: "Guide", replaces: [], roots: files,
          compat: null, note: null, alternative: null, incompatible: [], unresolved: [] }] : [],
        alreadyInstalled: [], unresolved: [], optional: [], incompatible: [], unknownFiles: known ? [] : files, dependenciesOnly: true,
      };
    },
    modpack_versions: () => [
      { source: "modrinth", id: "fo1", projectId: "1KVo5zza", name: "6.5.0", versionNumber: "6.5.0", gameVersions: ["1.21.1"], loaders: ["fabric"], published: "2026-10-20T00:00:00Z", releaseType: "release", file: { url: "", filename: "Fabulously.Optimized-6.5.0.mrpack", sha1: null, size: 31000 }, dependencies: [] },
      { source: "modrinth", id: "fo0", projectId: "1KVo5zza", name: "6.4.1", versionNumber: "6.4.1", gameVersions: ["1.21"], loaders: ["fabric"], published: "2026-08-02T00:00:00Z", releaseType: "beta", file: { url: "", filename: "Fabulously.Optimized-6.4.1.mrpack", sha1: null, size: 30500 }, dependencies: [] },
    ],
    modpack_preview: () => {
      const old = /old\.zip|6\.4\.1/.test(String(args!.path));
      const version = old ? "6.4.1" : "6.5.0";
      const warnings = args!.path === "update.zip" ? [JSON.stringify({ i18n: "err.modpack.optifine" })] : [];
      return { suggestedName: `Fabulously Optimized-${version}`,
        info: { format: "modrinth", name: "Fabulously Optimized", version, author: "", summary: "Improve your graphics and performance with this simple modpack.", mc: old ? "1.21" : "1.21.1", loader: "fabric", loaderVersion: "0.19.3", fileCount: 50, overrideCount: 63, minMemoryMb: null, jvmArgs: [], gameArgs: [], warnings } };
    },
    modpack_download: () => (args!.version as ResourceVersion).file!.filename,
    modpack_import: () => {
      const id = String(args!.name), origin = args!.origin as PackPlatform | undefined;
      const version = origin?.versionId === "fo0" ? "6.4.1" : "6.5.0";
      packs.set(id, { format: "Modrinth", name: "Fabulously Optimized", version, baseline: true, ...origin });
      const mc = version === "6.4.1" ? "1.21" : "1.21.1";
      installed.push({ ...installed[0], id, modpack: "Fabulously Optimized", mcVersion: mc, inheritsFrom: mc, playTimeSecs: 0, playSegments: [{ id, secs: 0 }], lastPlayed: null });
      return id;
    },
    modpack_updates: () => {
      const current = packs.get(String(args!.versionId))?.versionId;
      const items = table.modpack_versions() as ResourceVersion[];
      const versions = current === "fo1" ? [] : items.filter(v => v.id !== current);
      return { versions, recommended: versions[0]?.id ?? null, currentMissing: !items.some(v => v.id === current),
        changelogs: { fo1: "https://modrinth.com/modpack/1KVo5zza/version/fo1" } };
    },
    modpack_link: () => {
      const id = String(args!.versionId), v = args!.version as ResourceVersion | undefined;
      const pack = packs.get(id)!;
      const current = installed.find(item => item.id === id)!;
      if (v && (!v.gameVersions.includes(current.mcVersion!) || !v.loaders.includes(current.loader!))) throw JSON.stringify({ i18n: "err.modpack.mismatch" });
      packs.set(id, { ...pack, baseline: true, version: v?.versionNumber ?? pack.version, source: v?.source, projectId: v?.projectId, versionId: v?.id });
    },
    modpack_update: async () => {
      await new Promise(r => setTimeout(r, 1800));
      const id = String(args!.versionId), pack = packs.get(id)!, v = args!.version as ResourceVersion | undefined;
      if (!!v === !!args!.path) throw JSON.stringify({ i18n: "err.modpack.link" });
      const origin = v ? { source: v.source, projectId: v.projectId, versionId: v.id } : undefined;
      const warnings = v ? [] : (table.modpack_preview() as import("./types").ModpackPreview).info.warnings;
      const current = installed.find(v => v.id === id)!;
      if (!pack?.baseline) throw JSON.stringify({ i18n: "err.modpack.link" });
      let backup = `${id} (${pack.version})`;
      for (let n = 2; packs.has(backup); n++) backup = `${id} (${pack.version}) (${n})`;
      installed.push({ ...current, id: backup });
      current.playSegments = [...current.playSegments, { id: crypto.randomUUID(), secs: 0 }];
      packs.set(backup, pack);
      packs.set(id, { name: pack.name, version: "6.5.0", format: "Modrinth", baseline: true, ...origin });
      current.mcVersion = current.inheritsFrom = "1.21.1";
      return { oldVersion: pack.version, newVersion: "6.5.0", backup, copied: 238, replaced: ["config/video.json"], conflicts: ["config/keymap.toml"],
        duplicates: ["mods/extra.jar"], incompatible: ["mods/old.jar"], disabled: ["mods/chat.jar"], restored: ["mods/map.jar"], warnings };
    },
    export_candidates: () => [
      { name: "config", isDir: true, defaultOn: true },
      { name: "mods", isDir: true, defaultOn: true },
      { name: "options.txt", isDir: false, defaultOn: true },
      { name: "resourcepacks", isDir: true, defaultOn: true },
      { name: "saves", isDir: true, defaultOn: false },
      { name: "screenshots", isDir: true, defaultOn: false },
    ],
    crash_rules_info: () => ({ version: 1, count: 25, custom: false }),
    analyze_log_text: () => ({
      exitCode: null,
      files: [],
      findings: [
        {
          id: "fabric-missing-dependency",
          title: "模组缺少前置：fabric-api",
          severity: "error",
          description: "模组「Sodium Extra」需要前置模组「fabric-api」，但没有安装。",
          solutions: ["去 Modrinth 或 CurseForge 下载「fabric-api」，放进这个版本的 mods 文件夹", "注意下载和游戏版本、加载器都对应的版本"],
          evidence: "- Mod 'Sodium Extra' (sodium-extra) 0.5.1 requires any version of fabric-api, which is missing!",
        },
        {
          id: "out-of-memory",
          title: "内存不足",
          severity: "error",
          description: "分配给游戏的内存不够用了（Java heap space）。",
          solutions: ["在「设置 → 最大内存」里调高分配"],
          evidence: "java.lang.OutOfMemoryError: Java heap space",
        },
      ],
    }),
    memory_info: () => ({ totalMb: 16384, autoMb: 4096 }),
    java_check: () => null,
    mp_status: () => ({ supported: true, installed: mp.installed, version: "0.4.2", running: mp.mode !== null, state: mp.mode ? mpState() : null }),
    mp_install: () => new Promise((r) => setTimeout(() => r(void (mp.installed = true)), 1200)),
    mp_host: () => ((mp.mode = "host"), (mp.since = Date.now()), mpState()),
    mp_join: () => ((mp.mode = "guest"), (mp.since = Date.now()), mpState()),
    mp_leave: () => void (mp.mode = null),
    cancel_job: () => undefined,
    take_pending_launch: () => null,
    create_shortcut: () => `C:/Users/Steve/Desktop/${args!.versionId} - 神权论坛启动器.lnk`,
    share_log: () => "https://mclo.gs/AbC123x",
    copy_version: () => {
      const src = installed.find((v) => v.id === args!.id);
      if (!src) throw "找不到这个版本";
      installed.push({ ...src, id: String(args!.newName), playTimeSecs: 0, playSegments: [{ id: String(args!.newName), secs: 0 }], lastPlayed: null });
      return args!.newName;
    },
    rename_version: () => {
      const v = installed.find((x) => x.id === args!.id);
      if (v) v.id = String(args!.newName);
      if (settings.lastVersion === args!.id) settings.lastVersion = String(args!.newName);
    },
    version_delete_info: () => ({ worlds: args!.id === "1.21.1" ? 0 : 2, backups: 1, bytes: 734003200, dependents: installed.filter((v) => v.inheritsFrom === args!.id).map((v) => v.id) }),
    delete_version: () => void installed.splice(0, installed.length, ...installed.filter((v) => v.id !== args!.id)),
    repair_version: () => {
      const v = installed.find((x) => x.id === args!.id);
      if (v) v.incomplete = false;
      return { total: 4210, downloaded: 3, skipped: 4207, failed: [] };
    },
    close_answer: () => undefined,
    list_optifine: () => [
      { type: "HD_U", patch: "J1", forge: "Forge 52.0.16", preview: false },
      { type: "HD_U", patch: "I9", forge: null, preview: false },
      { type: "HD_U_J2", patch: "pre3", forge: "Forge 52.0.20", preview: true },
    ],
    install_optifine: () => new Promise((r) => setTimeout(() => r(args?.name ?? "1.21.1-OptiFine_HD_U_J1"), 1500)),
    microsoft_login_start: () => ({ userCode: "GODBBS42", verificationUri: "https://www.microsoft.com/link", expiresIn: 900, interval: 5 }),
    microsoft_login_finish: () => new Promise(() => {}),
  };
  if (healthPreview && args?.kind === "mod") {
    const list = mockLocal.get(`${args.versionId}:mod`);
    if (list && cmd === "resource_install") {
      for (const item of (args.plan as import("./types").InstallPlan).items) {
        list.push({ filename: item.file.filename, title: item.title, enabled: true, version: item.versionNumber, size: item.file.size, slug: null, projectId: item.projectId });
      }
    }
    const index = list?.findIndex((m) => m.filename === args.filename) ?? -1;
    if (list && index >= 0 && cmd === "local_resource_delete") list.splice(index, 1);
    if (list && index >= 0 && cmd === "local_resource_toggle") {
      list[index] = { ...list[index], enabled: Boolean(args.enabled), filename: table.local_resource_toggle() as string };
    }
    if (list && cmd === "local_resources") return list.map((m) => ({ ...m })) as T;
  }
  return (table[cmd] ?? unsupported)() as T;
}
