# AGENTS.md：神权论坛启动器协作手册

写给并行开发本项目的 Agent 和人看：读完它就能接手任意模块，并且和别人不打架。
项目简介和命令行示例见 [README.md](README.md)；当前状态、已知限制和路线图见 [docs/STATUS.md](docs/STATUS.md)。

---

## 1. 一句话概览

跨平台 Minecraft Java 版启动器，技术栈是 **Tauri 2 + Vue 3 + TypeScript + Rust**，界面致敬 MCBBS 论坛。

- **Rust 后端**：分两层。`engine/` 是和 Tauri 无关的纯逻辑，可以写单测和 example；`commands/` 是暴露给前端的 IPC 薄封装。
- **Vue 前端**：只通过 `src/api/index.ts` 和后端通信。浏览器里没有 Tauri，这时自动改用 `src/api/mock.ts` 的假数据，所以 `npm run dev` 能单独预览界面。

## 2. 红线（任何改动都必须遵守）

1. **不分发游戏文件**：所有 Minecraft 文件只从 Mojang 官方源或 BMCLAPI 镜像下载，仓库和安装包里不放任何游戏资源。
2. **素材全部原创**：图标（`PixelIcon` / `ModernIcon`）、背景、Logo 一律用 CSS 或 SVG 自己画。不用 MCBBS 官方 Logo 或图片，也不用其他启动器（HMCL、PCL、BakaXL 等）的素材和名字。界面文案里不提其他启动器。
3. **凭据安全**：
   - 账号令牌经 AES-GCM 加密存在 `accounts.json`，密钥在系统钥匙串，见 `engine/auth/vault.rs`。普通账号切换、增删和离线改名先写盘，成功后才替换内存；`update_session` 因 refresh token 可能失效，保留先改内存再写盘。
   - 启动和微软换皮肤共用 `microsoft::session`，按账号加锁刷新；微软和外置登录都用 `update_session` 一起回写名字、UUID 和凭据，不能用会切换当前账号的 `upsert`。
   - 换肤或恢复默认以服务器成功为准，直接更新 Pinia 的 `skins`；`cache/skins` 的图片和模型信息成对保存，缓存失败尽量清掉两者。不要马上查询会话服务器（可能返回旧皮肤）；上传核对预览时的 SHA1，只在 401 后重试一次。
   - 不要打印令牌，不要把令牌写进日志，也不要把令牌传给前端。
   - CurseForge Key 由用户自己在设置里填写，不要写进代码或提交。
   - **密钥文件永远不放在仓库目录里**：生成更新签名密钥等文件时用仓库外的**绝对路径**（`~` 在有的 Windows 终端里不会展开，会在当前目录建出一个叫 `~` 的文件夹）；`.gitignore` 已忽略 `*.key`、`*.key.pub`、`.tauri/` 和 `/~/` 作为兜底。
   - **提交前必须看一眼 `git status`**，不要无脑 `git add -A`；用户刚在仓库里生成或下载过东西时尤其要看。2026-10-26 就是这样把更新私钥提交并推送到了公开仓库，只能作废重新生成。
4. **快捷键屏蔽**：`src/shortcuts.ts` 屏蔽了 F12、Ctrl+P、Ctrl+R 等浏览器行为，新增功能不要依赖这些按键。全局启动快捷键在弹窗（包括 `dialog[open]`）里不触发。
5. **界面文案不写死在组件里**：一律写进 `src/i18n/` 的语言包，简体中文是原文，English、日本語要同步补齐（见第 4 节「多语言」）。中文可以带一点论坛味（"神权""版主提示"），但要说清楚。
6. **只在维护者明确要求时提交**。提交信息用中文，一行概括，例如 `资源中心：……`。

## 3. 目录与职责

```
src-tauri/src/
  lib.rs              注册插件、AppState、所有 command（★ 冲突热点）
  config/mod.rs       全局 Settings（★ 冲突热点：加字段要同步前端）
  edition.rs          发行版本：普通版 / 微软商店版（`--features store`）
  commands/           IPC 层，每个文件对应一个领域
    settings / versions / accounts / loaders / java / game / resources / modpack / crash
  engine/             纯逻辑，不依赖 Tauri
    meta/             版本清单、version.json 解析、平台规则、inheritsFrom 合并
    download/         并发下载器（断点续传、SHA1、重试、镜像回退）
    mirror/           官方 / BMCLAPI 改写与测速
    install/          原版安装、已安装版本列表（InstalledVersion）
    instance.rs       每个版本的实例配置（专用 Java / 内存 / 参数、游玩时长、整合包来源）
    saves.rs          存档列表、备份成 zip、从备份恢复（解压前校验路径）
    servers.rs        servers.dat（NBT，编辑、删除、移动前按行号核对界面读到的 name / ip，不符就拒写并刷新；其他字段保留）、服务器状态查询（Server List Ping + SRV）
    screenshots.rs    截图列表；图片经 screenshot_data 命令读成字节给界面，不开放本地文件协议
    java/             扫描本机 Java、下载 Mojang runtime；官方缺的平台从 Azul Zulu 下载（zulu.rs，只认 cdn.azul.com + SHA256）
    launch/           拼启动参数、natives、log4j 日志解析
    loader/           Fabric / Quilt（meta profile）、Forge / NeoForge（安装器 processors）
    auth/             微软设备码、离线、外置登录（authlib-injector）、皮肤、加密存储
    resources/        Modrinth / CurseForge 搜索、依赖解析、兼容性检查（classfile / Mixin）
    modpack/          mrpack / CurseForge / MCBBS 整合包导入导出
    crash/            崩溃分析：rules.json 规则库、测试样例（fixtures）
    multiplayer/      联机：陶瓦联机发行包（版本和 SHA256 写死）、进程、本机 HTTP 接口、房间码校验
  examples/           命令行冒烟测试（install / launch / loader / resources / compat / analyze / modpack / multiplayer）

src/
  main.ts             挂载应用，引入主题 CSS，安装快捷键屏蔽
  App.vue             布局切换器 + 全局浮层（进度、整合包导入、拖放导入）
  appearance.ts       布局 / 配色 / 深浅色 / 背景图 → <html data-layout data-palette data-theme>
  router.ts           navItems：导航项和路由的唯一来源（★ 冲突热点）
  shortcuts.ts        屏蔽浏览器快捷键
  api/
    index.ts          所有 IPC 调用（★ 冲突热点）
    types.ts          前后端共享的类型（★ 冲突热点，必须和 Rust 的 serde 结构一致）
    mock.ts           浏览器预览用的假数据（★ 冲突热点）
  layouts/            三种外壳：ClassicShell（默认）/ SidebarShell / ModernShell
  views/              每个路由一个页面
  components/         通用组件；home/ 下是首页的两种形态（ForumHome / LaunchHome / QuickLaunch）；instance/ 下是版本管理页的服务器、截图两个标签
  composables/        useLauncher：首页启动逻辑，两种首页共用
  stores/             Pinia：settings / versions / accounts / game / modpack
  themes/
    mcbbs-classic.css 基础变量（默认 MCBBS 配色）和全局组件样式（.box、.btn、.tag……）
    palettes.css      其余配色：grass / nether / end / ocean / cherry / stone，各有深浅两套
    layouts.css       按布局覆盖变量：classic 直角不透明，modern 中性亚克力
```

## 4. 跨层约定

### 新增一个后端能力（command）
1. 逻辑写在 `engine/<领域>/`，能测就写 `#[cfg(test)]`，必要时加一个 `examples/`。
2. 在 `commands/<领域>.rs` 加 `#[tauri::command]`。参数和返回值用 `#[serde(rename_all = "camelCase")]`。错误统一转成 `String`，内容写中文、给出可操作的提示。
3. 在 `lib.rs` 的 `generate_handler!` 里注册。
4. 前端三处同步：
   - `api/types.ts` 加类型；
   - `api/index.ts` 加 `call<T>("snake_name", { camelArgs })`；
   - `api/mock.ts` 加假数据，否则浏览器预览会报错。
5. 需要新权限时（窗口、对话框等）改 `src-tauri/capabilities/default.json`。

### 网络请求
- 共用的 HTTP 客户端（`engine::http_client`）开了 gzip / brotli，搜索和元数据接口压缩后小 4~10 倍（CurseForge 镜像一页 555 KB，不压缩要等 20 多秒，压缩后 3 秒）。
- **下载文件的请求必须显式带 `Accept-Encoding: identity`**（`engine/download` 里两处），断点续传和大小校验都按原始字节算，不能让对方压缩。新增下载路径时照做，`http_tests.rs` 里有回归测试。
- 搜索类命令用 `engine::http::within(SEARCH_TIMEOUT, …)` 包一层总超时，对方卡住时给出明确提示，不让界面一直转圈。

### 按钮自定义与公告
- **按钮自定义**（`settings.buttons`，Rust 在 `config/buttons.rs`，前端在 `buttons.ts` / `buttons-logic.ts` / `ButtonSettings.vue`）：启动按钮外观、导航栏顺序与隐藏、首页快捷按钮。
  - **不进 `.godtheme`**：快捷按钮能运行本地程序，不能让别人分享的主题带进来；新增会被导出的外观字段时别把它们带进去。
  - 设置文件里的值按不可信数据处理：`Settings::sanitized` 在保存和读取时都过一遍，不合格的整个丢掉；前端校验（`buttons-logic.ts`）和后端规则要保持一致，改一边要改另一边。
  - 「运行程序」：后端 `quick_run_program` 只允许运行**已保存在按钮里**的路径，界面每次运行前还会弹窗确认；不要加"任意路径"的入口。
  - 首页、主题中心、设置不能从导航栏隐藏（`ALWAYS_VISIBLE`），免得用户把自己锁在设置外面。
  - 游戏语言：`launch_game` 的 `gameLanguage`（`src/game-lang.ts` 按启动器 / 系统语言算出，如 `zh_tw`）只在版本目录里还没有 `options.txt` 时写进去（`engine/launch/options.rs`），不会改玩家自己的设置。
  - 「启动并进服务器」：`launch_game` 的 `server` 参数经 `engine/launch/server.rs` 校验后才变成启动参数（1.20 起用 `--quickPlayMultiplayer`，更早的用 `--server/--port`）。
- **联机（陶瓦联机）**：设计见 [docs/MULTIPLAYER.md](docs/MULTIPLAYER.md)。
  - 只下载并运行**未经修改**的陶瓦官方发行包，通过它的本机 HTTP 接口控制，不链接、不改它的代码；按它 AGPL 许可的例外条款，联机页底部和「关于」里的版权标注**不能去掉**。
  - 版本和每个平台的 SHA256 写死在 `engine/multiplayer/release.rs`，升级陶瓦就改这张表。
  - 陶瓦全局只跑一个实例，别的程序可能也在用：启动器退出时只关自己拉起、且没有别人房间的实例（`commands/multiplayer.rs` 的 `shutdown`）。
  - 商店版不提供联机（导航不显示，后端命令拒绝）；macOS 版陶瓦要配合安装包装的后台服务，暂不支持。
  - 以后如果改成自己实现（Scaffolding 协议 + EasyTier），**不能抄或改写陶瓦的源码**（AGPL），只按协议文档写。
- **OptiFine**（`engine/loader/optifine.rs`）：列表和安装包只从 BMCLAPI 拿。单独安装 = 运行安装包自带的 `optifine.Patcher <原版 jar> <安装包> <输出>` 生成补丁库 + 解出 `launchwrapper-of` + 写继承原版、主类 LaunchWrapper、带 `--tweakClass optifine.OptiFineTweaker` 的版本 json；装进 Forge = 安装包直接放进 mods。安装包缓存在 `runtime_dir` 下（商店版的 Java 读不到 AppData）。不是 `LoaderKind`：资源中心把单独的 OptiFine 版本当原版。
- **桌面快捷方式**（`engine/shortcut.rs`）：运行 `<启动器> --launch <版本>`。`tauri-plugin-single-instance` 必须第一个注册，已开着时把参数转给已有窗口（`launch-request` 事件），没开着就放进 `AppState::pending_launch` 等界面来取。Windows 写 `.lnk`（PowerShell 的值走环境变量），Linux 写 `.desktop`，macOS 和商店版不支持。
- **分享日志**（`engine/logshare.rs`）：上传到 mclo.gs，前端先 `ask` 确认；上传前换掉用户目录、只留结尾 24000 行。只认 `https://mclo.gs/` 开头的返回链接。
- **公告栏**：`engine/announce.rs` 启动时从仓库根目录的 `announcements.json` 拉一次（运行期间不拉），格式、发布方法、限制见 [docs/ANNOUNCEMENTS.md](docs/ANNOUNCEMENTS.md)。内容全部当纯文本、链接只放行 http(s)；提交公告时在提交说明里写 `[skip ci]`，免得白白跑一次构建。

### 资源安装与模组中文名
- 模组体检只检查顶层依赖和顶层之间的冲突；内嵌模组仅作可能的提供者，别名不算顶层重复。体检查 4 层（Fabric / Quilt 也查清单声明的合法路径），`check_jar` 查 2 层。NeoForge 从 1.20.5 / 24w14a 起只认自己的清单；Fabric / Quilt 的点号开头文件只展示，不算已装。清单字段和条数要限长，缺前置按 ID 合并；有 Fabric / Quilt 依赖覆盖文件时，缺失、版本、冲突只警告。读失败不缓存。
- 启动从体检开始占用版本任务，取消时释放；最多等 5 秒，只有错误才询问。有待续传清单时返回 `pending`，先继续安装。补前置只从问题文件展开，按全部启用且适用的顶层模组约束选版本，预检下载失败就重试，不更新本体；明确不满足时同项目最多另试 6 个，跨平台按 SHA1 和主 ID 去重。`mod_ids` 只额外认 Fabric 别名，文件身份用 `primary_mod_ids`。
- 下载、批量更新和拖入共用 `engine/resources/resolve/transaction.rs`：在目标盘 `.godbbs-staging` 备齐文件，拿换入锁后复核，整批成功才清旧文件；回滚失败保留 `old`。批量更新用 `mod_update_plan` 合并前置。`InstallPlan.dir` 记着计划是按哪个文件夹算的，安装时对不上（中途换了游戏目录）就拒绝。
- 目录占用按实际游戏目录登记（共享目录也算）：启动用 `launching`，替换资源、维护存档用 `maintain`。存档备份、恢复、删备份用 `maintain_worlds`，在 `maintain` 之外再互斥，两个守卫都要拿。资源安装、拖入、开关、删除、删截图和整合包导出全程持有 `writing_instance`，可与启动、维护共存，和交换目录的 `Exclusive` 双向互斥；长任务另用 `begin_task` 防迁移。
- 拖入由 `dropin.rs` 按内容识别，安装时复查暂存副本、主模组 id 和替换清单，不能信前端给的类型或路径。浏览器加 `?mockDrop` 看混合拖入。
- `src/mod-names.json` 每行一条 `{ en, slugs, zh, alias }`，中文名唯一，平台 slug 全小写，未知可留空数组；核对后追加并跑 `tests/mod-search.test.mjs`。表随 `mod-search.ts` 按需加载。

### 多语言
- 用 `vue-i18n`：`src/i18n/index.ts` 建实例、解析语言偏好；语言包是 `zh-CN.ts`（原文，也是 key 的标准）、`en.ts`、`ja.ts`，后两个用 `typeof zhCN` 约束，缺 key 时类型检查报错。
- 模板里用 `$t("ns.key", { n })`，带链接或加粗的句子用 `<i18n-t keypath="…">` 加插槽；`.ts` 里 `import { t } from "./i18n"`。放在 `computed` 或模板里取值，切语言时才会跟着变，别在模块顶层把翻译结果存进常量。
- 消息里的 `{ } @ $ |` 是语法字符；占位符名三种语言要一致。
- `Settings.language`：`auto`（默认）/ `zh-CN` / `en` / `ja`。`auto` 按系统语言：中文（含繁体）→ 中文，日语 → 日文，其余一律英文。浏览器预览加 `?lang=en` / `?lang=ja`。
- 后端错误：常见的用 `Error::coded("launch.xxx", &[("n", &n)], "中文原文")`，前端 `errText(e)` 按语言包 `err.launch.xxx` 翻译，没有这个 key 就显示中文原文。界面显示后端错误一律过 `errText`，不要直接 `String(e)`。覆盖范围见 docs/STATUS.md。
- 纯逻辑文件（如 `buttons-logic.ts`）不引 i18n，返回语言包 key，由界面翻译，方便单测。

### 确认框
- 二次确认一律 `if (!(await ask(...))) return;`（`src/utils.ts`），**不要直接用 `confirm()`**：Tauri 的对话框插件把 `window.confirm` 换成了返回 Promise 的版本，`!confirm(...)` 永远是假，用户还没点就已经执行了。浏览器预览里看不出这个问题，只在真实窗口里出现。

- 要用户输入一行字用 `askText(message, initial)`，只提示一句话用 `notice(message)`（`src/dialogs.ts`，界面是 `TextDialog`），不要用 `prompt()` / `alert()`。强制结束游戏用 `confirmKill(runId)`（`src/composables/killGame.ts`），里面带确认。

### 版本文件夹与数据安全
- **存档就在版本文件夹里**，任何会删、覆盖、改名版本文件夹的代码都要先想到存档：
  - 装加载器、导入整合包只往**自己刚新建的** `versions/<名字>` 里写，失败时也只删这个目录；`version.json` 最后才写。`create_version_dir` 只清理带 `.installing`、没有版本 JSON 且仅含已知安装残留普通文件的目录。不要用安装器自带的 id 当临时目录，那里可能是用户的旧版本。
  - `delete_version(id, permanent)` 默认进系统回收站；进不了回收站时报 `install.trash`，由界面再确认一次才彻底删除。还有版本 `inheritsFrom` 它时拒绝删除。
  - 改名、复制、删除持有 `ensure_unused` 返回的守卫，目标名也要占用。新名字不能与内部 JSON 重名，旧名字允许改走；安装原版先检查同名 JSON 和整合包配置，不能覆盖其他实例。改名后「上次启动的版本」和快捷按钮跟着改。
  - `IMPORTS` 区分构建中的新名字（`Building`）与更新、关联的旧名字（`Reserved`）；两者都禁止补全、保存设置和改动名字，只有旧名字可启动和写玩家文件，读取不限。名字按 `fold` 比较。启动准备和补全在 `installing` 下原子互斥。导入、更新立即写隔离配置，清理和交换前核对创建标记。
- **补全文件** `repair_version(id)`：任何版本都能用，校验整条 `inheritsFrom` 链的内容（不只看大小），整合包没下完的文件也一起补。装到一半的版本在目录里有未完成标记。
- **整合包没下完的文件**记在 `versions/<id>/.modpack-pending.json`（`engine/modpack/pending.rs`）：下载失败保留实例、报 `modpack.partial`，之后「继续安装」接着下；用户取消才删掉实例。
- **整合包更新**（`engine/modpack/update.rs`）：导入或关联时把作者的文件哈希和启动参数记在 `.modpack-files.json`，不能用玩家改过的内容重建基准，也不要把内部清单导出。
  - 更新、关联拒绝待续装实例，从下载前就持有 `begin_task` 和名字守卫，固定游戏目录。`modpack_update` 接收本地 `path` 或在线 `version` 二选一。无 SHA1 缓存键带包文件 SHA1，锁持有到清理结束；只用实际下载或写入时的哈希补基准，未知哈希的非模组按可能改过处理。
  - 临时实例里的 `.modpack-updating` 写着它自己的文件夹名：内容和文件夹名一致才算没换上去的半成品，版本列表不显示，下次启动时删掉；换名前要先删这个标记。查不到剩余空间（网络盘、内存盘）就跳过空间检查。清单里的重复路径在 `Modpack::files()` 里去掉，只留第一条。
  - 备齐后安装到新目录，独占旧目录再复制。`saves` 按整个世界替换新模板，和 `options.txt`、`servers.dat` 一样不做作者哈希去重。路径比较用 `fold`，落盘保留拼写；仅按新旧加载器可见的 `mods` 直接子文件匹配禁用状态和主 ID，不用别名。只有新环境才报错时才自动禁用玩家模组。
  - 导出每层过滤内部文件，候选排除共享目录里的版本、依赖和资源库。更新报告排队展示，预览和报告显示包内提示；刷新实例表单用 `mergeForm`。
  - 交换名字用 `rename_version_then` 保留原始 JSON 直到第二次改名成功；失败只清本次新建目录，成功后不再响应取消，不修改上次启动项或快捷按钮。
  - 更新把旧实例的时长段继承到 `playHistory`，新实例另起 `playId`，只在交换成功后给备份补 ID。单实例仍用 `playTimeSecs`，总时长按 `playSegments` 同 ID 取最大值再求和；复制版本清空时长和分段。
- **真实 MC 版本**：改过名、复制出来的原版从名字看不出版本，用 `base_minecraft_version`（先读 `godbbsMcVersion` 字段，再读 jar 里的 `version.json`），不要自己从 id 猜。
- **配置类 JSON** 一律用 `engine/fsutil.rs`：`write_atomic` 先写同目录短临时名 `.<UUID>.tmp` 再改名；`read_json` 读不懂时把原文件另存成 `.broken`，不会悄悄用默认值盖掉。
- **关闭窗口**：有任务在跑时后端拦下关闭、发 `close-requested`，界面问过用户后调 `close_answer`。应用内更新在下载完、安装前还会再查一次有没有任务或游戏在跑。
- 设置页和版本启动设置有未保存改动时，离开页面前用 `ask` 确认；有没有改动用 `form-normalize.ts` 按保存后的写法比。

### 启动规则
- 复制按键依次看真实 MC 版本、JSON 的 `jar`、客户端 `world_version`、目标设置，无法判断新旧就拒绝。持有目标目录 `maintain`，先备份再按字节合并。不带来源语言，目标缺 `lang` 时按 `gameLanguage` 和版本补。1.13+ 目标数据版本低于 1631 或无有效版本且含数字键码时，转换剩余键、语言转小写并写 1631，后续交给游戏升级；已有 ≥1631 的版本保留，无版本且无数字键码才补客户端 `world_version`（取不到用 1631）。旧版目标遇到新键名则转回数字并去掉 `version`，剩余键无法转换时删行，不计入复制数。
- **游戏目录按文件夹名算**，不按 JSON 里的 id（0.4.4 及以前按 id）。两者不一致时，启动前用 `old_saves` 看旧目录里有没有更新的存档：只有这个版本在用的旧目录，问过玩家后由 `old_saves_move` 搬过来（只改名、不覆盖、`saves` 最后搬）；和别的版本共用的只告诉玩家在哪里。
- **Java**：优先用主版本号正好的；没有就下载；下载失败才退而用更高版本的 Java。64 位系统上不用 32 位 Java。自己下载的运行时带完成标记，没标记的当作没装好。
- 内存见 `launch_memory_mb`：版本单独设的值原样用；没设时整合包的建议可以抬高全局值，抬高后最多占物理内存的 75%。
- 启动前用 `java_check` 检查玩家指定的 Java（自动选择的不查）：不合适就问，同意则带 `autoJava` 只在这次改用自动选择；坚持用指定的会记住，不再问。检查失败或超时照常启动。
- **natives 只解压旧格式的**（1.18 及以前）：1.19 起的 `:natives-xxx` 独立库和官方启动器一样不解压，由 LWJGL 自己解到临时目录。多解一份会让 LWJGL 改用这份刚生成的文件，被杀毒软件扫描占住时游戏直接崩。
- **登录服务器连不上**（`Error::is_transient()`：网络错误、5xx、429）时用上次的登录信息离线启动，`LaunchResult.offline = true`，日志页会提示；明确的登录失效才要求重新登录。

### 长任务与进度
- 用事件推送：`install-progress`、`game-log`、`game-exit`。前端用 `api/index.ts` 导出的 `onInstallProgress` / `onGameLog` / `onGameExit` 订阅；新事件照此加一个导出。
- 下载任务带 `jobId`，进度显示在 `ProgressFloat`。
- **游戏日志按批推送**：`game-log` 的内容是 `{ runId, lines }`，后端每 100 毫秒把攒下的行一起发（一批最多 5000 行）。不要改回一行一个事件：游戏崩溃时一秒能刷上万行，界面会被事件淹没卡死。界面每行用固定编号（`run.dropped + 下标`）当 key，滚动时只增删首尾节点。
- **游戏退出是否正常**由后端判断（`GameExit.normal`）：非手动结束时，退出码 0 只在命中 `fabric-missing-dependency`、`fabric-wrong-dependency-version`、`forge-missing-dependency`、`mod-init-failed` 之一时判为加载失败。非 0 但日志结尾有 `Stopping!`、没有崩溃报告且没有分析结论，仍算正常关闭。
- **取消**：长任务命令里写 `let job = state.cancellable(&job_id); job.run(…).await`，界面的「取消」调 `cancel_job`。
  - 取消标志是 task-local（`engine/cancel.rs`）：`Downloader::download_all` 自动停下（`.part` 留着续传），其他长步骤里调 `cancel::check()?`；`spawn_blocking` 里拿不到，先 `cancel::current()` 取出来传进去。
  - `JobGuard::run` 只把**失败**换成「已取消」，已经成功的结果原样返回（比如游戏刚好启动了）。换入、回滚错误和 `install.renameStuck` 必须保留；改名卡住时界面显示恢复位置并刷新版本列表。
  - 前端 `startJob(id, cancellable)`：后端没登记取消的任务（如导出整合包）传 `false`，不显示按钮。捕获任务失败统一走 `versions.failJob(job, e)`，只有 `err.cancelled` 算取消；返回 `report.failed` 的路径保留原取消状态。
- **外部来源的路径**（整合包条目、版本 json 里的库路径和 inheritsFrom、资源平台给的文件名）一律过 `engine/safepath.rs`：`rel` / `join` 不合格就拒绝，必须拼出路径的地方用 `join_lossy`；往新建目录里写之前用 `no_links` 确认路径上没有符号链接 / junction。

### Settings 加字段（四处都要改）
1. `src-tauri/src/config/mod.rs`：字段要带 `#[serde(default)]` 或默认值函数，这样旧的 settings.json 才能读。
2. `src/api/types.ts` 的 `Settings`。
3. `src/api/mock.ts` 的默认设置。
4. 用到它的界面。保存用 `useSettingsStore().save({...settings, ...patch})`；即时生效的开关要先本地赋值再保存，参考 `ThemeView.patch`。

### 新页面
在 `router.ts` 的 `navItems` 加一项，三种布局的导航会自动出现。`icon` 要在 `PixelIcon` 和 `ModernIcon` 里都有同名图标。

### 外观系统
- 颜色只用 CSS 变量，不写死色值（迷你预览图除外）。常用变量：
  - 表面：`--bg-box`、`--bg-box-solid`、`--bg-box-alt`、`--bg-title`、`--bg-input`
  - 文字：`--text`、`--text-muted`、`--link`
  - 强调色：`--grass`、`--grass-light`、`--grass-dark`、`--gold`、`--red`
  - 木头边框：`--wood`、`--wood-dark`、`--wood-light`；标题色：`--brown-dark`
  - 圆角：`--radius`、`--radius-sm`
- 新配色：在 `palettes.css` 加 `:root[data-palette="x"]` 和 `[data-theme="dark"]` 两套，再把名字加进三处：`appearance.ts` 的 `PALETTES`、`ThemeView.vue` 的 `palettes`、`engine/theme.rs` 的 `PALETTES`。
- 自定义配色（`palette = "custom"`）：
  - 只存四个基础色（`Settings.customPalette`）；
  - `colors.ts` 推算整套变量，包括深色版本；
  - `appearance.ts` 把结果写成 `<html>` 上的内联变量，优先级高于所有样式表；
  - 现代布局只写强调色。
- 外观细调（`Settings.tweaks`）也走内联变量：`--radius`、`--bg-box`、`--blur`、`--bg-filter`、`--bg-dim`、`--font-size`、`--font`；关掉动画时设 `data-motion="off"`。
- 主题文件 `.godtheme`：
  - 格式由 `engine/theme.rs` 定义，是 JSON，背景图用 base64 内嵌；
  - 导入时清洗所有字段，因为主题文件来自别人，不可信；
  - 新增可导出的外观字段时，要同时改 `ThemeFile`、`apply` 和清洗函数。
- 新布局：新建 `layouts/XxxShell.vue`，然后：
  - 加进 `appearance.ts` 的 `LAYOUTS`、`App.vue` 的映射、`ThemeView.vue` 的 `layouts`；
  - 改 `types.ts` 里 `Settings.layout` 的联合类型；
  - 需要的话在 `layouts.css` 加覆盖。
- 布局外壳负责四件事：
  - 背景，用 `<BackgroundLayer kind=…>`；
  - 标题栏：窗口没有系统边框，拖动区加 `data-tauri-drag-region`（只有带这个属性的元素本身能拖），右上角放 `<WindowControls>`；
  - 导航；
  - `<RouterView>`：必须包一层 `<div :key="r.path" class="page">` 再放进 `<Transition mode="out-in">`，否则多根页面会卡住不切换。
- macOS 窗口：
  - `src-tauri/tauri.macos.conf.json` 把窗口改成原生边框 + 覆盖式标题栏（`titleBarStyle: Overlay`），左上角是系统的红绿灯；Windows / Linux 仍用自绘的 `— ☐ ✕`。
  - 平台配置按 JSON 合并补丁合并，**数组会被整体替换**，所以里面要写出完整的窗口定义；`config/mod.rs` 里有测试用 Tauri 自己的解析器检查字段，并和主配置的尺寸比对。
  - 前端用 `src/platform.ts` 的 `isMac`：三个布局都用 `v-if="inTauri && !isMac"` 隐藏自绘按钮，并给红绿灯（约 x 14~66、y 12~24，中心和 36px 标题行对齐）留位置：经典横幅在 mac 上加高 16px，现代布局的图标条加宽并加高顶部，收起的木板侧栏也加宽（`layouts.css` 末尾）。新增布局时要照做。
  - 没有 Mac 时在浏览器预览地址后加 `?mockMac`，会模拟 mac 布局并画出三个假红绿灯，用来检查有没有内容被压住。
- 背景层 `z-index:-1`，所以底色只能放在 `html` 上，`body` 不能有背景。

## 5. 并行分工：怎样不打架

各领域彼此独立，可以同时开工：

| 领域 | 主要文件 | 备注 |
|---|---|---|
| 下载 / 安装 / 镜像 | `engine/download, mirror, install, meta` | 影响面大，改完跑 `cargo test` 和 `examples/install` |
| 启动 / Java | `engine/launch, java`，`commands/game.rs, java.rs` | 用 `examples/launch` 冒烟 |
| 加载器 | `engine/loader`，`commands/loaders.rs` | 用 `examples/loader` |
| 账号 / 皮肤 | `engine/auth`，`commands/accounts.rs`，`AccountView`，`AccountAvatar`，`SkinView` | 注意红线 3 |
| 资源中心 | `engine/resources`，`commands/resources.rs`，`ResourcesView`，`ResourceDialog` | |
| 整合包 | `engine/modpack`，`commands/modpack.rs`，`Modpack*Dialog` | |
| 崩溃分析 | `engine/crash`（`rules.json` + fixtures），`CrashPanel` | 新规则要配一个 fixture 测试 |
| 联机 | `engine/multiplayer`，`commands/multiplayer.rs`，`MultiplayerView` | 用 `examples/multiplayer` 冒烟；设计和限制见 docs/MULTIPLAYER.md |
| 外观 / 布局 | `layouts/`，`themes/`，`appearance.ts`，`ThemeView`，`BackgroundLayer`，图标组件 | 纯前端 |
| 首页 | `components/home/`，`composables/useLauncher.ts` | |

**★ 冲突热点**：`lib.rs`、`config/mod.rs`、`api/index.ts`、`api/types.ts`、`api/mock.ts`、`router.ts`、`main.ts`。
- 只**追加**，不要重排或格式化别人的行。
- 每次改动尽量小，提交前先 rebase 或合并最新代码。
- 两个 Agent 都要往热点文件加东西时，按领域分段追加（各自放在本领域已有条目的末尾）。

## 6. 验证清单（提交前）

```bash
npm run typecheck                      # 前端类型检查（vue-tsc），必须零错误
cd src-tauri && cargo clippy && cargo test
```
- 改了界面：
  - 用 `npm run dev` 打开 http://localhost:1420 检查，三种布局 × 深浅色都看一眼（在主题中心切换）。
  - 浏览器预览里背景的 transition 可能被节流，截图会是旧画面。可以先注入 `*{transition:none!important}`，或者直接查 DOM。
- 改了后端：在 `npm run tauri dev` 的真实窗口里跑一遍对应流程。

### 打包与发布
- `main` 上每次推送都会在三个平台上构建，产物在 Actions 里保留 14 天。推 `v*` 标签（如 `v0.1.0`）会额外创建一个 GitHub Release，类型为预发布。
- 更新说明写在 `docs/releases/<标签>.md`（如 `v0.5.0.md`），发布时会放到 Release 正文最前面。应用内更新弹窗按纯文本显示这份正文，最多 3000 字，所以不要用表格和复杂排版。
- 产品名是中文，打包时有几个坑：
  - Windows MSI 必须设 `wix.language = zh-CN`，否则 WiX 默认的 1252 代码页装不下中文；
  - Linux 的 rpm 包名不能以中文开头，所以 `tauri.linux.conf.json` 把 productName 换成英文，菜单里显示的中文名由 `linux/app.desktop` 提供；
  - Release 附件名不支持中文，workflow 会把文件名里的中文产品名换成 `GodBBSLauncher`。
- 版本号要同时改 `tauri.conf.json`、`Cargo.toml`、`package.json` 三处（`Cargo.lock` 和 `package-lock.json` 里的本项目版本也要跟着改），再打同名标签。设置页「关于」里的版本号是运行时读取的，不用改。

### 微软商店版（MSIX）
- 商店里的应用：「神权论坛启动器」，Store ID `9MWG9BBN60JB`，MSIX 类型。包标识（Name / Publisher / PublisherDisplayName）写在 `scripts/make-msix.mjs` 的 `IDENTITY`，必须和合作伙伴中心「产品标识」页一致。
- 商店版 = 后端 `--features store` + 前端 `VITE_STORE=1`（`src/edition.ts`，浏览器预览加 `?mockStore`）：
  - **只能用微软正版账号**：添加离线 / 外置账号和用它们启动都在后端拒绝（`edition::check_account_kind`）；正版身份在登录和刷新令牌时向 Minecraft 服务确认（查游戏档案）。
  - **不在应用内更新**，由商店更新（商店政策）；`check_update` / `install_update` 都直接拒绝。
  - 默认游戏目录放在 `~/GodBBSLauncher/.minecraft`：MSIX 往 AppData 写的东西会被重定向到应用私有目录，卸载时连存档一起删掉。
  - Java 运行时和 authlib-injector 也放在 `~/GodBBSLauncher/runtime`（`AppState::runtime_dir`）：重定向后的文件启动器自己读得到，但 java.exe 按真实路径找 `jli.dll` 时找不到，会弹「由于找不到 jli.dll，无法继续执行代码」。**游戏进程要用到的文件一律不要放进 AppData。**
- CI 在 Windows 上最后一步编商店版并用 `scripts/make-msix.mjs` 打成 `.msix`（产物 `godbbs-launcher-msix`）。包不签名，上传到合作伙伴中心后由微软签名，所以不进 GitHub Release。
- 商店要求版本号四段、最后一段是 0：`0.3.7` → `0.3.7.0`，脚本自动转换；同一个版本号不能重复上传。

### 应用内更新与签名密钥
- 用户同意更新后，`install_update` 命令从**对应标签的 Release** 里取 `latest.json`，下载安装包，用内置公钥校验签名，通过才安装，然后重启。不用 `releases/latest/download`，因为我们的发布是预发布，那个地址取不到。
- 更新签名密钥是 Tauri 自己的格式（minisign，`npx tauri signer generate` 生成），**不是 GPG 密钥**：
  - 私钥放在 GitHub 仓库的 Secrets：`TAURI_SIGNING_PRIVATE_KEY`（密钥文件的内容）和 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`；**绝不能进仓库、日志或聊天**；
  - 公钥写进 `src-tauri/tauri.conf.json` 的 `plugins.updater.pubkey`；这个字段为空时应用内更新自动关闭（`canInstall = false`），更新弹窗只给"前往下载"。
- 私钥丢了，已经装好的用户就没法再应用内更新，只能手动装一个带新公钥的版本，所以要备份。
- CI 里有 `TAURI_SIGNING_PRIVATE_KEY` 才会加 `src-tauri/tauri.updater.conf.json` 生成更新包和 `.sig`；fork 来的 PR 读不到 Secrets，就只打普通安装包。
- 发布时 `scripts/make-latest-json.mjs` 按文件名后缀把各平台更新包和签名拼成 `latest.json`（Windows 用 NSIS 安装包，macOS 用 `.app.tar.gz`，Linux 用 AppImage）。改了发布附件的命名规则，要同步改脚本里的 `PLATFORMS` 和对应测试。
- Linux 用 deb / rpm 装的版本不能应用内更新，失败时弹窗会提示改用"前往下载"。
- Windows 的更新流程：插件用 `/P /UPDATE /R` 启动 NSIS 安装包后**自己 `exit(0)`**（所以 `install_update` 里的 `app.restart()` 在 Windows 上执行不到），重启由安装包的 `/R` 完成。整个空窗期（卸载旧版、装新版）在慢机器上要 15~30 秒，界面里要提前告诉用户，别让人以为没起来而手动再开。排查是不是安装包拉起来的：新进程命令行末尾会多一个空格（`"…\godbbs-launcher.exe" `），手动启动没有。

### Windows 环境注意事项
- Git Bash 里可能找不到 cargo，先 `export PATH="$HOME/.cargo/bin:$PATH"`。
- 杀毒或索引会锁文件，导致 cargo 偶尔报 `os error 32` 或 `can't find crate`。重试即可，也可以用 `-j 2` 降低并发。
- 重新编译前先关掉正在运行的 `godbbs-launcher.exe`，否则 exe 被占用。
- 测试启动游戏后记得关掉自己拉起的 java 进程，别留在用户机器上。
- 写含中文的文件优先用编辑工具；Bash heredoc 里的 Python 可能把中文搞乱，用 `python -X utf8` 跑脚本文件更稳。

## 7. 当前状态（2027-01-02，v0.5.0）

已完成（详见 README 进度）：
- 原版、Java、账号、启动；
- 加载器、崩溃分析；
- 资源中心（含下载时兼容性检查）、整合包导入导出；
- 版本管理：模组更新（Modrinth / CurseForge）、存档备份恢复、服务器列表、截图浏览；
- 应用内更新（签名校验）、游戏目录迁移、按钮自定义、公告栏；
- 联机大厅、任务取消、OptiFine、复制版本、桌面快捷方式、日志分享、删除版本（回收站）、补全任意版本；
- 启动前模组体检和自动补前置、整合包更新、拖入安装、模组中文名搜索、跨版本复制按键、微软账号换皮肤；
- 微软商店版已上架（见第 6 节）。

界面：
- 无边框窗口和自绘标题栏，快捷键屏蔽，真实皮肤显示；
- 主题中心：
  - 三种布局：经典论坛（默认）、木板侧栏（可收起）、完全现代；
  - 七套配色加自定义配色编辑器，深浅色可跟随系统，自定义背景图；
  - 预设主题和外观细调：圆角、透明度、毛玻璃、背景模糊和压暗、字号、字体、动画；
  - `.godtheme` 主题导入导出，主题文件可以直接拖进窗口；
- 首页：经典布局带快速启动，侧栏和现代布局用启动器式首页；
- 游玩时长统计、记住上次启动的版本。

待办候选（见 docs/STATUS.md）：安装包代码签名、Apple 芯片上的老版本（LWJGL 2）、插件系统。

更新检测：`engine/update.rs` 读 GitHub Releases 列表（不用 `/releases/latest`，它不返回预发布），自己比较版本号；`src/update.ts` 管启动时的静默检查和"跳过此版本"。接口返回的版本号、网址都按不可信数据处理，发布页网址由仓库地址和标签自己拼。

### 游戏目录
- 默认是 `<启动器所在目录>/.minecraft`（`config::default_game_dir`），不可写的位置会退回用户数据目录；`Settings::sanitized` 会把空值和相对路径换成默认值。
- 迁移在 `engine/migrate.rs`：同盘改名，跨盘复制 + 核对，写入新设置后才删旧的。新增会写游戏目录的命令时：
  - 耗时的（下载、安装、导入、启动前准备、备份恢复）开头写 `let _task = state.begin_task()?;`：守卫活着期间迁移不会开始，迁移进行中它直接报错；
  - 一下就完成的小改动（删文件、改配置）开头调 `state.ensure_not_migrating()?` 就够了。
- NSIS / MSI 卸载和更新不会递归删除安装目录，所以游戏数据放里面是安全的。
