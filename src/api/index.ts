import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  Account,
  AccountList,
  CrashAnalysis,
  DeleteInfo,
  DeviceCode,
  DirStats,
  DownloadReport,
  Dropped,
  DropSelection,
  ExportEntry,
  ExportOptions,
  ExportSummary,
  GameDirInfo,
  InstanceInfo,
  JavaIssue,
  InstanceSettings,
  World,
  WorldBackup,
  SavedServer,
  ServerRow,
  ServerStatus,
  Screenshot,
  MigrateProgress,
  MigrateReport,
  ModpackPreview,
  ModpackReport,
  ModpackUpdates,
  PackPlatform,
  GameExit,
  GameLog,
  InstalledVersion,
  InstallPlan,
  LocalCompat,
  LocalResource,
  UpdateCheck,
  UpdateRoot,
  ResourceKind,
  ResourceSource,
  ResourceVersion,
  SearchPage,
  SearchQuery,
  Skin,
  TargetInfo,
  InstallProgress,
  JavaInstall,
  LoaderKind,
  LoaderVersion,
  LaunchResult,
  MemoryInfo,
  ProbeResult,
  RulesInfo,
  Settings,
  ThemePreview,
  AnnouncementFeed,
  UpdateInfo,
  UpdateProgress,
  VersionManifest,
  MpState,
  MpStatus,
  OptiFineVersion,
  ModHealth,
  ModFixPlan,
  OptionsSource,
  OptionsCopied,
  SkinPreview,
  OldSaves,
} from "./types";
import { mock } from "./mock";
import { minecraftLang } from "../game-lang";
import { locale } from "../i18n";

/** 在普通浏览器里预览界面时没有 Tauri，用假数据代替 */
export const inTauri = "__TAURI_INTERNALS__" in window;

function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  return inTauri ? invoke<T>(cmd, args) : mock<T>(cmd, args);
}

function on<T>(event: string, cb: (payload: T) => void): Promise<UnlistenFn> {
  if (!inTauri && event === "game-exit") {
    const handler = (e: Event) => cb((e as CustomEvent<T>).detail);
    window.addEventListener("mock-game-exit", handler);
    return Promise.resolve(() => window.removeEventListener("mock-game-exit", handler));
  }
  if (!inTauri) return Promise.resolve(() => {});
  return listen<T>(event, (e) => cb(e.payload));
}

export const api = {
  getSettings: () => call<Settings>("get_settings"),
  saveSettings: (settings: Settings) => call<void>("save_settings", { settings }),
  /** path：刚选的图片路径（不传就用已保存的设置） */
  backgroundImage: (path?: string | null) => call<string | null>("background_image", { path: path ?? null }),
  themeExport: (path: string, name: string, author: string) => call<void>("theme_export", { path, name, author }),
  themePreview: (path: string) => call<ThemePreview>("theme_preview", { path }),
  themeImport: (path: string) => call<Settings>("theme_import", { path }),
  checkUpdate: () => call<UpdateInfo>("check_update"),
  /** 公告：force = 不看缓存，重新去 GitHub 拉 */
  getAnnouncements: (force = false) => call<AnnouncementFeed>("get_announcements", { force }),
  /** 下载并安装这个版本，装完会自己重启；失败会抛错 */
  installUpdate: (version: string) => call<void>("install_update", { version }),
  probeMirrors: () => call<ProbeResult[]>("probe_mirrors"),
  getVersionManifest: (force = false) => call<VersionManifest>("get_version_manifest", { force }),
  listInstalledVersions: () => call<InstalledVersion[]>("list_installed_versions"),
  installVersion: (id: string) => call<DownloadReport>("install_version", { id }),

  listAccounts: () => call<AccountList>("list_accounts"),
  addOfflineAccount: (name: string) => call<Account>("add_offline_account", { name }),
  /** 离线账号改名，UUID 不变 */
  renameOfflineAccount: (id: string, name: string) => call<Account>("rename_offline_account", { id, name }),
  microsoftLoginStart: () => call<DeviceCode>("microsoft_login_start"),
  microsoftLoginFinish: () => call<Account>("microsoft_login_finish"),
  microsoftLoginCancel: () => call<void>("microsoft_login_cancel"),
  addYggdrasilAccount: (server: string, username: string, password: string) =>
    call<Account>("add_yggdrasil_account", { server, username, password }),
  accountSkin: (id: string) => call<Skin | null>("account_skin", { id }),
  removeAccount: (id: string) => call<void>("remove_account", { id }),
  selectAccount: (id: string) => call<void>("select_account", { id }),
  skinFilePreview: (path: string) => call<SkinPreview>("skin_file_preview", { path }),
  accountSkinUpload: (id: string, path: string, slim: boolean, sha1: string) => call<Skin>("account_skin_upload", { id, path, slim, sha1 }),
  accountSkinReset: (id: string) => call<Skin | null>("account_skin_reset", { id }),

  listLoaderVersions: (kind: LoaderKind, mcVersion: string) => call<LoaderVersion[]>("list_loader_versions", { kind, mcVersion }),
  installLoader: (jobId: string, mcVersion: string, kind: LoaderKind, loaderId: string, name: string | null) =>
    call<string>("install_loader", { jobId, mcVersion, kind, loaderId, name }),
  renameVersion: (id: string, newName: string) => call<void>("rename_version", { id, newName }),

  listJava: (force = false) => call<JavaInstall[]>("list_java", { force }),
  memoryInfo: () => call<MemoryInfo>("memory_info"),
  javaCheck: (versionId: string) => call<JavaIssue | null>("java_check", { versionId }),

  resourceTarget: (versionId: string, kind: ResourceKind) => call<TargetInfo>("resource_target", { versionId, kind }),
  resourceSearch: (source: ResourceSource, query: SearchQuery) => call<SearchPage>("resource_search", { source, query }),
  klpbbsSearch: (query: SearchQuery) => call<SearchPage>("klpbbs_search", { query }),
  resourceVersions: (source: ResourceSource, projectId: string, kind: ResourceKind, versionId: string) =>
    call<ResourceVersion[]>("resource_versions", { source, projectId, kind, versionId }),
  resourcePlan: (kind: ResourceKind, versionId: string, resource: ResourceVersion) =>
    call<InstallPlan>("resource_plan", { kind, versionId, resource }),
  resourceInstall: (jobId: string, kind: ResourceKind, versionId: string, plan: InstallPlan) =>
    call<DownloadReport>("resource_install", { jobId, kind, versionId, plan }),
  localResources: (versionId: string, kind: ResourceKind) => call<LocalResource[]>("local_resources", { versionId, kind }),
  modUpdates: (versionId: string) => call<UpdateCheck>("mod_updates", { versionId }),
  modUpdatePlan: (jobId: string, versionId: string, updates: UpdateRoot[]) => call<InstallPlan>("mod_update_plan", { jobId, versionId, updates }),
  inspectDropped: (paths: string[], versionId: string | null = null) => call<Dropped[]>("inspect_dropped", { paths, versionId }),
  installDropped: (jobId: string, versionId: string, items: DropSelection[]) => call<DownloadReport>("install_dropped", { jobId, versionId, items }),
  localResourceToggle: (versionId: string, kind: ResourceKind, filename: string, enabled: boolean) =>
    call<string>("local_resource_toggle", { versionId, kind, filename, enabled }),
  localResourceDelete: (versionId: string, kind: ResourceKind, filename: string) =>
    call<void>("local_resource_delete", { versionId, kind, filename }),
  localCompat: (versionId: string) => call<LocalCompat[]>("local_compat", { versionId }),
  modHealth: (versionId: string) => call<ModHealth>("mod_health", { versionId }),
  modFixPlan: (jobId: string, versionId: string, filenames: string[]) => call<ModFixPlan>("mod_fix_plan", { jobId, versionId, filenames }),

  modpackPreview: (path: string) => call<ModpackPreview>("modpack_preview", { path }),
  modpackImport: (jobId: string, path: string, name: string, origin?: PackPlatform) => call<string>("modpack_import", { jobId, path, name, origin }),
  modpackVersions: (source: ResourceSource, projectId: string) => call<ResourceVersion[]>("modpack_versions", { source, projectId }),
  modpackDownload: (jobId: string, version: ResourceVersion) => call<string>("modpack_download", { jobId, version }),
  exportCandidates: (versionId: string) => call<ExportEntry[]>("export_candidates", { versionId }),
  modpackExport: (jobId: string, versionId: string, options: ExportOptions, outPath: string) =>
    call<ExportSummary>("modpack_export", { jobId, versionId, options, outPath }),
  modpackUpdates: (versionId: string) => call<ModpackUpdates>("modpack_updates", { versionId }),
  modpackLink: (jobId: string, versionId: string, version?: ResourceVersion, path?: string) =>
    call<void>("modpack_link", { jobId, versionId, source: version?.source, projectId: version?.projectId, version, path }),
  modpackUpdate: (jobId: string, versionId: string, version?: ResourceVersion, path?: string) =>
    call<ModpackReport>("modpack_update", { jobId, versionId, version, path }),

  analyzeLogText: (text: string) => call<CrashAnalysis>("analyze_log_text", { text }),
  crashRulesInfo: () => call<RulesInfo>("crash_rules_info"),
  updateCrashRules: (url: string) => call<RulesInfo>("update_crash_rules", { url }),
  resetCrashRules: () => call<RulesInfo>("reset_crash_rules"),

  /** server：启动后直接进这个服务器（可选） */
  /** gameLanguage：版本第一次启动（还没有 options.txt）时给游戏设的语言 */
  launchGame: (versionId: string, server?: string | null, autoJava = false) =>
    call<LaunchResult>("launch_game", { versionId, server: server ?? null, gameLanguage: minecraftLang(locale.value, navigator.languages ?? []), autoJava }),
  gameDirInfo: () => call<GameDirInfo>("game_dir_info"),
  dirStats: (path: string) => call<DirStats>("dir_stats", { path }),
  /** fromLegacy：把老版本默认位置里留下的数据搬到 to，而不是搬当前游戏目录 */
  gameDirMigrate: (to: string, moveFiles: boolean, fromLegacy = false) => call<MigrateReport>("game_dir_migrate", { to, moveFiles, fromLegacy }),
  gameDirMigrateCancel: () => call<void>("game_dir_migrate_cancel"),
  quickOpenFolder: (path: string) => call<void>("quick_open_folder", { path }),
  instanceInfo: (versionId: string) => call<InstanceInfo>("instance_info", { versionId }),
  instanceSave: (versionId: string, settings: InstanceSettings) => call<InstanceInfo>("instance_save", { versionId, settings }),
  worldList: (versionId: string) => call<World[]>("world_list", { versionId }),
  worldBackups: (versionId: string) => call<WorldBackup[]>("world_backups", { versionId }),
  worldBackup: (versionId: string, world: string) => call<WorldBackup>("world_backup", { versionId, world }),
  /** 世界已存在时会先自动备份一份，返回那份备份 */
  worldRestore: (versionId: string, file: string) => call<WorldBackup | null>("world_restore", { versionId, file }),
  worldBackupDelete: (versionId: string, file: string) => call<void>("world_backup_delete", { versionId, file }),
  serverList: (versionId: string) => call<SavedServer[]>("server_list", { versionId }),
  serverAdd: (versionId: string, name: string, address: string) => call<SavedServer[]>("server_add", { versionId, name, address }),
  serverUpdate: (versionId: string, index: number, name: string, address: string, row: ServerRow) =>
    call<SavedServer[]>("server_update", { versionId, index, name, address, expectedName: row.name, expectedIp: row.ip }),
  serverRemove: (versionId: string, index: number, row: ServerRow) =>
    call<SavedServer[]>("server_remove", { versionId, index, expectedName: row.name, expectedIp: row.ip }),
  serverMove: (versionId: string, from: number, to: number, row: ServerRow) =>
    call<SavedServer[]>("server_move", { versionId, from, to, expectedName: row.name, expectedIp: row.ip }),
  serverPing: (address: string) => call<ServerStatus>("server_ping", { address }),
  screenshotList: (versionId: string) => call<Screenshot[]>("screenshot_list", { versionId }),
  /** 图片原始字节 */
  screenshotData: (versionId: string, name: string) => call<ArrayBuffer>("screenshot_data", { versionId, name }),
  screenshotOpen: (versionId: string, name: string) => call<void>("screenshot_open", { versionId, name }),
  screenshotReveal: (versionId: string, name: string) => call<void>("screenshot_reveal", { versionId, name }),
  screenshotDelete: (versionId: string, name: string) => call<void>("screenshot_delete", { versionId, name }),
  optionsSources: (versionId: string) => call<OptionsSource[]>("options_sources", { versionId }),
  copyOptions: (versionId: string, fromId: string, common: boolean) => call<OptionsCopied>("copy_options", { versionId, fromId, common, gameLanguage: minecraftLang(locale.value, navigator.languages ?? []) }),
  oldSaves: (versionId: string) => call<OldSaves | null>("old_saves", { versionId }),
  oldSavesMove: (versionId: string) => call<void>("old_saves_move", { versionId }),
  quickRunProgram: (path: string) => call<void>("quick_run_program", { path }),
  killGame: (runId: string) => call<void>("kill_game", { runId }),
  /** 取消下载 / 安装 / 导入 / 启动准备；jobId 就是进度浮窗里的任务 id */
  cancelJob: (jobId: string) => call<void>("cancel_job", { jobId }),
  listOptifine: (mcVersion: string) => call<OptiFineVersion[]>("list_optifine", { mcVersion }),
  /** forge 为空：原版 + OptiFine 单独成版本；给了 Forge 的 loader id：装 Forge，OptiFine 作为模组放进 mods */
  installOptifine: (jobId: string, mcVersion: string, optifine: OptiFineVersion, forge: string | null, name: string | null) =>
    call<string>("install_optifine", { jobId, mcVersion, optifine, forge, name }),
  /** 复制版本，返回新版本 id */
  copyVersion: (id: string, newName: string) => call<string>("copy_version", { id, newName }),
  /** 上传日志到 mclo.gs，返回分享链接 */
  shareLog: (text: string) => call<string>("share_log", { text }),
  /** 桌面快捷方式带来的启动请求（只取一次） */
  takePendingLaunch: () => call<string | null>("take_pending_launch"),
  /** 在桌面建启动这个版本的快捷方式，返回文件路径 */
  createShortcut: (versionId: string) => call<string>("create_shortcut", { versionId }),
  mpStatus: () => call<MpStatus>("mp_status"),
  /** 下载陶瓦联机，进度走 install-progress（versionId = jobId） */
  mpInstall: (jobId: string) => call<void>("mp_install", { jobId }),
  mpHost: () => call<MpState>("mp_host"),
  mpJoin: (room: string) => call<MpState>("mp_join", { room }),
  mpLeave: () => call<void>("mp_leave"),
  /** 补全（重新校验）任意已安装的版本，包括加载器和整合包 */
  repairVersion: (id: string) => call<DownloadReport>("repair_version", { id }),
  versionDeleteInfo: (id: string) => call<DeleteInfo>("version_delete_info", { id }),
  /** 默认移到回收站；permanent = 彻底删除 */
  deleteVersion: (id: string, permanent: boolean) => call<void>("delete_version", { id, permanent }),
  /** 回答「还有任务，确定要关闭吗」 */
  closeAnswer: (close: boolean) => call<void>("close_answer", { close }),
};

export const onInstallProgress = (cb: (p: InstallProgress) => void) => on("install-progress", cb);
export const onGameLog = (cb: (p: GameLog) => void) => on("game-log", cb);
export const onUpdateProgress = (cb: (p: UpdateProgress) => void) => on("update-progress", cb);
export const onMigrateProgress = (cb: (p: MigrateProgress) => void) => on("migrate-progress", cb);
export const onGameExit = (cb: (p: GameExit) => void) => on("game-exit", cb);
export const onMultiplayerState = (cb: (p: MpState) => void) => on("multiplayer-state", cb);
/** 启动器已经开着时又从桌面快捷方式打开：要启动的版本 id */
export const onLaunchRequest = (cb: (versionId: string) => void) => on("launch-request", cb);
/** 有任务在跑时用户点了关闭窗口，后端先拦下等界面确认 */
export const onCloseRequested = (cb: () => void) => on("close-requested", cb);
