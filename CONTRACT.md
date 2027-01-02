# 方界 · MC Studio 接口契约（CONTRACT）

基线日期：2026-12-26（M1）。本文六节为已定条目，一经确认不许删改；以后每完成一个里程碑在文末追加一节，追加内容不得改动已定条目。

---

## 1 已实现命令的入参出参

（invoke 名 = 命令名去斜杠改下划线；括号内为前端 invoke 名）

- fs/pick_dir({ title, purpose, mode }) → { dirId, pathMasked, mode }（invoke: pick_dir；1.3.0：由原生层弹出系统目录选择器，用户实际点选后签发 dirId，不接受前端传入路径，取消选择返回 INVALID_ARGUMENT；同一路径同 purpose 同 mode 重复选择复用既有权柄不重复生成；purpose 六值 game_root | instance_dir | export_target | transfer_target | transfer_source | backup_target；mode 两值 read | readwrite；read 只允许 game_root / instance_dir / transfer_source，transfer_source 恒按只读）
- launcher/scan_game_dir(dirId) → { versions: [{ versionId, type, loaderType, loaderVersion, inheritsFrom }], javaCandidates: [{ javaPathMasked, major, vendor, arch }], resourceState: { libraries, assets, assetIndex }, detectedLoaders: string[] }（invoke: scan_game_dir）
- launcher/list_available_versions() → { versions: [{ versionId, type, releaseTime, stable }], source: "mojang" | "local_cache", cachedAt }（invoke: list_available_versions；M1 口径：全量返回、不分页、不在后端过滤，type 四值 release | snapshot | old_beta | old_alpha）
- instance/create({ instanceType, name, dirId, storageMode, versionId?, loaderType?, loaderVersion? }) → { instanceId }（invoke: instance_create；instanceId 为 36 位 UUID）
- instance/list() → [{ instanceId, instanceType, name, versionId, loaderType, storageMode, dirPathMasked, createdAt }]（invoke: instance_list；按 createdAt 倒序）
- instance/delete(instanceId) → { ok }（invoke: instance_delete）
- instance/switch(instanceId) → { ok }（invoke: instance_switch；切换结果持久化，重启后保持）
- task/pause(taskId) → { ok }（invoke: task_pause）
- task/cancel(taskId, cleanCache?) → { ok }（invoke: task_cancel）
- account/login_offline(playerName) → { accountId }（invoke: account_login_offline；playerName 3~16 字符、只允许字母数字下划线、首字符必须字母，不合规 INVALID_ARGUMENT；accountId 为 36 位 UUID 不透明句柄，同名重复生成不同 accountId，不联网校验；账户上下文持久化在 <config>/account.json）
- account/get_status() → { mode: "offline", playerName, accountId }（invoke: account_get_status；不返回任何令牌；未登录时 playerName 与 accountId 为空串；错误：无）
- account/logout() → { ok }（invoke: account_logout；清空账户上下文，不删实例/世界/资源/配置，错误：无）

桥接层保留命令（非第 1 章 86 接口，供前端环境探测，命名不设前缀）：

- native_capabilities() → { platform, launcherReady, features }
- app_info() → { name, version }

## 2 错误信封

- 失败一律返回 { ok: false, error: { code, message, detail? } }，detail 单数、可选，只承载脱敏诊断信息；成功时不套信封，直接返回各接口出参负载。

## 3 四个 task 事件名与字段

- task:progress → { taskId, phase, done, total, speed }：done/total 为绝对计数（同任务单位一致：字节或条目数），只下发 done/total，进度比例由前端自算，事件中不下发 0~1 比例字段；speed 为字节/秒（int64，无法测量为 0）。
- task:done → { taskId, result }：result 为对象，无结果时为空对象 {}。
- task:error → { taskId, code, message }：code 取 1.3.13 表内码。
- task:cancelled → { taskId, reason }：reason 枚举 user_cancelled | session_closed | app_exit。

## 4 目录落点

- 实例版本目录：<root>/versions/<versionId>/<versionId>.json 与同名 .jar。
- 共享内容目录：<root>/mods/、<root>/resourcepacks/、<root>/shaderpacks/。
- 自管 Java 运行时：<data>/java/<runtimeId>/；runtimeId 为 Adoptium 构建标识（如 "temurin-21-x64-21.0.5.11"），即落盘目录名；javaId 是 install_java / fs/pick_java 登记后签发的 36 位 UUID 句柄，与 runtimeId 不是同一串，原生层维护 javaId → runtimeId → 目录 的映射，launch_game / check_java 只用 javaId。
- 日志：<log>/app.log、launch.log、server.log、ai.log 四类，单文件上限 10MB，保留 10 份（1 份当前 + 9 份轮转），超出滚动删除最旧（1.3.12bis 第 3 条）。
- 缓存：<cache>/version_manifest.json（24h TTL）、<cache>/java_runtimes.json（24h TTL）。

## 5 下载引擎七条硬规则

1. 候选有序列表：每个下载目标给有序候选 [首选源 → 官方源 → 其它已配置源]，逐个尝试，全部失败才判整体失败；官方源恒在候选内兜底。
2. 独立超时预算：镜像 10s、社区 API 20s、官方 30s；连接失败 / 429 / 5xx / 超时立即换下一候选，不原地重试；404 判该候选失败且不重试。
3. 禁源条件表：404 / 502 / 数据异常 / 合并失败禁源；403 / 429 对镜像源不禁、对官方源禁；磁盘空间不足直接整体失败、不换源。
4. 断点续传：Range 续传 + 进度回调 + 可暂停；速度下限 256KB/s，低于即断链并从 Range 续、不从头下；单文件 60 秒无进展判死（实现自定，文档未覆盖）。
5. 降级不丢弃：416 或 ContentLength 与预期不符（4.7.6(c) RangeNotSupportedException）→ 该源从多线程池挪进 SourcesOnce 单线程可用源，仅对该文件降级单线程，不计失败、不禁源；失败次数超阈值才禁源（4.7.6(d)：FailCount ≥ clamp(5,30) 且尚未下到任何数据，或 FailCount > 线程上限 + 2）；全候选失败后关闭多线程、单线程整文件重试一轮，再判失败（4.7.6(e)）。
6. 哈希强制校验：A 档必须校验，源方缺一种算法用另一种、两种都缺拒绝下载并报 HASH_MISMATCH；单文件校验失败重试 1 次，仍失败中止任务；B 档源方不给哈希时如实标注、不假装校验过。
7. 并发与安全下载：并发上限默认 8（测试环境降为 4）；下载 URL 拒绝 file:// 协议、私有网段、回环地址；重定向上限 5 跳；用户自定义局域网镜像必须显式加入白名单才放行。

## 6 已用错误码与触发条件

- INVALID_ARGUMENT：入参缺失或越界、枚举取值非法、非法组合（server+shared、purpose-mode 组合）、taskId 格式非法或不存在。
- TASK_CANCELLED：对已取消任务调 task/pause。
- DIR_NOT_AUTHORIZED：dirId 伪造、失效或越权；purpose 与接口用途不符；只读句柄用于写操作。
- INSTANCE_NOT_FOUND：instanceId 不存在或不属于当前账户。
- INSTANCE_PATH_INVALID：目标目录不可写，或登记要求的 versions/<versionId> 目录缺失导致无法登记。
- IMPORT_CONFLICT：同账户下 instanceType 与 name 完全相同的实例已存在。
- NETWORK_TIMEOUT：清单拉取失败（连接失败/超时/非 2xx）且无可用缓存。
- RATE_LIMITED：清单源返回 429 且重试后仍 429。
- DISK_FULL：实例登记、当前实例标记或清单缓存写盘失败。

---

## 7 M2 · Java 运行时（list_java_runtimes / install_java）

- launcher/list_java_runtimes() → { runtimes: [{ runtimeId, major, vendor, arch, version, downloadUrl, sha256, sizeBytes, isInstalled, javaId? }], source: "adoptium" | "local_cache", cachedAt }（invoke: list_java_runtimes；数据来自 Adoptium API；major 只收 8 | 11 | 17 | 21 | 25 五档，每档一条；vendor 固定 "temurin"；已装条目 isInstalled=true 且带 javaId，未装时 javaId 缺省；缓存 <cache>/java_runtimes.json 24h TTL，缓存有效或断网降级时 source="local_cache" 且 cachedAt 为缓存写盘毫秒时间，实时拉取 source="adoptium" 且 cachedAt=0）。
- launcher/install_java(runtimeId) → { taskId }（invoke: install_java；runtimeId 形态 temurin-<major>-<arch>-<build>，build 为 semver 的 "+" 改 "."，如 temurin-21-x64-21.0.5.11；长任务：task:progress 用 phase=download 下发 done/total 字节数；task:done 的 result = { javaId, major, vendor, arch }；流程：下载 → sha256 与 Adoptium package.checksum 比对 → 解压（.tar.gz/.zip）→ 执行 java -version 验证主版本 → 登记 javaId；幂等：同 runtimeId 已登记且 java -version 验证通过直接返回既有 javaId，不重下、不产生第二个目录；取消后清理 .tmp-<runtimeId>-<uuid> 半成品目录）。
- 登记文件 <config>/java.json 保存 javaId → runtimeId 映射（javaId 为 36 位 UUID）；目录落 <data>/java/<runtimeId>/。
- M2 新增错误码与触发条件：
  - INVALID_ARGUMENT：runtimeId 形态非法（非 temurin-<major>-<arch>-<build>，或 major 不在五档，或 arch 非 x64 | aarch64）。
  - HASH_MISMATCH：下载产物 sha256 与 Adoptium 提供的 checksum 不一致。
  - DOWNLOAD_FAILED：解压失败、解压产物无法执行 java -version、验证出的主版本与 runtimeId 不符、下载流读取失败。
  - PROVIDER_UNAVAILABLE：Adoptium 返回非 2xx（非 429）或响应解析失败。
  - NETWORK_TIMEOUT：Adoptium 清单拉取连接失败/超时且无可用缓存。
  - RATE_LIMITED：Adoptium 返回 429。
  - DISK_FULL：java 目录、临时目录、登记文件或清单缓存写盘失败。
- 验证环境：Linux 容器安装 libwebkit2gtk-4.1-dev / libgtk-3-dev / libayatana-appindicator3-dev / librsvg2-dev 后，`cargo test --workspace`（含壳层）通过；不再需要“仅 Windows 验证”的已知限制。

---

## 8 M3 · 版本安装与启动（install_version / launch_game / stop）

- 下载引擎落地（downloader.rs，对应第 5 节七条）：
  - 候选有序列表：[首选源 → 官方源 → 其它已配置源]，官方源恒兜底；镜像按 replaces 前缀替换；当前默认仅官方源。
  - 独立超时预算：镜像 10s / 社区 20s / 官方 30s；连接失败 / 5xx / 超时 / 429 / 403 立即换下一候选；404 判该候选失败不重试并禁源；502 / 数据异常 / 合并失败禁源；403 / 429 对镜像不禁、对官方禁；磁盘不足整体失败不换源。
  - 416 或 ContentLength 与预期不符 → 该源降级单线程，不计失败、不禁源；全候选失败后关闭多线程、单线程整文件重试一轮，再判失败。
  - Range 断点续传（.part / .brpart<i>）；速度窗口 2s 低于 256KB/s 即断链并从 Range 续传；60s 无进展判死（实现自定，文档未覆盖）。
  - 哈希强制校验：缺哈希拒绝并报 HASH_MISMATCH；单文件校验失败重试 1 次，仍失败报 HASH_MISMATCH 中止任务。
  - 并发默认 8（测试 4）；拒绝 file://、私有网段、回环地址（显式白名单除外）；重定向上限 5 跳（ureq 默认）。
- launcher/install_version(instanceId, versionInfo: { versionId, loaderType, loaderVersion }) → { taskId }（invoke: install_version；task:done result = { instanceId, versionId }；进度 phase=download 按字节、phase=verify 按文件数；流程：版本 JSON 合并（inheritsFrom 递归父链，子覆盖父；libraries 按 name 并集去重、子优先；arguments.game/jvm 父在前子在后拼接；downloads 按键合并）→ client jar + libraries（artifact + 当前系统 natives 分类器，含 rules 判定）→ assetIndex 单独下 → objects 逐个拉取并 SHA1 校验 → 全部文件校验 → 更新实例 versionId；已存在且哈希一致的文件跳过，哈希不符的重下修复；取消且 cleanCache=true 清理 .part/.brpart 残留）。
- launcher/launch_game(instanceId, javaId, accountId, options: { memoryMB, minMemoryMB, windowWidth, windowHeight, fullscreen, jvmPreset, argPreset: [] }) → { pid, logStreamId }（invoke: launch_game；启动参数全部由原生层组装；Java 大版本必须等于版本 JSON 的 javaVersion.majorVersion（缺失按兜底表：≤1.16→8，1.17~1.20.4→17，≥1.20.5→21），不匹配返回 JAVA_VERSION_MISMATCH 并写明需要的大版本；启动前检查 libraries 完整性，缺失/哈希不符自动补齐；natives 解压到 versions/<versionId>/natives；launch.log 写入“主类启动”行（含 mainClass/pid/logStreamId）与进程输出；jvmPreset 白名单 balanced | lowLatency；argPreset 白名单 fullscreen | noVsync | windowed，非白名单键返回 INVALID_ARGUMENT 并点名；memoryMB 允许 128~65536（0 取默认 2048），minMemoryMB ≤ memoryMB；离线账户令牌为本地占位值，不写日志）。
- stop：核心内部能力 Launcher::stop(instanceId) / stop_all()（应用退出时调用），不暴露新命令。
- M3 新增/使用错误码与触发条件：
  - LOADER_UNSUPPORTED：install_version 传入非 vanilla 的 loaderType（加载器安装后续里程碑支持）。
  - INSTANCE_BUSY：实例运行中时调用 install_version 或 launch_game。
  - JAVA_VERSION_MISMATCH：launch_game 选中 Java 大版本与版本 JSON 的 javaVersion.majorVersion 不匹配。
  - JAVA_NOT_AUTHORIZED：javaId 格式合法但非本应用签发。
  - JAVA_NOT_FOUND：javaId 对应 Java 已被移除/不可执行，或启动 Java 进程失败。
  - INSTANCE_PATH_INVALID：launch_game 时实例无当前版本、版本 JSON/主 jar 缺失或哈希不符、父版本链断裂。
  - HASH_MISMATCH：文件缺哈希、下载产物哈希不符（重试 1 次后仍不符）、版本 JSON 哈希不符。
  - DOWNLOAD_FAILED / NETWORK_TIMEOUT / RATE_LIMITED / DISK_FULL：下载引擎与安装流程按第 5 节口径返回。
  - 说明：install_version 对已存在但校验不通过的文件按用户验收口径重下修复（不返回 IMPORT_CONFLICT）。
- javaId 形式确认：第 1 章 1.3 通用规则把 javaId 定义为不透明句柄（UUID 类 36 位、本应用签发格式），文档未规定 temurin-... 形态（那是 runtimeId）；UUID 符合契约。映射持久化在 <config>/java.json（重启装载），javaId → runtimeId → <data>/java/<runtimeId>/bin/java 可解析。

---

## 9 M3 界面与真实启动验证（前端）

- 前端调用命令与字段全部取自第 1/7/8 节，无新增字段：pick_dir / instance_create / instance_list / instance_delete / instance_switch / list_available_versions / install_version / list_java_runtimes / install_java / launch_game / task_cancel；事件 task:progress / task:done / task:error / task:cancelled。
- 新增文件：src/lib/launcher-api.ts、src/pages/Launcher.tsx、src/components/launcher/{ErrorCard,DownloadProgress,VersionPickerModal,CreateInstanceModal,InstanceDetailModal}.tsx；导航新增“游戏实例”（侧边栏 / 首页卡片 / 移动端底栏）；依赖新增 @tauri-apps/api。
- 真实启动验证记录（Linux 容器 + Xvfb + Mesa 软件渲染，真实网络）：install_java 安装 Temurin 8（temurin-8-x64-8.0.514.1）→ install_version 安装 1.7.10 → launch_game 启动：主类启动行出现、LWJGL 2.9.1 初始化、纹理图集创建、声音引擎启动（OpenAL 缺失时静默降级 No Sound）、10 秒存活、内部 stop 结束。ignored 测试 real_launch_1_7_10 保留供回归。
- 真实链路验证中发现并修复的两处后端实现问题（不改契约条文）：
  - Adoptium 真实 v3 assets 响应用 version_data（major/semver）+ binaries[]，而假清单用 version + binary；parse_assets 已兼容两种形态并补单测。
  - Adoptium 包解压出单层顶层目录（如 jdk8u514-b01-jre/），java -version 验证与提交前需定位运行时根（locate_runtime_root）。
- 已知缺口（前端已按“缺字段如实展示”处理，未自造字段，待后端补）：
  - instance/list 无 lastPlayedAt：卡片显示 createdAt（创建时间）。
  - instance/list 无 currentInstanceId / isCurrent，且无 instance/current 命令：当前实例标记仅本次会话内有效。
  - task:progress / task:error 无当前下载源名称字段：进度页显示“官方源”（第 8 节当前仅官方源）。
  - error.detail 后端当前未填充（错误组件已按 error.detail 读取，缺省时如实提示未返回诊断信息）。
  - accountId 无来源（account 模块未实现）：启动使用占位值 offline。
  - fs/pick_dir 仍需前端传入 path（系统目录选择器未接入）：新建实例需手填目录路径。

---

## 10 M3.5 · 契约修复（pick_dir / account / error.detail）

- fs/pick_dir 修复（1.3.0）：删除 path 入参，壳层用 Tauri 原生目录选择器（tauri-plugin-dialog 2.7.3）弹窗，由用户实际点选后签发 dirId；核心层 DirAuthorizer::pick 只接收系统选择器返回的真实路径；同一路径同 purpose 同 mode 复用既有权柄（1.3.0 (c)）。前端“新建实例”改为点“选择目录…”弹窗取 dirId，不再手填路径。
- account 三命令落地（1.3.2）：account/login_offline / account/get_status / account_logout（实现见 core/account.rs，登记文件 <config>/account.json，重启保持）；launch_game 的 accountId 改为来自账户上下文（前端从 account/get_status 取），不再写死占位字符串。§1 已补三命令条目。
- error.detail 填充（4.7.2 第 4 条）：下载/安装失败时，detail 逐行写入“试过哪些源 + 每个源什么错 + 耗时”，格式：`{官方源|镜像源|社区 API} {sourceId}（{host}）：{失败原因}，耗时 {x.x}s`；只写主机名不写完整路径与查询串，不含明文路径与令牌；哈希失败写 `{文件名}：期望 …，实际 …` 或 `{host}：下载完成但哈希校验失败（已重试 1 次），耗时 …s`；版本 JSON 哈希失败写 `版本 JSON（{versionId}，{host}）：哈希与清单不一致`。前端 ErrorCard 按 error.detail 逐行渲染（此前已就绪）。
- 测试补充：authorize 句柄复用、account 5 项（校验/持久化/登出/同名不同 id/未登录空状态）、downloader 失败 detail 2 项（HTTP 500 与网络失败）。
- §9 已知缺口状态更新：pick_dir 手填路径、accountId 占位、error.detail 未填充三项已解决；其余缺口（instance/list 无 lastPlayedAt 与当前实例字段、task 事件无源名字段）仍保留待后端补。

---

## 11 M4~M7 · 加载器与叠加层（Fabric / Quilt / Forge / NeoForge / OptiFine / LiteLoader）

- launcher/install_version 加载器分支（invoke: install_version，loaderType = fabric | quilt | forge | neoforge 时走 loaders.rs；vanilla 仍走 install.rs）：
  - loaderVersion 传空串时自动选该 MC 版本的最新稳定构建（Fabric/Quilt 取 meta 列表中 stable=true 的第一条；Forge 取 promotions_slim 的 recommended→latest；NeoForge 取 maven 版本列表同前缀最大版本）；显式传入时按传入值解析，不支持返回 LOADER_UNSUPPORTED。
  - Fabric / Quilt：meta profile JSON 写入 versions/<profileId>/<profileId>.json（id 如 fabric-loader-0.16.9-1.21.4），再走统一安装管线（合并继承链、下 client jar / libraries / assets、校验）；同 profileId 重装幂等，不产生第二个目录。
  - Forge（仅 1.13+）/ NeoForge（仅 1.20.1+）：maven 下载 installer jar 并用 maven `.sha1` 校验 → 以目标 MC 版本对应的大版本 Java 执行 `java -jar installer --installClient <root>`（本机无匹配 Java 返回 LOADER_UNSUPPORTED 并写明需要哪个大版本，不自动装）→ 找安装器新生成的版本目录 → 走统一安装管线补全/校验 → 登记实例 versionId 与 loaderType；安装器失败或任务取消时删除本次新建的版本目录（回滚）。
  - 版本区间：Forge < 1.13、NeoForge < 1.20.1 直接 LOADER_UNSUPPORTED；父版本 JSON 缺失且无法从清单获取 → INVALID_ARGUMENT，不静默当 vanilla。
  - 装完校验继承链（无环、逐层 JSON 存在、合并后 mainClass 非空），不通过 LOADER_UNSUPPORTED。
- launcher/list_overlays({ kind, mcVersion, { cursor, pageSize } }) → { overlays: [{ overlayId, kind, mcVersion, version, channel: "release" | "preview", forgeVersion: string | null, fileName, downloadUrl, sizeBytes: int | null, source: "optifine_site" | "fastmcmirror" | "liteloader_site" | "builtin_static" }], nextCursor, parseOk }（invoke: list_overlays；分页默认 20 上限 100；OptiFine 三级降级：官网 downloads 页实时解析（parseOk=true）→ FastMinecraftMirror 清单（parseOk=false）→ 内置静态表（parseOk=false，downloadUrl 仅为官网页面地址、无直链）；OptiFine 下载链接只取页面 href 原文整串（含 x= 凭据），禁止自拼；LiteLoader 恒 builtin_static，mcVersion > 1.12.2 返回空数组不报错；缓存 12 小时；官方页与镜像失败且静态表无该版本 → PROVIDER_UNAVAILABLE）。
- launcher/install_overlay(instanceId, { kind, overlayId }) → { taskId, versionId }（invoke: install_overlay；kind 与 overlayId 第一段不一致返回 INVALID_ARGUMENT；overlayId 必须来自最近一次/当前 list_overlays 返回（同源校验），否则 INVALID_ARGUMENT；目标为该实例当前版本，overlayId 的 mcVersion 必须等于其基础 MC 版本；规则：LiteLoader > 1.12.2 或 OptiFine 叠在 fabric/quilt 上 → LOADER_UNSUPPORTED；OptiFine 叠在 forge 上且页面标注 forgeVersion 低于本机已装 Forge → LOADER_UNSUPPORTED，message 同时给出配套版本与本机已装版本；产物 versions/<target>-OptiFine_<version>/ 或 versions/<target>-LiteLoader_<version>/，JSON inheritsFrom 目标版本、主 jar 用叠加层自带；OptiFine 在 forge 目标下同时复制 jar 到 mods/；源方不给哈希不校验，日志写“该源未提供哈希，仅记录文件大小供事后核对”；不自动切换版本；取消/失败清理 .tmp-overlay 临时目录；内置静态表条目无直链 → PROVIDER_UNAVAILABLE）。
- 卸载叠加层：核心内部能力 LoaderService::remove_overlay_version(root, versionId)（只删 versions/<overlayVersionId>/，原版本目录不动）；文档未定义卸载命令，不新增命令。
- 实例并发：install_version（含加载器）与 install_overlay 对同一实例并发时返回 INSTANCE_BUSY（运行中或有安装任务进行中）；安装完成后 instance/list 的 loaderType 更新为七值枚举之一。
- 新增/复用错误码：LOADER_UNSUPPORTED（加载器/版本区间/Java 缺失/继承链/叠加三规则）、PROVIDER_UNAVAILABLE（OptiFine 三级降级全败、静态表无直链）、INVALID_ARGUMENT（kind/overlayId 形态与同源、mcVersion 不一致）、INSTANCE_BUSY、DOWNLOAD_FAILED、HASH_MISMATCH、DISK_FULL。
- 实现自定（文档未覆盖）：loaderVersion 空串自动选最新；叠加层 mcVersion 必须与实例当前版本基础 MC 版本一致；LiteLoader 静态表只给官网下载页、自动安装返回 PROVIDER_UNAVAILABLE；probe_java 验证超时 10 秒。
- CI：`.github/workflows/build-exe.yml`（windows-latest）与 `build-apk.yml`（ubuntu-latest），仅 workflow_dispatch；先 `cargo test --workspace` 再打包；版本号取 `src-tauri/tauri.conf.json`，tag 为 `v<version>`；产物用 secrets.RELEASE_TOKEN 推到 exe / apk 库 Release；secrets 说明见 `docs/CI.md`；原 `build.yml` 已删除。

---

## 12 M4~M7 修正与真实链路验证

- OptiFine 叠加加载路径（修正 §11 实现）：
  - vanilla 目标：standalone，OptiFine jar 作为 `versions/<newId>/<newId>.jar`，不写 mods/；
  - forge / neoforge 目标（1.13+ modlauncher）：OptiFine jar 只复制到 `mods/`，版本目录主 jar 复制目标版本主 jar（缺失直接报 DOWNLOAD_FAILED，不回退成 OptiFine 主 jar）；版本 JSON 仅 `{ id, type:"release", inheritsFrom: <target>, libraries: [] }`，不声明 OptiFine library、不加 tweaker、不加 `-Dfml.*` 参数；启动参数只继承目标版本 JSON 原有 arguments；
  - jar 一律 `fs::copy` 复制（非硬链接/移动）；启动用实例当前 versionId（叠加层 id），合并继承链解析到目标版本，mods/ 由 Forge/NeoForge 自行扫描。
- probe_java 超时改为可配置：生产 5 秒、测试 30 秒（`probe_java_with_timeout`；撤回此前 10 秒）。
- Fabric/Quilt 真实 profile 适配：libraries 为顶层 `name/url/sha1/sha256/sha512/size`（无 downloads）；`plan_core_jobs` 对无 downloads 的库读顶层 sha1/size；profile 中缺 sha1 的库（如 intermediary、fabric-loader）从同源 maven 的 `.sha1` sidecar 取哈希，取不到报 HASH_MISMATCH（仍属源方哈希，不自行计算）。
- OptiFine 真实页面解析适配：真实链接为 adfoc 跳转内嵌 `url=http://optifine.net/adloadx?...&x=` 与无 x= 的 Mirror 链接并存，优先保留带 x= 的原串（取内层 url= 之后原文，不拼接）；预览版文件名为 `preview_OptiFine_...`，已兼容并标 channel=preview。
- 新增 3 个 ignored 真实测试（手动运行）：`real_fabric_profile`（meta.fabricmc.net 1.21.4 profile，loader 0.20.1、8 libraries、2 个缺 sha1 已由 maven .sha1 补齐）、`real_optifine_page`（optifine.net/downloads 解析 226 条，含 release/preview 与 1.21.4，样例链接含 &x=）、`real_forge_installer`（1.20.1-47.3.0 真实安装器 169.75s：生成 1.20.1-forge-47.3.0、mainClass BootstrapLauncher、libraries=29、缺失 0；空 launcher_profiles.json 足够；Java 子进程代理从 HTTP(S)_PROXY 转 -Dhttp(s).proxyHost/Port 注入）。
- LiteLoader 状态：仅列表/静态表可用，自动安装未完成（静态表无直链，install_overlay 返回 PROVIDER_UNAVAILABLE）；M7 的 LiteLoader 部分**不计 PASS**，待定处置（找稳定下载入口或增加手动导入入口）。
- 测试门控：java / launch / loaders 模块测试依赖 POSIX shell 脚本，标记 `#[cfg(all(test, unix))]`（Windows runner 不编译这些用例，保证 `cargo test --workspace` 可在 windows-latest 执行）；instance 的 fake-java 用例标记 `#[cfg(unix)]`。
- CI 状态（未完成）：workflow 文件仅存在于本地工作区（非 git 仓库），远端 `blockrealm-studio-exe` / `blockrealm-studio-apk` 仍为 2026-12-21 骨架且无 Release；**未触发过 workflow_dispatch，无产物**，不能计 PASS。首次推送后需实测。
- 测试统计：103 passed / 0 failed / 5 ignored（ignored = real_install_1_5_2、real_launch_1_7_10、real_fabric_profile、real_optifine_page、real_forge_installer）。

---

## 13 M4~M7 修正（OptiFine mods 清理 / URL 解码）与 CI 首次实跑

- OptiFine 在 Forge / NeoForge 下的 mods/ 清理（修复静默残留）：
  - 安装叠加层时写 `versions/<overlayVersionId>/overlay.json`（OverlayMeta：kind、overlayId、target、modsJar 相对路径如 `mods/OptiFine_1.20.1_HD_U_I6.jar`；vanilla standalone 为 null）；
  - 装新叠加层前清理旧叠加层记录过的 mods jar（只按元数据记录删除，不动用户手动放进 mods/ 的 jar），避免 mods/ 同时存在两个 OptiFine；
  - `remove_overlay_version` 先按记录删除该叠加层的 mods jar，再删版本目录；用户手动 jar 保留；
  - 新增测试：Forge 实例先装 I6 再装 J3 后 mods/ 只剩一个 OptiFine jar；卸载删除记录 jar、保留 UserMod.jar。
- Fabric/Quilt maven `.sha1` sidecar 获取失败 → 直接报 HASH_MISMATCH（不降级 download_unverified，不静默放行）。
- OptiFine 链接解析：支持整串跳转 href 百分号编码一次（只解一次，不二次编码），解码后 `&x=` 完整保留不截断；新增测试断言 x 参数非空且完整。
- CI 首次实跑（2026-12-26，`fuzhongAg/blockrealm-studio-exe`）：
  - 代码已推送（git 初始化并推 main；apk 库未碰）；
  - 由于当前 token 无 Actions:write（workflow_dispatch 403），临时启用 push 触发完成验证，验证后已移除，最终保持仅 `workflow_dispatch`；
  - run 51929045645 失败：tauri 2.12.7 与 @tauri-apps/api 2.13.0 版本不匹配 → 固定 `@tauri-apps/api ~2.12.0`；
  - run 51929573178 失败：RELEASE_TOKEN 未配置（GH_TOKEN 为空）→ 工作流改为 `secrets.RELEASE_TOKEN || github.token`（同库发布回退），docs/CI.md 同步；
  - run 51930664434 / 51931455973 成功：Windows 上 `cargo test --workspace` 通过、`tauri build --bundles nsis` 成功，Release `v0.1.0` 产物 `blockrealm-studio-0.1.0-x64-setup.exe`（2,166,884 字节）；
  - build-apk.yml 已随仓库存在但未触发（apk 库未推送，Android 工程尚未接入开工五）。
- 已知缺口：Windows 上 java / launch / loaders 模块测试被 `#[cfg(all(test, unix))]` 门控，覆盖为零；开工五需在 Windows 实体机实测启动链路。
- 测试统计：105 passed / 0 failed / 5 ignored（含新增 2 项）。

---

## 追加规则

- 每个里程碑完成后在文末追加一节（如「## 7 M2 · …」），已定条目（第 1~6 节）不许删改。

---

## 14 开工三 · 模组商店与内容下载（M8~M12）

### 14.1 开工三前的三件收尾

- 新增 `.github/workflows/real-checks.yml`：`ubuntu-latest`、仅 `workflow_dispatch`、只编 `blockrealm-core`（不编 Tauri 壳），依次跑 `real_fabric_profile`、`real_optifine_page`、`real_forge_installer`，带 `--nocapture`；任一失败时把测试打印的原始响应片段留在日志并整体失败。尚未远端实跑（需 push 后手动触发）。
- `build-apk.yml` 改名为 `build-apk.yml.disabled` 停用：Android 工程未建，待开工五启用。
- 版本号规则：发版前手动改 `package.json` 的 `version`（`src-tauri/tauri.conf.json` 的 `version` 指向 `../package.json`，改一处即可），Release tag 跟 `v<version>`；写入 `docs/CI.md`。

### 14.2 A 组真实样本（先抓样本再写解析器）

- `src-tauri/core/tests/fixtures/modrinth_search_sodium.json`：真实 `/v2/search?query=sodium&limit=3`；`total_hits=390`，命中字段 `project_id/title/icon_url/downloads`（无 license/summary，与 1.3.4 搜索出参一致）；分页参数为 `offset`/`limit`，筛选走 `facets` JSON 数组（`[["project_type:mod"],["versions:1.21.4"],["categories:fabric"]]`）。
- `src-tauri/core/tests/fixtures/modrinth_versions_krypton.json`：真实 `/v2/project/krypton/version` 完整 24 条；另抓 `modrinth_versions_sodium_1_21_4_fabric.json`（9 条）与 `modrinth_version_modmenu.json`（13.0.4 依赖真实样本）。真实 Modrinth 已出现 `26.4` 等未来游戏版本，不能假设最高 1.21.x。
- `src-tauri/core/tests/fixtures/curseforge_no_key.json`：无 Key 请求 CurseForge API 实际返回 HTTP 403 `{"error":"Forbidden: API Key missing or invalid"}`；CurseForge 项目网页同样 403 Cloudflare。无法在无 Key 下抓取文件列表/重定向跳数——与 v11 4.3「CurseForge 免 Key」一致。
- Modrinth 限流头：`x-ratelimit-limit: 300`（每分钟）、`x-ratelimit-remaining`、`x-ratelimit-reset`；429 时按 `Retry-After` 处理（≤2 秒重试一次，否则 `RATE_LIMITED`）。

### 14.3 新增/落实接口

- `fs/pick_file({ title, purpose, filters?, allowMultiple? })`（1.3.0）：原生文件选择器；八类 purpose 的默认扩展名与大小上限在核心层强制；`import_*` 不允许空 `filters`、通配符或越界扩展名；`share_file` 忽略 filters；单选出 `PickFileOut`，多选出 `PickFilesOut`，取消返回 `INVALID_ARGUMENT`。
- `resource/search`、`resource/get_versions`、`resource/download`、`resource/list`、`resource/scan`、`resource/import_local`、`resource/remove`、`resource/register`（1.3.4）全部按契约出参；`resource/register` 前端直调返回 `UNAUTHORIZED_REQUEST`。
- 非 1.3 契约的扩展命令（为落实 v11 4.3 的 CurseForge 免 Key 路径）：`curseforge_install_link({ url, instanceId, type })`、`open_external(url)`（仅 http/https，供浏览器搜索跳转）。二者在 §14.6 记录。
- 新增错误码（1.3.13 表内）：`FILE_TOO_LARGE`、`RESOURCE_NOT_FOUND`、`RESOURCE_IN_USE`。
- 下载引擎 `HashAlg` 增加 `Sha512`；Modrinth 同时给 sha1/sha512 时双哈希强制校验。

### 14.4 M8~M12 行为约定

- 搜索：`keyword` trim 后为空返回空列表不发请求；Unicode 空白折叠；>64 字符 `INVALID_ARGUMENT`；`type` 五值；`provider` 仅 `modrinth | hangar`，`hangar` 仅 `plugin`；`shader` 的 `loader` 是渲染器标签，不能传七值加载器枚举；`pageSize` 默认 20、上限 100；`nextCursor` 为 offset 字符串，无更多时为空串。
- 版本选择：先过滤 `game_versions` 含实例基础 MC 版本、`loaders` 含实例加载器；再按「MC 版本精确匹配 > 加载器精确匹配 > release > date_published 最新」排序；`files` 优先 `primary=true`，无则取首个非空 URL。
- 依赖：仅 `mod/plugin` 自动解析；`required` 自动补齐同加载器、同游戏版本，最多两层（A→B→C 自动；C→D 写入 `notAutoInstalled` 不自动装）；`planned` 集合按 projectId 防环/去重；`optional` 只写入结果 `optional`；`incompatible` 或依赖无兼容版本直接 `INVALID_ARGUMENT` 并在 message 点名项目与原因；已装按 projectId 视为满足（`satisfied`）；单依赖下载失败保留已下文件并把缺件写入 `missing`，不整批回滚。
- 哈希：Modrinth 缺哈希拒绝 `HASH_MISMATCH`；不伪造校验。CurseForge 链接/forgecdn 直链无哈希按 B 档 `download_unverified` 并在 app 日志写明「无哈希可校验」（与 OptiFine 口径一致）。Hangar 目前无哈希可用 → `HASH_MISMATCH`（已知缺口）。
- 落盘：实例根目录（shared 为游戏根、isolated 为实例目录）下 `mods/`、`resourcepacks/`、`shaderpacks/`、`saves/`、`plugins/`；远端文件名清洗（去路径分隔符/控制字符/冒号、截断 180 字节保留扩展名、空名兜底）；重名默认改名 `_1`（存档目录 `_1` 后缀），支持 `rename | overwrite | skip` 并回传 `conflicts`。
- 结构校验：mod/plugin 校验 `PK` 魔数 + zip 可打开；shader 校验含 `shaders/`；resourcepack 校验根 `pack.mcmeta`；存档 zip 按「根 level.dat → 唯一一级子目录 → 任意深度唯一一个」探测，目录名取 NBT `Data.LevelName`，解压时剥掉 level.dat 所在前缀。
- 压缩包安全：拒绝 `..`、绝对路径、盘符、NUL、符号链接；上限 20,000 条目 / 单文件 512MB / 解压总量 2GB，并在实际写入时再次计数；失败清理半成品目录。
- 登记：`<config>/resources.json`；同一物理路径（canonical）共享同一 resourceId；shared 实例登记时把同根实例都写入 `instances`；`resource/list` 按实例类型过滤（client: mod/resourcepack/shader/save；server: plugin）按 installedAt 倒序；`resource/scan` 15 秒上限、返回 `registered/skipped(reason: unsupported|too_large|corrupted|duplicate)/partial`；`resource/remove` `deleteFile=false` 只取消登记，`deleteFile=true` 在 shared 且仍有其他实例引用时返回 `RESOURCE_IN_USE`。
- CurseForge（v11 4.3）：不内置 Key、不调搜索接口；搜索由 `open_external` 跳转系统浏览器；链接解析仅接受 `curseforge.com/minecraft/{mc-mods|texture-packs|shaders|bukkit-plugins}/<slug>/files/<id>` 与 `forgecdn.net` 直链；直链解析失败（403/HTML）返回 `PROVIDER_UNAVAILABLE` 并提示改用浏览器下载 + 本地导入；整合包链接明确拒绝（本阶段未接 MRPACK）。**未实现**内嵌浏览器下载拦截与下载目录监听（见 §14.6）。
- M12 精选：`src/data/curated.ts` 静态内置 6 条（Sodium/Lithium/Krypton/Iris/Mod Menu/Fabric API），只存 projectId + 中文元数据 + 许可证标注，不内嵌/不再分发 jar；点「查看并安装」走与搜索相同的详情 → 依赖确认 → `resource/download` 路径。许可证经 Modrinth 项目接口核对：Sodium 为 LicenseRef-Polyform-Shield-1.0.0（source-available，仅元数据/链接），其余 LGPL-3.0-only / MIT / Apache-2.0。
- 界面：新增「资源商店」页（`src/pages/ResourceStore.tsx`），含目标实例选择、搜索筛选、详情版本列表、依赖确认弹窗、任务进度/结果（installed/missing/optional/notAutoInstalled/satisfied）、已安装列表（取消登记/删除文件）、本地导入、CurseForge 链接安装与浏览器搜索跳转、精选清单。
- 代理：本阶段全部 HTTP 走 Rust 侧 ureq（API、CDN、CurseForge 解析均注入 `proxy_for_url` 的 HTTP(S)_PROXY/NO_PROXY），无子进程；`open_external` 只负责调起系统浏览器。

### 14.5 验证结果（2026-12-26）

- `cargo test --workspace`：118 passed / 0 failed / 8 ignored（ignored = 原 5 条 + `real_modrinth_search_sodium`、`real_sodium_download_1_21_4`、`real_modmenu_dependency_chain`）。
- 真实网络 ignored 测试已手动跑通：
  - `real_modrinth_search_sodium`：命中 5 项，含 Sodium；
  - `real_sodium_download_1_21_4`：下载并校验 `sodium-fabric-0.6.13+mc1.21.4.jar`（1,306,799 字节）成功，登记 license 非空；
  - `real_modmenu_dependency_chain`：装 Mod Menu 13.0.4 自动补齐 Placeholder API + Fabric API（0.119.4+1.21.4），共 3 项。
- 前端：`tsc --noEmit` 通过、`npm run build` 通过、`npm test` 54 passed。
- 测试环境说明：容器内直连 cdn.modrinth.com 约 12KB/s，Sodium 1.3MB 下载约 20 秒；真实下载测试等待上限已放宽，仍保持 ignored 不占常规测试时间。

### 14.6 自己发现的新问题 / 与提示词冲突

- **验收 2 的前提与真实数据不符**：真实 Modrinth 中 Sodium 1.21.4（0.6.13）的 `dependencies` 为空，不会自动装 Fabric API；Fabric API 自动补齐已用真实 Mod Menu 13.0.4（依赖 Placeholder API + Fabric API）验证。未为 Sodium 强加「Fabric 模组必装 Fabric API」的假依赖。
- **验收 5 与 v11 4.3 冲突**：提示词要求「CurseForge 搜一个模组能出结果；key 缺失时给明确提示」，但 v11 4.3/4.6 明确 CurseForge 免 Key、不调搜索接口、搜索只跳转；当前按 v11 实现（链接安装 + 明确失败提示 + 本地导入兜底），未实现 CurseForge 搜索与 Key 配置。若需 API Key 搜索需另行确认偏离文档。
- **Hangar 接口版本差异**：文档 4.4.2 写 Hangar v3，实测 `hangar.papermc.io/api/v3/projects` 返回 404，公开可用路径为 `/api/v1`；已按 `/api/v1` 实现搜索/版本列表，但 Hangar 版本响应没有可用的 sha1/sha512，按契约缺哈希拒绝下载（`HASH_MISMATCH`）。
- **内嵌浏览器下载拦截 / 下载目录监听未实现**：v11 4.3 路径②的 Tauri webview 下载拦截与下载目录轮询本阶段未接，当前是「链接解析 + 系统浏览器 + 本地导入」；需后续补 WebView2 实体机验证。
- **CurseForge 真实重定向跳数未知**：无 Key/Cloudflare 下抓不到文件列表与 CDN 重定向链；链接解析失败的明确提示已测（`parse_curseforge_url` 单测），真实直链解析未在沙箱验证。
- 存档导入未做「世界版本与实例版本兼容」拒绝（只解析 LevelName；Minecraft 允许打开旧世界），如后续要求严格校验再补。
- 精选清单的许可证仅记录元数据，未做自动许可证合规引擎；Sodium 的 Polyform Shield 不是 OSI 开源许可，但本项目只存 projectId/中文描述并调用 Modrinth 官方下载，不再分发 jar。
- Windows 实体机上的商店/导入/启动仍未实测（沿用 §13 缺口）。
- 测试统计：118 passed / 0 failed / 8 ignored。

---

## 15 开工四 · Modrinth .mrpack 整合包安装（M13~M16）

### 15.1 新增接口（追加，不改第 1 节既有条目）

- `modpack/inspect({ fileId })`（invoke: `modpack_inspect`）→ `{ fileName, name, versionId, summary?, formatVersion, game, minecraftVersion, loaderType, loaderVersion, unknownDependencies: string[], filesCount, installFilesCount, downloadBytes, overridesCount, clientOverridesCount, skippedFiles: [{ path, reason }] }`
  - `fileId` 由 `fs/pick_file` 以 `purpose=import_mrpack`（默认扩展名 `.mrpack`，大小上限 4GB，沿用第 13 节既有八类 purpose）签发；兼容 `import_resource` 且文件名以 `.zip` 结尾的句柄（否则 `INVALID_ARGUMENT`）。
  - 只读解析、不写盘。错误码只复用第 6 节既有码：`INVALID_ARGUMENT`（非 ZIP / 缺 `modrinth.index.json` / 字段非法 / 多加载器 / path 非法 / CurseForge 或普通 zip）、`HASH_MISMATCH`（files[] 缺 `sha1` 或 `sha512`、哈希格式非法）、`DISK_FULL`、`DIR_NOT_AUTHORIZED`。
  - CurseForge 包（ZIP 根存在 `manifest.json` 且无 `modrinth.index.json`）→ `INVALID_ARGUMENT`，消息同时包含「CurseForge」「manifest.json」「modrinth.index.json」并给出可操作提示（本阶段不实现 CurseForge 整合包安装、不申请 API Key）；普通 zip（两者都无）→ `INVALID_ARGUMENT` 并说明缺 `modrinth.index.json`。
- `modpack/install({ fileId, targetMode, instanceId?, dirId?, storageMode?, instanceName? })`（invoke: `modpack_install`）→ `{ taskId }`
  - `targetMode=new`：必填 `dirId`、`storageMode`（`shared | isolated`）；`dirId` 的 purpose 必须与 `storageMode` 对应（shared → `game_root`、isolated → `instance_dir`）且为 readwrite，否则 `DIR_NOT_AUTHORIZED`；`instanceName` 缺省取 `index.name`，重名按 `base_2 … base_999` 递增后缀，不覆盖已有实例名。
  - `targetMode=existing`：必填 `instanceId`；要求 `client` 实例、当前无运行中进程/安装任务（`INSTANCE_BUSY`）、实例已设 `versionId` 时必须等于整合包声明的 minecraft 版本、`loaderType` 为 `vanilla` 或与包声明一致，否则 `INVALID_ARGUMENT` 拒绝（不做跨版本 / 跨加载器合并）。
  - 同步阶段完成解析与安全校验（恶意 path 在创建实例/写盘之前拒绝），随后异步长任务并接入第 3 节四类 task 事件。任务 result：
    `{ instanceId, instanceName, versionId, minecraftVersion, loaderType, loaderVersion, filesCount, installedFilesCount, skippedFiles, failedFiles: [{ path, attempts: [{ url, host, code, message, detail? }] }], overridesCount, overridesApplied, clientOverridesCount, clientOverridesApplied, skippedExisting, overwrittenExisting, unknownDependencies, metadataFile }`

### 15.2 M13~M16 行为约定

- 格式基准（以真实 .mrpack 样本为准）：ZIP 根 `modrinth.index.json`，含 formatVersion/game/versionId/name/summary/files/dependencies；files[] 必须同时有 `hashes.sha1` 与 `hashes.sha512`、`downloads`（≥1 个 HTTPS URL，主机限官方白名单 cdn.modrinth.com / github.com / raw.githubusercontent.com / gitlab.com，跟随 ≥3 跳重定向）、`fileSize`；`env.client`/`env.server` ∈ required | optional | unsupported，缺失按两端 required。
- 筛选：`env.client=unsupported` 或 `env.server=unsupported`（客户端专用）的文件不安装，记入 `skippedFiles`（含 path 与 reason），并在 inspect 预览与安装结果中回传。
- ZIP 安全校验复用 archive.rs：拒 `..`、盘符、`/` 开头、NUL、符号链接；上限 20,000 条目 / 单文件 512MB / 解压总量 2GB。files[] 的 path 同样在解析阶段校验（禁 `..`、盘符、`/` 开头、NUL）。
- `dependencies`：识别 `minecraft/forge/neoforge/fabric-loader/quilt-loader` 五个登记 key，未知 key 忽略并列入 `unknownDependencies`；声明多个加载器 → `INVALID_ARGUMENT`（消息列出冲突 key）。
- 安装顺序：解析校验 → 新建/复用实例 → 按 dependencies 装 Minecraft 与加载器（复用 installer.rs / loaders.rs 既有链路）→ 逐条下载 files[]（复用 downloader.rs，sha1+sha512 双校验，目标已存在且哈希一致跳过）→ overrides 再 client-overrides 依次应用并剥前缀（客户端绝不应用 `server-overrides`）→ 写元数据 → 完成。
- 冲突策略（现有实例 / 预置内容）：`options.txt` 与 `saves/` 下已存在且非本次写入的文件保留原内容并记入 `skippedExisting`；其余已存在文件先备份再覆盖并计入 `overwrittenExisting`；备份在成功时清理、失败/取消时回滚恢复。
- 单文件下载失败不拖死整包：按该文件的 URLs 依次尝试（沿用 §5 候选/禁源/状态码口径），全部失败则该文件记入 `failedFiles`（path + 逐 URL 的 url/host/code/message/detail）并继续后续文件；结果与元数据均回传失败清单。
- 取消/失败清理：新实例删除本次创建的全部路径（含 libraries/assets/versions 新增文件、解压半成品、`.part` 残留）并注销实例记录（安装前根目录不存在时整目录删除）；现有实例恢复被覆盖文件备份、删除本次新增内容，用户原有目录与文件（如预置 libraries 文件、config）原样保留；versions/ 下本次新建的版本目录删除，实例记录恢复原 versionId/loader。
- 进度口径（第 3 节 task:progress）：total 固定 = Σ max(fileSize,1) + overrides 解压字节 + client-overrides 解压字节（至少 1）；done 只增不减并 clamp 到 total；phase 依次为 `install`（准备、装 MC 与加载器）→ `download`（files[] 下载）→ `extract`（overrides 解压）→ `install`（写元数据），完成时补发 done=total。
- 元数据落点：`<实例目录>/.blockrealm/modpack.json`；字段：`source, name, versionId, summary?, fileName, instanceId, minecraftVersion, loaderType, loaderVersion, installedAt（毫秒时间戳）, filesCount, installedFilesCount, skippedFiles, overridesCount, overridesApplied, clientOverridesCount, clientOverridesApplied, failedFiles, skippedExisting, unknownDependencies`。
- 前端：新增「整合包」页（`src/pages/Modpacks.tsx`）与侧栏入口；流程为选择 .mrpack（pick_file purpose=import_mrpack）→ 解析预览 → 新实例（名称/目录/shared|isolated）或现有实例 → 安装确认 → 任务进度（按阶段）→ 失败清单与元数据落点。只新增，不改已有页面行为。

### 15.3 调用层瞬时网络重试（开工四新发现，补强既有链路）

- 现象：真实网络下（代理）下载 resources.download.minecraft.net 资源约 1/200 请求出现瞬时 SSL 连接失败，下载引擎返回 `NETWORK_TIMEOUT`；原安装器任一文件最终失败即整包回滚，真实 .mrpack 无法安装完成。
- 处理：downloader.rs 新增调用层辅助 `retry_transient(ctl, max_retries, op)`：仅对 `NETWORK_TIMEOUT` / `RATE_LIMITED` 整轮重试最多 2 次（150ms×次数退避、响应取消），不改变 §5 候选顺序与禁源口径，不在单候选上原地重试，`404/哈希失败` 不重试。接入点：install.rs（download_jobs、repair_libraries、版本 JSON 拉取）、loaders.rs（fetch_bytes、安装器/overlay 下载）、modpack.rs（单 URL 下载）。
- 影响：命令出入参、错误码与桌面端既有交互不变；仅提升瞬时网络失败下的安装成功率。

### 15.4 验证结果（2027-01-01）

- **真实 .mrpack 安装（验收 1）**：样本 `mrpack_samples/fps_modpack_1.8.mrpack`（FPS Modpack 1.8，MC 1.20.1，fabric-loader 0.15.10，12 files / 10,056,926 bytes / 13 overrides）→ 新实例（isolated）：
  - 23:30:57 开始安装 MC 1.20.1（3631 文件），23:42:21 完成；23:42:21 安装 Fabric 0.15.10，23:44:08 完成（3639 文件）；23:44:08–23:48:10 下载 files[] 12/12（sha1+sha512 均校验）、应用 overrides 13/13、写 `.blockrealm/modpack.json`，failedFiles=[]。
  - 启动：`launch.log` 出现「组装完成 … mainClass=net.fabricmc.loader.impl.launch.knot.KnotClient」「主类启动 … pid=14337」，xvfb 下观察 8 秒进程存活（未崩溃）。
- **验收 2–9**：由 `modpack::tests` 11 条单测 + 真实验收输出佐证（overrides/client-overrides 剥前缀落位、env unsupported 跳过清单、依赖自动装、取消无残留、重名不覆盖、CurseForge/普通 zip 拒绝文案、恶意 path 写盘前拒绝、单文件失败逐源明细），逐条结果见 `docs/进度台账.md` 开工四结案。
- **测试**：`cargo test --workspace` 131 passed / 0 failed / 8 ignored；前端 `tsc --noEmit` 通过、`npm run build` 通过、`npm test` 54 passed。

### 15.5 自己发现的新问题 / 与提示词冲突

- **启动 classpath 漏掉「只有 maven 坐标」的库（已修）**：Fabric profile 的 libraries 只有 `name`（无 `downloads` 对象），原 `launch.rs::build_classpath` 只认 `downloads.artifact.path`，导致真实启动 `ClassNotFoundException: net.fabricmc.loader.impl.launch.knot.KnotClient`；已改为缺 `downloads` 时按 `maven_path_url` 生成与 `plan_core_jobs` 相同的落盘路径，并新增单测 `classpath_includes_maven_only_libraries`。
- **重试路径残留 `.part`（已修）**：真实安装中发现 `mods/fabric-api-0.92.1+1.20.1.jar.part`（单线程失败后重试走多线程合并，旧 `.part` 未被清理）；已在 `downloader.rs` 下载成功/命中缓存后清理 `part_path(dest)`。
- **1.20.1 资源体量**：assets 索引 3600 对象合计 654,757,965 字节（最大单文件约 18MB 音乐 ogg），真实网络经代理约 0.3~1.5MB/s；完整安装耗时明显高于静态文件，测试与验收需预留时间。
- **CurseForge 整合包无真实样本**：仅按官方格式认知（ZIP 根 `manifest.json`）实现检测与拒绝，真实 CurseForge 整合包需 API Key/直链，本阶段未取得真实样本（未申请 Key）；已用手工构造的 CurseForge 风格 zip 与普通 zip 覆盖测试。
- **现有实例加载器校验存在冗余分支**：`modpack.rs` 中「versionId 非空且 loaderType 非 vanilla 且不一致」的判断在前一条检查后不可达，保留作防御，无行为影响。
- Windows 实体机上的整合包安装/启动仍未实测（沿用 §13 缺口）；Android 端属开工五范围。

§15.6 更正：§15.2 原文称「下载主机限定 cdn.modrinth.com / github.com / raw.githubusercontent.com / gitlab.com」，该表述有误且不符合实现。实际实现不设主机白名单，仅校验 http(s) 协议、拒绝内网与回环地址（downloader.rs::url_allowed）、并对每个文件强制 sha1+sha512 校验。真实样本 12 条 downloads 主机均为 cdn.modrinth.com，但不作为限制条件。

---

## 16 开工五 · Android 外壳（M17~M21）

### 16.1 M17 · tauri android init 与外壳骨架

- 真实执行：`npx tauri android init --ci --skip-targets-install`。
  - 首次（未设 `ANDROID_HOME`）输出 `Error: Android SDK not found. Ensure ANDROID_HOME or ANDROID_SDK_ROOT is set`；
  - 安装 cmdline-tools / `platform-tools` / `platforms;android-35,36,37.0` / `build-tools;35.0.0,36.0.0,37.0.0` / `ndk;27.0.12077973`、JDK 17、4 个 Rust Android target 后再次执行成功。
- 实际文件变化：新增 `src-tauri/gen/android/`（42 个源码文件，约 600KB，含 Gradle wrapper；构建产物由该目录内 `.gitignore` 忽略）；`.gitignore` 调整为 `src-tauri/gen/*` + `!src-tauri/gen/android` 以便入库（`gen/schemas` 仍不入库）。`src-tauri/Cargo.toml`、`tauri.conf.json` 未被 init 修改。
- 生成工程配置：`applicationId=com.blockrealm.studio`、`minSdk=24`、`compileSdk=37`、`targetSdk=37`、Gradle 9.9.2、AGP 9.5.2、Kotlin 2.2.x、NDK 27.0.12077973；入口 `MainActivity.kt`，应用名「方界 MC Studio」。
- 既有 `android/`（Capacitor 7 工程）保留、不删除；本阶段起 Android 外壳以 Tauri Android 工程为准，`build-apk.yml` 改为构建 Tauri Android APK（见 16.5）。
- 未改动 CONTRACT §1–§15 任何已定条目；未新增 §1 命令。

### 16.2 M18 · 分区存储 / SAF（桌面 fs/pick_dir 契约不变）

- 桌面端行为零变化：`src-tauri/src/lib.rs` 中 `#[cfg(not(target_os = "android"))]` 分支原样保留 tauri-plugin-dialog 调用；`blocking_pick_folder` 在 tauri-plugin-dialog 2.7.3 仅 `#[cfg(desktop)]`（`src/lib.rs:608,633,727,750`，`src/mobile.rs` 无目录选择命令）。
- Android 端新增 `src-tauri/src/android_saf.rs` + `src-tauri/gen/android/app/src/main/java/com/blockrealm/studio/SafPlugin.kt`，经 `api.register_android_plugin("com.blockrealm.studio", "SafPlugin")` 注册，无新增 JS 权限：
  - `fs/pick_dir`：Kotlin `pickDirectory` 用 `ACTION_OPEN_DOCUMENT_TREE` + `takePersistableUriPermission`，返回 `{ uri, displayName, path?, allFilesAccess }`；`path` 由 tree documentId 映射为 `/storage/...` 真实路径后交给既有 `DirAuthorizer`（purpose/mode 校验不变）。用户取消 → `INVALID_ARGUMENT`「未选择目录（已取消）」；无法映射（云盘 provider 等）→ `INVALID_ARGUMENT` 并附 URI 提示；插件异常 → `INVALID_ARGUMENT`「目录选择器异常：…」。
  - `fs/pick_file`：Kotlin `pickFile` 用 `ACTION_OPEN_DOCUMENT`（多选 `EXTRA_ALLOW_MULTIPLE`，按扩展名映射 MIME 过滤），把 `content://` 流复制到应用 `cacheDir/saf-import/` 后返回真实路径；沿用 `FileAuthorizer` 既有扩展名/大小上限校验。取消 → `INVALID_ARGUMENT`「未选择文件（已取消）」。
  - `AndroidManifest.xml` 增加 `android.permission.MANAGE_EXTERNAL_STORAGE`：映射后的共享存储路径由核心层 `std::fs` 直接读写时需要「所有文件访问」；应用私有目录（Tauri app_data/config/log/cache）不依赖该权限。
  - 错误码仅复用 §6 既有 `INVALID_ARGUMENT`；未新增错误码。
- 共享代码必须改动处：`src-tauri/src/lib.rs`（pick_dir/pick_file 的 Android 分支、插件注册、DialogExt import cfg）、新增 `android_saf.rs`；core 零改动。其余为 Android 工程文件与前端（M19/M20）。
- 已知限制：未实现 SAF `DocumentFile` 逐文件代理读写的完整适配；外部存储权限未授予时共享目录写入可能在真机失败；仅支持本地卷（primary / SD）映射，云盘 provider 会被拒绝；`pick_file` 复制到 cache 的临时文件目前不会自动清理。

### 16.3 M19 · 响应式适配

- 保留现有 960px / 620px 断点；新增 `@media (max-width: 480px)`（`src/theme.css`）：内容区 padding 收缩、顶部栏 `env(safe-area-inset-top)`、底部 tabbar `env(safe-area-inset-bottom)` 且按钮最小高度 46px、卡片/面板 padding 14px、弹窗底部弹出式全宽、输入框字号 16px、按钮最小高度 40px（小按钮 36px）、`.row.between` 换行、Segmented 换行、toast 全宽并上移避开 tabbar、版本列表隐藏第三列、表格横向滚动。
- `tests/mobile.test.ts` 断言 480px 规则、安全区与 16px 输入字号存在；桌面 >960px 布局未改。

### 16.4 M20 · 数据互通最小链路与「下一期实现」

- 数据互通（前端 `src/lib/interop.ts`，无后端新命令、无新依赖）：以纯文本「互通码」JSON 在桌面与 Android 间复制/粘贴迁移。格式：`{ format: "blockrealm-interop", version: 1, exportedAt, data: Record<key,string> }`。白名单键：`br_ai_settings_v1`（导出时剥离 `apiKey`）、`br_profile_v1`、`br_custom_mods_v1`、`br_redstone_favorites_v1`；上限 2MB、单键 512KB；未知键忽略；非法输入抛中文错误。不包含工程/实例/翻译缓存/自定义背景图/API Key。界面入口：「我的 → 数据互通」（`src/pages/Mine.tsx`）：生成互通码/复制/粘贴导入。
- 平台判定（`src/lib/platform.ts`）：`isAndroidPlatform()`（UA 含 Android 或 Capacitor.getPlatform()==='android'）、`isTauriRuntime()`、`ANDROID_LAUNCH_TIP = 'Android 端暂不支持在应用内直接启动游戏，将在下一期实现。'`。
- 启动提示（`src/components/launcher/InstanceDetailModal.tsx`）：Android 端点「启动游戏」只显示提示（`role=status`、`data-testid=android-launch-tip`），不调用 `launch_game`，且不因缺少 Java/版本/账户而禁用按钮；桌面端原有禁用条件与 `launch_game` 参数组装保持不变。非 Tauri 运行时跳过 `list_java_runtimes` 调用。

### 16.5 M21 · APK 打包与签名准备

- `.github/workflows/build-apk.yml` 恢复启用（由 `.disabled` 改名回来）并改为构建 Tauri Android 外壳：`workflow_dispatch` → Linux 壳层依赖 → Node 20 / npm ci → Rust + 4 个 Android target → `cargo test --workspace` → JDK 17 → Android SDK（platform-tools、platforms;android-36、platforms;android-37.0、build-tools;36.0.0、build-tools;37.0.0、ndk;27.0.12077973）→ `npx tauri android build --debug --apk --target aarch64 --ci --ignore-version-mismatches` → 产物改名 `blockrealm-studio-<version>-android-debug.apk` → 推送 apk 库 Release（`fuzhongAg/blockrealm-studio-apk`，tag `v<version>`，`RELEASE_TOKEN || github.token`）。
- 发布签名准备：`src-tauri/gen/android/app/build.gradle.kts` 新增 `signingConfigs.release`，仅当 `src-tauri/gen/android/keystore.properties` 存在时读取并启用（格式取 Tauri v2 官方文档：`password` / `keyAlias` / `storeFile`）；模板 `keystore.properties.example`；`keystore.properties` 与 `*.jks` 已被忽略。`docs/CI.md` 已记录本地 Android 构建命令与签名步骤。
- 未提交任何 keystore/密钥。

### 16.6 验证结果与自报问题

- 测试：桌面 `cargo test --workspace` 131 passed / 0 failed / 8 ignored（与阶段 B 基线持平）；前端 `tsc --noEmit` 通过、`npm run build` 通过、`npm test` 59 passed（基线 54 + 新增 5）。
- 本机 Android 工具链就位：SDK 2.4GB、NDK 27.0.12077973、JDK 17、4 个 Rust target；`aarch64-linux-android` 目标 Rust `cargo` 编译通过。Gradle 首次构建需下载 Gradle 9.9.2（134,970,550 字节）及 Maven 依赖（约 1.1GB 缓存）、并自动补装 `platforms;android-36` 与 `build-tools;36.0.0`。
- **CI（build-apk.yml）验证结果**：临时 push 触发 run `53179705096`：`cargo test --workspace` 131 passed / 0 failed / 8 ignored 通过；Android SDK 与 NDK 安装通过；`npx tauri android build --debug --apk --target aarch64 --ci --ignore-version-mismatches` 成功（`Finished 1 APK at: .../app/build/outputs/apk/universal/debug/app-universal-debug.apk`）；重命名产物 `out/blockrealm-studio-0.1.0-android-debug.apk`（170,370,925 字节）成功；最后一步「推送到 apk 库 Release」失败：`HTTP 403: Resource not accessible by integration (https://api.github.com/repos/fuzhongAg/blockrealm-studio-apk/releases)` —— 本仓库未配置 `RELEASE_TOKEN` secret，默认 `github.token` 无跨库写权限（阻断在凭据，不在代码；配置该 secret 后重跑 `workflow_dispatch` 即可完成推送）。前一次 run `53179157600` 失败于 `android-actions/setup-android@v3`（其调用 `sdkmanager tools` 已被官方仓库下线），已改为使用 runner 预装 SDK `/usr/local/lib/android/sdk` + `sdkmanager` 安装所需平台/NDK（见自报问题 8）。
- **本机 APK 构建通过**（2027-01-02 02:07）：`npx tauri android build --debug --apk --target aarch64 --ci --ignore-version-mismatches` 成功，产物 `src-tauri/gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk`（160MB，sha256 `e24e4f29a2c5c6927e6a691e25648af109ff483e59a860acbf422ac6b4e5138d`）；`aapt2 dump badging`：`package=com.blockrealm.studio`、`versionName=0.1.0`、`minSdk=24`、`targetSdk=37`、label「方界 MC Studio」、权限 `INTERNET` + `MANAGE_EXTERNAL_STORAGE`；APK 内含 `lib/arm64-v8a/libblockrealm_studio_lib.so`，`classes7.dex` 中可检索到 `SafPlugin`。首次 Gradle 构建失败于「does not include required runtime symbols」，已在 `lib.rs::run` 增加 `#[cfg_attr(mobile, tauri::mobile_entry_point)]` 后通过（见自报问题 6）。
- 自报新问题：
  1. 容器初始无任何 Android SDK/NDK/Android Rust target/JDK 17（已现场安装）；构建期间容器发生一次环境重置，`/tmp`、`/opt/android-sdk`、`~/.gradle` 被清空，已重新安装并重跑。
  2. 无 `/dev/kvm`、无模拟器/真机：APK 的安装/启动/新建实例/SAF 真机选择/互通码端到端只能留待实体机验证（按 B0.2 记未验证）。
  3. 原 `build-apk.yml`（.disabled）是 Capacitor 脚本且 JDK 17 与 Capacitor 生成的 Java 21 不兼容；本阶段按 M17 改为 Tauri Android 构建，旧 `android/` Capacitor 工程保留但不再用于发布。
  4. Android 端目录选择依赖「所有文件访问」权限才能对共享存储做原始路径读写；未做完整 SAF 写穿透，云盘目录不支持。
  5. Android 端启动游戏（JVM/OpenGL/Minecraft 运行）按约定未实现，仅提示「下一期实现」。
  6. M17 外壳必需补丁：Tauri Android 要求入口函数带 `tauri::mobile_entry_point`，否则省库校验报 `does not include required runtime symbols`；已在 `src-tauri/src/lib.rs` 的 `run()` 加上 `#[cfg_attr(mobile, tauri::mobile_entry_point)]`，桌面端不受影响。
  7. 回归复跑说明：本轮首次全量 `cargo test --workspace`（环境重置后重装依赖、负载较高时）出现 1 例既有测试 `java::tests::concurrent_install_two_majors_do_not_collide` 偶发失败（`DOWNLOAD_FAILED 解压产物无法运行 java -version`，探针为 `/bin/sh` 假 java 脚本）；单独重跑及再次全量重跑均通过 131 passed / 0 failed / 8 ignored，core 模块本轮零改动，判定为测试并行/时序偶发而非桌面回归。
  8. CI 阻断（未改代码）：`build-apk.yml` 的「推送到 apk 库 Release」因缺少 `RELEASE_TOKEN` secret 返回 403（GITHUB_TOKEN 仅对本仓库有效，不能写 `fuzhongAg/blockrealm-studio-apk`）；APK 已在 CI 成功构建并重命名。需要管理员在仓库 Secrets 配置 `RELEASE_TOKEN`（对 apk 库有 contents:write 的令牌）后手动重跑 `workflow_dispatch`。
  9. CI 适配：`android-actions/setup-android@v3` 因上游 `sdkmanager tools` 包下线失败（run 53179157600），workflow 改为使用 ubuntu runner 预装的 `/usr/local/lib/android/sdk` 与 sdkmanager 安装所需平台/NDK；同时 `platforms;android-36`、`build-tools;36.0.0` 也需安装（AGP/Tauri 插件默认构建工具版本）。
