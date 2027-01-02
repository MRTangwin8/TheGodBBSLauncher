# 隐私说明 / Privacy Policy

[中文](#中文) · [English](#english)

更新日期 / Last updated：2027-01-02

---

## 中文

神权论坛启动器（下称"启动器"）是一个开源的 Minecraft Java 版启动器。**开发者不运营任何服务器，不收集、不接收、不出售任何用户数据**，启动器里也没有统计、遥测或广告代码。

### 数据存在哪里

所有数据只保存在你自己的电脑上：

- **设置**：`settings.json`，在系统的应用数据目录里。
- **账号**：`accounts.json`。登录令牌经 AES-GCM 加密后保存，密钥放在系统钥匙串（Windows 凭据管理器、macOS 钥匙串、Linux Secret Service）里；钥匙串不可用时退回到配置目录里的密钥文件。
- **游戏文件**：游戏目录（默认在启动器所在目录的 `.minecraft`），包括存档、模组、截图、服务器列表。
- **实例配置、存档备份、下载缓存**：游戏目录或应用数据目录里。

卸载启动器不会删除游戏目录，你可以随时手动删除上面这些文件。

### 启动器会连接哪些服务

启动器只在你使用对应功能时，直接连接下面这些第三方服务；连接时这些服务能看到你的 IP 地址和启动器的版本号（请求头 `User-Agent: GodBBSLauncher/版本号`）。各服务如何处理数据，以它们自己的隐私政策为准。

| 用途 | 服务 | 什么时候连 |
|---|---|---|
| 下载游戏、版本列表、资源文件 | Mojang 官方服务器（`*.mojang.com`、`libraries.minecraft.net`、`resources.download.minecraft.net`）、BMCLAPI 镜像（`bmclapi2.bangbang93.com`） | 安装或启动游戏时；下载源可在设置里选择，自动模式会对两边测速 |
| 安装模组加载器 | Fabric、Quilt、Forge、NeoForge 的官方元数据和 Maven 仓库 | 安装加载器时 |
| 安装 OptiFine | BMCLAPI 镜像（`bmclapi2.bangbang93.com`），OptiFine 官网没有可供程序调用的下载接口 | 安装 OptiFine 时，不管下载源选的是哪个 |
| 分享日志 | mclo.gs（`api.mclo.gs`，公开的 Minecraft 日志分享网站） | 只在你点「分享日志」并确认后。上传前把令牌打码、把用户目录换成 `~`，其余内容原样上传，任何拿到链接的人都能看到 |
| 下载 Java | Mojang 官方 Java 运行时；官方没有的平台用 Azul（`api.azul.com`、`cdn.azul.com`） | 找不到合适的 Java、需要自动下载时 |
| 微软账号登录 | Microsoft（`login.microsoftonline.com`）、Xbox Live、Minecraft 服务（`api.minecraftservices.com`） | 添加或刷新微软账号、启动游戏、更换皮肤时 |
| 外置登录 | 你自己填写的认证服务器（如 LittleSkin），以及 `authlib-injector.yushi.moe` | 只在你添加了外置登录账号时 |
| 皮肤显示 | Mojang（`sessionserver.mojang.com`、`textures.minecraft.net`）或你的外置登录服务器 | 显示账号皮肤时 |
| 更换皮肤 | Minecraft 服务（`api.minecraftservices.com`）、Mojang（`textures.minecraft.net`） | 只在你给微软账号上传皮肤或恢复默认皮肤时。上传时会发送你选的图片和手臂样式；皮肤是公开的，其他玩家都能看到。恢复默认后会下载默认皮肤的图片用来显示 |
| 资源中心、模组和整合包 | Modrinth（`api.modrinth.com`、`cdn.modrinth.com`，连不上时改用 MCIM 镜像 `mod.mcimirror.top`）、CurseForge（填了 API Key 时用 `api.curseforge.com`，否则用 MCIM 镜像；文件从 `edge.forgecdn.net`、`mediafilez.forgecdn.net` 或镜像下载）、苦力怕论坛资源站（`hub.klpbbs.com`） | 搜索和下载资源，打开模组、资源包、光影的列表，检查更新，安装、更新模组和自动补前置，以及导入、更新、导出整合包时。为了认出本地装的是什么，会把这些资源文件的哈希值（SHA1 / CurseForge 指纹）发给这些平台；导入、关联或更新整合包时选了本地的 `.mrpack` 文件，会把它的 SHA1 发给 Modrinth。哈希值只是用来比对的指纹，文件本身不会上传 |
| 检查启动器更新、公告 | GitHub（`api.github.com`、`github.com`、`raw.githubusercontent.com`）、jsDelivr（`cdn.jsdelivr.net`） | 每次启动时各一次，可以在设置里关掉；应用内更新从本项目的 GitHub Releases 下载 |
| 崩溃分析规则更新 | 你在设置里填写的地址 | 只在你填了地址并点"立即更新"时 |
| 服务器列表 | 你添加的 Minecraft 服务器，以及系统的 DNS 服务器（查询 SRV 记录） | 打开「版本管理 → 服务器」时，查询每个服务器的延迟和在线人数 |
| 联机大厅（陶瓦联机） | 下载：GitHub（`github.com`）或 Gitee（`gitee.com`）上的陶瓦联机发行包；联机时：陶瓦联机内置的 EasyTier 公共节点，以及房间里的其他玩家 | 只在你启用联机、开房间或加入房间时。公共节点能看到你的 IP 和房间对应的网络名；P2P 直连时，房间里的其他人能看到你的公网 IP、你的角色名，以及陶瓦联机生成的设备标识。启动器只把当前账号的角色名交给陶瓦联机，不传令牌和 UUID。陶瓦联机（Terracotta）是第三方开源程序，它自己的日志写在系统临时目录的 `terracotta` 文件夹里；商店版没有这个功能 |

游戏本身启动后会连接 Mojang / Microsoft 和你进入的服务器，这部分由游戏负责，不经过启动器。

### 日志

启动器界面里显示的游戏日志会把访问令牌等敏感信息打码。Minecraft 和模组自己写到磁盘的日志不经过启动器处理，分享前请自己检查。

### 联系

有问题请在 [GitHub Issues](https://github.com/MRTangwin8/TheGodBBSLauncher/issues) 提出。

---

## English

TheGodBBSLauncher ("the launcher") is an open-source launcher for Minecraft: Java Edition. **The developer does not operate any servers and does not collect, receive or sell any user data.** The launcher contains no analytics, telemetry or advertising code.

### Where data is stored

All data stays on your own computer:

- **Settings**: `settings.json` in the system application data directory.
- **Accounts**: `accounts.json`. Login tokens are encrypted with AES-GCM; the key is kept in the system keychain (Windows Credential Manager, macOS Keychain, Linux Secret Service), falling back to a key file in the config directory if no keychain is available.
- **Game files**: the game directory (by default `.minecraft` next to the launcher), including worlds, mods, screenshots and the server list.
- **Instance settings, world backups, download caches**: in the game directory or the application data directory.

Uninstalling the launcher does not delete the game directory. You can delete any of these files at any time.

### Services the launcher connects to

The launcher connects directly to the following third-party services, only when you use the related feature. These services can see your IP address and the launcher version (`User-Agent: GodBBSLauncher/<version>`). Their own privacy policies apply.

| Purpose | Service | When |
|---|---|---|
| Game downloads, version lists, assets | Mojang (`*.mojang.com`, `libraries.minecraft.net`, `resources.download.minecraft.net`) and the BMCLAPI mirror (`bmclapi2.bangbang93.com`) | When installing or launching the game. The download source is selectable; automatic mode measures the speed of both |
| Mod loader installation | Official Fabric, Quilt, Forge and NeoForge metadata and Maven repositories | When installing a mod loader |
| OptiFine installation | The BMCLAPI mirror (`bmclapi2.bangbang93.com`); OptiFine's own site has no download API for programs | When installing OptiFine, regardless of the download source setting |
| Log sharing | mclo.gs (`api.mclo.gs`, a public Minecraft log-sharing site) | Only when you click "Share log" and confirm. Tokens are masked and your user folder is replaced with `~` before upload; everything else is uploaded as is and anyone with the link can read it |
| Java downloads | Mojang Java runtimes; Azul (`api.azul.com`, `cdn.azul.com`) for platforms Mojang does not cover | When no suitable Java is installed |
| Microsoft account login | Microsoft (`login.microsoftonline.com`), Xbox Live, Minecraft services (`api.minecraftservices.com`) | When adding or refreshing a Microsoft account, launching the game or changing your skin |
| Third-party (authlib-injector) login | The authentication server you enter (e.g. LittleSkin) and `authlib-injector.yushi.moe` | Only if you add such an account |
| Skin display | Mojang (`sessionserver.mojang.com`, `textures.minecraft.net`) or your authentication server | When showing account skins |
| Changing your skin | Minecraft services (`api.minecraftservices.com`), Mojang (`textures.minecraft.net`) | Only when you upload a skin for a Microsoft account or restore the default one. Uploading sends the image you picked and the arm style; skins are public and other players can see them. Restoring the default downloads its image so the launcher can show it |
| Resource browser, mods and modpacks | Modrinth (`api.modrinth.com`, `cdn.modrinth.com`, falling back to the MCIM mirror `mod.mcimirror.top`), CurseForge (`api.curseforge.com` with your own API key, otherwise the MCIM mirror; files come from `edge.forgecdn.net`, `mediafilez.forgecdn.net` or the mirror), KLPBBS resource hub (`hub.klpbbs.com`) | When searching for or downloading resources, opening the list of mods, resource packs or shaders, checking for updates, installing or updating mods (including automatic dependency installs), and importing, updating or exporting modpacks. To identify what is installed, hashes of those resource files (SHA1 / CurseForge fingerprints) are sent to these platforms. If you pick a local `.mrpack` file when importing, linking or updating a modpack, its SHA1 is sent to Modrinth. Hashes are only fingerprints used for matching; the files themselves are never uploaded |
| Launcher updates, announcements | GitHub (`api.github.com`, `github.com`, `raw.githubusercontent.com`), jsDelivr (`cdn.jsdelivr.net`) | Once per start each; both can be turned off in settings. In-app updates are downloaded from this project's GitHub Releases |
| Crash rule updates | The URL you enter in settings | Only if you set a URL and click "update" |
| Server list | Minecraft servers you add, and your system DNS servers (SRV lookups) | When opening the Servers tab, to show latency and player counts |
| Multiplayer (Terracotta) | Download: the Terracotta release on GitHub (`github.com`) or Gitee (`gitee.com`); while playing: the EasyTier public nodes built into Terracotta, and the other players in the room | Only when you enable multiplayer, host or join a room. Public nodes can see your IP and the room's network name; with direct P2P connections, other people in the room can see your public IP, your player name and a device ID generated by Terracotta. The launcher only passes the current account's player name to Terracotta, never tokens or the UUID. Terracotta is a third-party open-source program and writes its own logs to a `terracotta` folder in the system temp directory. Not available in the Store edition |

Once started, the game itself connects to Mojang / Microsoft and to the servers you join; that traffic does not go through the launcher.

### Logs

Game logs shown inside the launcher have access tokens and similar secrets masked. Log files written to disk by Minecraft and mods are not processed by the launcher; please review them before sharing.

### Contact

Please open an issue on [GitHub](https://github.com/MRTangwin8/TheGodBBSLauncher/issues).
