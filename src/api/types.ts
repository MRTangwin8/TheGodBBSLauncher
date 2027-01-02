// 和 Rust 侧 serde 结构保持一致（camelCase）

export type VersionKind = "release" | "snapshot" | "old_beta" | "old_alpha";

export interface ManifestEntry {
  id: string;
  type: VersionKind;
  url: string;
  time: string;
  releaseTime: string;
  sha1?: string;
}

export interface VersionManifest {
  latest: { release: string; snapshot: string };
  versions: ManifestEntry[];
}

export interface InstalledVersion {
  id: string;
  kind?: string;
  inheritsFrom?: string;
  releaseTime?: string;
  hasJar: boolean;
  loader: LoaderKind | null;
  mcVersion: string | null;
  playTimeSecs: number;
  playSegments: { id: string; secs: number }[];
  lastPlayed: number | null;
  modpack: string | null;
  /** 上次安装 / 补全没有完成（取消、断网等），补全文件或直接启动会接着下 */
  incomplete: boolean;
  /** 单独安装的 OptiFine 版本，如 HD_U_J1 */
  optifine: string | null;
}

export type SourcePref = "auto" | "official" | "bmclapi";
export type Source = "official" | "bmclapi";

export interface Settings {
  gameDir: string;
  downloadSource: SourcePref;
  concurrency: number;
  javaPath: string | null;
  memoryMb: number | null;
  jvmArgs: string;
  gameArgs: string;
  isolateVersions: boolean;
  windowWidth: number | null;
  windowHeight: number | null;
  crashRulesUrl: string;
  curseforgeApiKey: string;
  layout: "classic" | "sidebar" | "modern";
  palette: string;
  theme: "light" | "dark" | "system";
  backgroundImage: string | null;
  lastVersion: string | null;
  autoCheckUpdate: boolean;
  skippedUpdate: string | null;
  announcementsEnabled: boolean;
  dismissedAnnouncements: string[];
  /** 做完（或跳过）首次启动引导 */
  onboarded: boolean;
  buttons: Buttons;
  customPalette: CustomPalette;
  tweaks: Tweaks;
  /** 界面语言；auto 按系统语言选 */
  language: "auto" | "zh-CN" | "en" | "ja";
}

export interface Announcement {
  id: string;
  title: string;
  /** 纯文本，可以有换行 */
  body: string;
  date: string;
  level: "info" | "notice" | "warn";
  pinned: boolean;
  link: string | null;
  linkText: string;
  expires: string | null;
}

export interface AnnouncementFeed {
  items: Announcement[];
  fetchedAt: number;
  /** true = 这次没拉成功，显示的是上次缓存的 */
  stale: boolean;
}

export type LaunchStyle = "stone" | "flat" | "pill";

export type QuickAction =
  | { type: "openFolder"; path: string }
  | { type: "openUrl"; url: string }
  | { type: "launch"; versionId: string; server?: string | null }
  | { type: "runProgram"; path: string };

export interface QuickButton {
  id: string;
  label: string;
  icon: string;
  action: QuickAction;
}

/** 启动按钮、导航栏、首页快捷按钮的自定义。不进主题文件（快捷按钮能运行本地程序） */
export interface Buttons {
  launchLabel: string;
  launchStyle: LaunchStyle;
  /** #rrggbb；空 = 跟随配色方案 */
  launchColor: string;
  launchSound: boolean;
  launchShortcut: boolean;
  navOrder: string[];
  navHidden: string[];
  quick: QuickButton[];
}

export interface UpdateInfo {
  current: string;
  latest: string | null;
  hasUpdate: boolean;
  /** 发布页网址，只用来在系统浏览器里打开 */
  url: string | null;
  /** 更新说明（纯文本） */
  notes: string;
  published: string | null;
  prerelease: boolean;
  /** 能不能在应用内直接安装（打包时带了更新签名公钥才行） */
  canInstall: boolean;
}

export interface GameDirInfo {
  current: string;
  /** 启动器所在目录旁边的 .minecraft（装在不能写的位置时是备用位置） */
  recommended: string;
  /** 老版本默认放的位置 */
  legacy: string;
  /** 现在用的正是老位置 */
  currentIsLegacy: boolean;
  /** 现在用的不是老位置，但老位置里还留着游戏数据 */
  legacyHasData: boolean;
}

export interface DirStats {
  exists: boolean;
  empty: boolean;
  files: number;
  bytes: number;
}

export interface MigrateProgress {
  stage: "scanning" | "moving" | "copying" | "verifying" | "cleaning";
  bytes: number;
  totalBytes: number;
  files: number;
  totalFiles: number;
}

export interface MigrateReport {
  /** false = 只改了位置，没搬文件 */
  moved: boolean;
  /** true = 同盘直接移动 */
  renamed: boolean;
  bytes: number;
  files: number;
  /** 已复制成功但旧目录里没能删掉的东西 */
  leftover: string[];
}

export interface UpdateProgress {
  downloaded: number;
  total: number | null;
}

/** 自定义配色的四个基础色（#rrggbb） */
export interface CustomPalette {
  accent: string;
  surface: string;
  text: string;
  wood: string;
}

/** 外观细调；null 表示用布局默认值 */
export interface Tweaks {
  radius: number | null;
  cardOpacity: number | null;
  cardBlur: number | null;
  bgBlur: number;
  bgDim: number;
  fontSize: number;
  font: string;
  animations: boolean;
}

export interface ThemePreview {
  name: string;
  author: string;
  layout: Settings["layout"] | null;
  palette: string | null;
  theme: Settings["theme"] | null;
  customPalette: CustomPalette | null;
  /** 背景图 data URL */
  background: string | null;
}

export interface ProbeResult {
  source: Source;
  millis: number | null;
}

export interface Progress {
  totalFiles: number;
  finishedFiles: number;
  skippedFiles: number;
  failedFiles: number;
  totalBytes: number;
  downloadedBytes: number;
  speed: number;
}

export type Stage = "versionJson" | "assetIndex" | "files" | "java" | "loader" | "processor";

export interface InstallProgress {
  versionId: string;
  stage: Stage;
  progress: Progress;
}

export interface DownloadReport {
  total: number;
  downloaded: number;
  skipped: number;
  failed: { path: string; reason: string }[];
}

export type AccountKind = "offline" | "microsoft" | "yggdrasil";

export interface Account {
  id: string;
  kind: AccountKind;
  name: string;
  uuid: string;
  server?: string;
  serverName?: string;
}

export interface Skin {
  dataUrl: string;
  slim: boolean;
}

export interface AccountList {
  accounts: Account[];
  selected: string | null;
}

export interface DeviceCode {
  userCode: string;
  verificationUri: string;
  expiresIn: number;
  interval: number;
}

export interface SkinPreview {
  dataUrl: string;
  width: number;
  height: number;
  sha1: string;
}

export interface JavaInstall {
  path: string;
  major: number;
  version: string;
  arch: string;
  vendor: string | null;
}

export interface MemoryInfo {
  totalMb: number;
  autoMb: number;
}

export interface LaunchResult {
  runId: string;
  versionId: string;
  player: string;
  /** 登录服务器连不上，用上次的登录信息离线启动的 */
  offline: boolean;
}

/** 玩家指定的 Java 不适合这个版本 */
export interface JavaIssue {
  kind: "missing" | "tooOld" | "tooNew" | "arch";
  required: number;
  actual: number | null;
  path: string;
}

/** 删除版本前要告诉用户的信息 */
export interface DeleteInfo {
  worlds: number;
  backups: number;
  bytes: number;
  dependents: string[];
}

export interface GameLog {
  runId: string;
  /** 一批日志行（后端每 100 毫秒攒一批，免得游戏刷日志时把界面卡死） */
  lines: string[];
}

export interface GameExit {
  runId: string;
  versionId: string;
  code: number | null;
  killed: boolean;
  /** 后端结合加载失败和正常关闭记录判断，不能只看退出码 */
  normal: boolean;
  analysis: CrashAnalysis | null;
}

export type Severity = "error" | "warning" | "info";

export interface Finding {
  id: string;
  title: string;
  severity: Severity;
  description: string;
  solutions: string[];
  evidence: string | null;
}

export interface CrashAnalysis {
  exitCode: number | null;
  findings: Finding[];
  files: string[];
}

export interface RulesInfo {
  version: number;
  count: number;
  custom: boolean;
}

export type LoaderKind = "fabric" | "quilt" | "forge" | "neoforge";

/** OptiFine 的一个版本（来自 BMCLAPI） */
export interface OptiFineVersion {
  /** 如 HD_U、HD_U_J1 */
  type: string;
  /** 如 J1、pre10 */
  patch: string;
  /** 推荐搭配的 Forge；不能装进 Forge 时为 null */
  forge: string | null;
  preview: boolean;
}

export interface LoaderVersion {
  id: string;
  version: string;
  stable: boolean;
}

export type ResourceSource = "modrinth" | "curseforge";
export type ResourceKind = "mod" | "resourcepack" | "shader" | "modpack";
export type SortBy = "relevance" | "downloads" | "updated";

export interface SearchQuery {
  query: string;
  kind: ResourceKind;
  gameVersion: string | null;
  loader: LoaderKind | null;
  sort: SortBy;
  offset: number;
  limit: number;
}

export interface Project {
  source: ResourceSource;
  id: string;
  slug: string;
  title: string;
  description: string;
  author: string;
  iconUrl: string | null;
  downloads: number;
  categories: string[];
  updated: string;
  pageUrl: string;
}

export interface SearchPage {
  hits: Project[];
  total: number;
}

export interface ResFile {
  url: string;
  filename: string;
  sha1: string | null;
  size: number;
}

export interface ResourceVersion {
  source: ResourceSource;
  id: string;
  projectId: string;
  name: string;
  versionNumber: string;
  gameVersions: string[];
  loaders: string[];
  published: string;
  releaseType: string;
  file: ResFile | null;
  dependencies: { projectId: string; versionId: string | null; kind: string }[];
}

export interface PlanItem {
  source: ResourceSource;
  projectId: string;
  title: string;
  versionId: string;
  versionNumber: string;
  file: ResFile;
  requiredBy: string | null;
  replaces: string[];
  compat: CompatReport | null;
  note: string | null;
  alternative: ResourceVersion | null;
  roots: string[];
  incompatible: string[];
  unresolved: string[];
}

export interface CompatReport {
  status: "ok" | "problem" | "unknown";
  problems: string[];
  notes: string[];
}

export interface LocalCompat {
  filename: string;
  report: CompatReport;
}

export interface InstallPlan {
  /** 计划是按哪个文件夹算的，安装时后端会核对 */
  dir?: string;
  items: PlanItem[];
  alreadyInstalled: string[];
  unresolved: string[];
  optional: string[];
  incompatible: string[];
}

export interface TargetInfo {
  mcVersion: string | null;
  loader: LoaderKind | null;
  dir: string;
  curseforgeViaMirror: boolean;
}

export interface Dropped {
  path: string;
  filename: string;
  kind: ResourceKind | "unknownJar" | "optifine" | "installer" | "datapack" | "world" | "unsupported";
  name: string;
  modId: string | null;
  loaders: LoaderKind[];
  size: number;
  issue: string | null;
  compat: CompatReport | null;
  replaces: string[];
  installed: boolean;
  hash: string;
}

export type DropSelection = Pick<Dropped, "path" | "kind" | "hash" | "replaces"> & { allowUnknown: boolean };

export interface LocalResource {
  slug: string | null;
  filename: string;
  enabled: boolean;
  size: number;
  projectId: string | null;
  title: string | null;
  version: string | null;
}

/** 可以更新的模组（Modrinth 或 CurseForge 上认得出的） */
export interface ModUpdate {
  filename: string;
  enabled: boolean;
  projectId: string;
  title: string;
  /** 现在装的版本号 */
  current: string;
  latest: ResourceVersion;
}

export interface UpdateRoot {
  resource: ResourceVersion;
  filename: string;
  enabled: boolean;
}

export interface UpdateCheck {
  updates: ModUpdate[];
  /** 两个平台都认不出的模组数 */
  unknown: number;
}

export interface ModHealthFile {
  filename: string;
  name: string;
  version: string;
  modified: number; // Unix 毫秒
}

export interface ModIssue {
  kind: "duplicate" | "missing" | "version" | "breaks" | "wrongLoader";
  severity: "error" | "warning";
  modId: string;
  files: ModHealthFile[];
  range: string;
  current: string;
  disabled: string[];
}

export interface ModHealth { issues: ModIssue[]; checked: number; pending: boolean }
export interface ModFixPlan extends InstallPlan { unknownFiles: string[]; dependenciesOnly: boolean }

export type PackFormat = "modrinth" | "curseforge" | "mcbbs";

export interface ModpackInfo {
  format: PackFormat;
  name: string;
  version: string;
  author: string;
  summary: string;
  mc: string;
  loader: LoaderKind | null;
  loaderVersion: string | null;
  fileCount: number;
  overrideCount: number;
  minMemoryMb: number | null;
  jvmArgs: string[];
  gameArgs: string[];
  warnings: string[];
}

export interface ModpackPreview {
  info: ModpackInfo;
  suggestedName: string;
}

export interface ExportEntry {
  name: string;
  isDir: boolean;
  defaultOn: boolean;
}

export interface ExportOptions {
  format: PackFormat;
  name: string;
  version: string;
  author: string;
  summary: string;
  include: string[];
}

export interface ExportSummary {
  path: string;
  linked: number;
  bundled: number;
}

export interface PackPlatform {
  source: ResourceSource;
  projectId: string;
  versionId: string;
}
export interface ModpackOrigin {
  format: string;
  name: string;
  version: string;
  source?: ResourceSource | null;
  projectId?: string | null;
  versionId?: string | null;
}
export interface ModpackUpdates {
  versions: ResourceVersion[];
  recommended: string | null;
  currentMissing: boolean;
  changelogs: Record<string, string>;
}
export interface ModpackReport {
  oldVersion: string;
  newVersion: string;
  backup: string;
  copied: number;
  replaced: string[];
  conflicts: string[];
  duplicates: string[];
  incompatible: string[];
  disabled: string[];
  restored: string[];
  warnings: string[];
}

/** 版本管理 → 管理：这个版本自己的设置，空着的跟随全局 */
export interface InstanceSettings {
  isolated: boolean;
  javaPath: string | null;
  memoryMb: number | null;
  /** 一行文本，写法和全局设置一样 */
  jvmArgs: string;
  gameArgs: string;
}

export interface InstanceInfo {
  settings: InstanceSettings;
  /** 整合包建议的最少内存 */
  minMemoryMb: number | null;
  modpack: ModpackOrigin | null;
  modpackBaseline: boolean;
  /** 这个版本运行时用的游戏目录（存档、模组都在这里） */
  gameDir: string;
  globalIsolate: boolean;
  playTimeSecs: number;
  lastPlayed: number | null;
}

export interface World {
  folder: string;
  size: number;
  modified: number | null;
  hasIcon: boolean;
}

export interface WorldBackup {
  file: string;
  world: string;
  size: number;
  created: number;
}

/** servers.dat 里的一个服务器 */
export interface SavedServer {
  name: string;
  ip: string;
  /** 游戏缓存的图标，PNG 的 base64（不带 data: 前缀） */
  icon: string | null;
  hidden: boolean;
}

export type ServerRow = Pick<SavedServer, "name" | "ip">;

/** 服务器状态查询结果；文字内容来自对方服务器，只当纯文本显示 */
export interface ServerStatus {
  version: string;
  protocol: number;
  online: number;
  max: number;
  motd: string;
  sample: string[];
  favicon: string | null;
  latencyMs: number;
}

export interface Screenshot {
  name: string;
  size: number;
  /** Unix 秒 */
  modified: number;
}

export interface OptionsSource { id: string; keys: number; modified: number }
export interface OptionsCopied { copied: number; skipped: number; common: number }
export interface OldSaves { path: string; worlds: number; shared: boolean }

/** 联机房间里的一个人；名字是对方自己填的，只当纯文本显示 */
export interface MpProfile {
  name: string;
  kind: "HOST" | "LOCAL" | "GUEST";
}

/** 陶瓦联机的状态（后端整理过的 /state），stopped 表示陶瓦进程已经退出 */
export interface MpState {
  state:
    | "waiting"
    | "host-scanning"
    | "host-starting"
    | "host-ok"
    | "guest-connecting"
    | "guest-starting"
    | "guest-ok"
    | "exception"
    | "stopped"
    | "unknown";
  index: number;
  room: string | null;
  profiles: MpProfile[];
  difficulty: "UNKNOWN" | "EASIEST" | "SIMPLE" | "MEDIUM" | "TOUGH" | null;
  /** 加入成功后的本机地址，如 127.0.0.1:25566 */
  address: string | null;
  /** exception 的类型 0~5 */
  error: number | null;
}

export interface MpStatus {
  /** 这个平台 / 发行版本能不能用联机 */
  supported: boolean;
  installed: boolean;
  version: string;
  running: boolean;
  state: MpState | null;
}
