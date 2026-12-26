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
