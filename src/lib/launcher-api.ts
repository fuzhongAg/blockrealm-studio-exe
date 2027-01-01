// 启动器前端 API 封装：字段名严格对照 CONTRACT.md（第 1/2/3 节与第 7/8 节），
// 不新增字段、不在前端推导业务结论（是否已装、版本兼容、文件路径一律来自后端）。
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';

// ---------- 与 CONTRACT 对齐的类型 ----------

export interface PickDirOut {
  dirId: string;
  pathMasked: string;
  mode: string;
}

export interface PickFileOut {
  fileId: string;
  fileName: string;
  sizeBytes: number;
  pathMasked: string;
}

// ---------- 整合包（开工四 M13–M16，见 CONTRACT §15） ----------

export interface ModpackSkippedFileOut {
  path: string;
  reason: string;
}

export interface ModpackInspectOut {
  fileName: string;
  name: string;
  versionId: string;
  summary?: string;
  formatVersion: number;
  game: string;
  minecraftVersion: string;
  loaderType: string;
  loaderVersion: string;
  unknownDependencies: string[];
  filesCount: number;
  installFilesCount: number;
  downloadBytes: number;
  overridesCount: number;
  clientOverridesCount: number;
  skippedFiles: ModpackSkippedFileOut[];
}

export interface ModpackAttemptOut {
  url: string;
  host: string;
  code: string;
  message: string;
  detail?: string;
}

export interface ModpackFailedFileOut {
  path: string;
  attempts: ModpackAttemptOut[];
}

export interface ModpackInstallResult {
  instanceId: string;
  instanceName: string;
  versionId: string;
  minecraftVersion: string;
  loaderType: string;
  loaderVersion: string;
  filesCount: number;
  installedFilesCount: number;
  skippedFiles: ModpackSkippedFileOut[];
  failedFiles: ModpackFailedFileOut[];
  overridesCount: number;
  overridesApplied: number;
  clientOverridesCount: number;
  clientOverridesApplied: number;
  skippedExisting: string[];
  overwrittenExisting: string[];
  unknownDependencies: string[];
  metadataFile: string;
}

export interface PickFilesOut {
  files: PickFileOut[];
  fileIds: string[];
  names: string[];
}

export interface ResourceSearchItem {
  projectId: string;
  provider: string;
  title: string;
  iconUrl: string;
  downloads: number;
}

export interface ResourceSearchOut {
  items: ResourceSearchItem[];
  nextCursor: string;
}

export interface ResourceVersionHashes {
  sha1?: string;
  sha512?: string;
}

export interface ResourceVersionOut {
  versionId: string;
  gameVersions: string[];
  loaders: string[];
  fileName: string;
  fileSize: number;
  hashes: ResourceVersionHashes;
}

export interface ResourceGetVersionsOut {
  versions: ResourceVersionOut[];
}

export interface ResourceItemOut {
  resourceId: string;
  type: string;
  fileName: string;
  sourceProvider: string;
  projectId: string | null;
  versionId: string | null;
  license: string;
  installedAt: number;
}

export interface ResourceListOut {
  items: ResourceItemOut[];
  total: number;
}

export interface ImportConflictOut {
  fileName: string;
  resolved: string;
  renamedTo?: string;
}

export interface ResourceImportOut {
  importedResourceIds: string[];
  conflicts: ImportConflictOut[];
}

export interface ResourceScanSkipped {
  fileName: string;
  reason: string;
}

export interface ResourceScanOut {
  registered: Array<{ resourceId: string; type: string; fileName: string; sourceProvider: string }>;
  skipped: ResourceScanSkipped[];
  partial: boolean;
}

export interface ResourceDownloadResult {
  installed: Array<{
    projectId: string;
    versionId: string;
    fileName: string;
    resourceId: string;
    isRoot: boolean;
  }>;
  alreadyInstalled: Array<{ projectId: string; versionId: string; resourceId: string }>;
  missing: Array<{ projectId: string; versionId: string; fileName: string; code: string; message: string }>;
  optional: Array<{ projectId: string; title: string }>;
  notAutoInstalled: Array<{ projectId: string; title: string }>;
  satisfied: Array<{ projectId: string; title: string }>;
}

export interface InstanceOut {
  instanceId: string;
  instanceType: string;
  name: string;
  versionId: string;
  loaderType: string;
  storageMode: string;
  dirPathMasked: string;
  createdAt: number;
}

export interface CreateInstanceParams {
  instanceType: 'client' | 'server';
  name: string;
  dirId: string;
  storageMode: 'shared' | 'isolated';
  versionId?: string;
  loaderType?: string;
  loaderVersion?: string;
}

export interface VersionEntry {
  versionId: string;
  type: 'release' | 'snapshot' | 'old_beta' | 'old_alpha';
  releaseTime: number;
  stable: boolean;
}

export interface VersionListOut {
  versions: VersionEntry[];
  source: 'mojang' | 'local_cache';
  cachedAt: number;
}

export interface VersionInfo {
  versionId: string;
  loaderType: string;
  loaderVersion: string;
}

export interface JavaRuntimeOut {
  runtimeId: string;
  major: number;
  vendor: string;
  arch: string;
  version: string;
  downloadUrl: string;
  sha256: string;
  sizeBytes: number;
  isInstalled: boolean;
  javaId?: string;
}

export interface ListJavaRuntimesOut {
  runtimes: JavaRuntimeOut[];
  source: string;
  cachedAt: number;
}

export interface OverlayEntry {
  overlayId: string;
  kind: 'optifine' | 'liteloader';
  mcVersion: string;
  version: string;
  channel: 'release' | 'preview';
  forgeVersion: string | null;
  fileName: string;
  downloadUrl: string;
  sizeBytes: number | null;
  source: 'optifine_site' | 'fastmcmirror' | 'liteloader_site' | 'builtin_static';
}

export interface ListOverlaysOut {
  overlays: OverlayEntry[];
  nextCursor: string | null;
  parseOk: boolean;
}

export interface InstallOverlayOut {
  taskId: string;
  versionId: string;
}

export interface LaunchOptions {
  memoryMB: number;
  minMemoryMB: number;
  windowWidth: number;
  windowHeight: number;
  fullscreen: boolean;
  jvmPreset: string;
  argPreset: string[];
}

export interface LaunchOut {
  pid: number;
  logStreamId: string;
}

export interface AccountStatusOut {
  mode: string;
  playerName: string;
  accountId: string;
}

export interface TaskProgress {
  taskId: string;
  phase: string;
  done: number;
  total: number;
  speed: number;
}

export interface TaskDone {
  taskId: string;
  result: Record<string, unknown>;
}

export interface TaskError {
  taskId: string;
  code: string;
  message: string;
}

export interface TaskCancelled {
  taskId: string;
  reason: string;
}

export interface ErrorInfo {
  code: string;
  message: string;
  detail?: string;
}

// ---------- 错误归一（第 2 节错误信封：{ ok:false, error:{ code, message, detail? } }） ----------

export class LauncherError extends Error {
  code: string;
  detail?: string;
  constructor(code: string, message: string, detail?: string) {
    super(message);
    this.name = 'LauncherError';
    this.code = code;
    this.detail = detail;
  }
  toInfo(): ErrorInfo {
    return { code: this.code, message: this.message, detail: this.detail };
  }
}

export function normalizeError(e: unknown): LauncherError {
  if (e instanceof LauncherError) return e;
  if (e && typeof e === 'object') {
    const anyE = e as Record<string, unknown>;
    const body = (anyE.error ?? anyE) as Record<string, unknown>;
    if (typeof body.code === 'string' || typeof body.message === 'string') {
      return new LauncherError(
        typeof body.code === 'string' ? body.code : 'UNKNOWN',
        typeof body.message === 'string' ? body.message : '操作失败',
        typeof body.detail === 'string' ? body.detail : undefined,
      );
    }
  }
  if (typeof e === 'string') return new LauncherError('UNKNOWN', e);
  return new LauncherError('UNKNOWN', '调用后端失败（请在桌面端运行本应用）');
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    throw normalizeError(e);
  }
}

// ---------- 命令（invoke 名去斜杠改下划线） ----------

export const launcherApi = {
  pickDir(title: string, purpose: string, mode: string) {
    return call<PickDirOut>('pick_dir', { title, purpose, mode });
  },
  pickFile(
    title: string,
    purpose: string,
    filters?: string[],
    allowMultiple = false,
  ) {
    return call<PickFileOut | PickFilesOut>('pick_file', {
      title,
      purpose,
      filters: filters ?? null,
      allowMultiple,
    });
  },
  resourceSearch(params: {
    keyword: string;
    type?: string;
    version?: string;
    loader?: string;
    provider?: string;
    cursor?: string;
    pageSize?: number;
  }) {
    return call<ResourceSearchOut>('resource_search', { params });
  },
  resourceGetVersions(projectId: string, provider?: string) {
    return call<ResourceGetVersionsOut>('resource_get_versions', {
      params: { projectId, provider: provider ?? null },
    });
  },
  resourceDownload(params: {
    projectId: string;
    versionId: string;
    provider?: string;
    instanceId: string;
    type: string;
  }) {
    return call<{ taskId: string }>('resource_download', { params });
  },
  resourceList(instanceId: string, type?: string) {
    return call<ResourceListOut>('resource_list', {
      params: { instanceId, type: type ?? null },
    });
  },
  resourceScan(instanceId: string) {
    return call<ResourceScanOut>('resource_scan', { params: { instanceId } });
  },
  resourceImportLocal(params: {
    fileId: string;
    instanceId: string;
    type: string;
    conflictStrategy?: string;
  }) {
    return call<ResourceImportOut>('resource_import_local', {
      params: {
        fileId: params.fileId,
        instanceId: params.instanceId,
        type: params.type,
        conflictStrategy: params.conflictStrategy ?? null,
      },
    });
  },
  resourceRemove(instanceId: string, resourceId: string, deleteFile: boolean) {
    return call<{ ok: boolean }>('resource_remove', {
      params: { instanceId, resourceId, deleteFile },
    });
  },
  curseforgeInstallLink(params: {
    url: string;
    instanceId: string;
    type: string;
  }) {
    return call<{ taskId: string }>('curseforge_install_link', { params });
  },
  modpackInspect(fileId: string) {
    return call<ModpackInspectOut>('modpack_inspect', { params: { fileId } });
  },
  modpackInstall(params: {
    fileId: string;
    targetMode: 'new' | 'existing';
    instanceId?: string;
    dirId?: string;
    storageMode?: 'shared' | 'isolated';
    instanceName?: string;
  }) {
    return call<{ taskId: string }>('modpack_install', {
      params: {
        fileId: params.fileId,
        targetMode: params.targetMode,
        instanceId: params.instanceId ?? null,
        dirId: params.dirId ?? null,
        storageMode: params.storageMode ?? null,
        instanceName: params.instanceName ?? null,
      },
    });
  },
  openExternal(url: string) {
    return call<{ ok: boolean }>('open_external', { url });
  },
  accountGetStatus() {
    return call<AccountStatusOut>('account_get_status');
  },
  accountLoginOffline(playerName: string) {
    return call<{ accountId: string }>('account_login_offline', { playerName });
  },
  accountLogout() {
    return call<{ ok: boolean }>('account_logout');
  },
  instanceList() {
    return call<InstanceOut[]>('instance_list');
  },
  instanceCreate(params: CreateInstanceParams) {
    return call<{ instanceId: string }>('instance_create', { params });
  },
  instanceDelete(instanceId: string) {
    return call<{ ok: boolean }>('instance_delete', { instanceId });
  },
  instanceSwitch(instanceId: string) {
    return call<{ ok: boolean }>('instance_switch', { instanceId });
  },
  listAvailableVersions() {
    return call<VersionListOut>('list_available_versions');
  },
  installVersion(instanceId: string, versionInfo: VersionInfo) {
    return call<{ taskId: string }>('install_version', { instanceId, versionInfo });
  },
  listOverlays(kind: string, mcVersion: string, cursor?: string, pageSize?: number) {
    return call<ListOverlaysOut>('list_overlays', {
      kind,
      mcVersion,
      cursor: cursor ?? null,
      pageSize: pageSize ?? null,
    });
  },
  installOverlay(instanceId: string, kind: string, overlayId: string) {
    return call<InstallOverlayOut>('install_overlay', { instanceId, kind, overlayId });
  },
  listJavaRuntimes() {
    return call<ListJavaRuntimesOut>('list_java_runtimes');
  },
  installJava(runtimeId: string) {
    return call<{ taskId: string }>('install_java', { runtimeId });
  },
  launchGame(instanceId: string, javaId: string, accountId: string, options: LaunchOptions) {
    return call<LaunchOut>('launch_game', { instanceId, javaId, accountId, options });
  },
  taskCancel(taskId: string, cleanCache = true) {
    return call<{ ok: boolean }>('task_cancel', { taskId, cleanCache });
  },
};

// ---------- 事件订阅（第 3 节四个 task 事件） ----------

export function onTaskProgress(cb: (p: TaskProgress) => void): Promise<UnlistenFn> {
  return listen<TaskProgress>('task:progress', (e) => cb(e.payload));
}
export function onTaskDone(cb: (p: TaskDone) => void): Promise<UnlistenFn> {
  return listen<TaskDone>('task:done', (e) => cb(e.payload));
}
export function onTaskError(cb: (p: TaskError) => void): Promise<UnlistenFn> {
  return listen<TaskError>('task:error', (e) => cb(e.payload));
}
export function onTaskCancelled(cb: (p: TaskCancelled) => void): Promise<UnlistenFn> {
  return listen<TaskCancelled>('task:cancelled', (e) => cb(e.payload));
}

// ---------- 展示辅助（仅格式化，不做业务判断） ----------

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let v = bytes;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toFixed(v >= 100 || i === 0 ? 0 : 1)} ${units[i]}`;
}

export function formatDuration(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return '—';
  const s = Math.round(seconds);
  if (s < 60) return `${s} 秒`;
  if (s < 3600) return `${Math.floor(s / 60)} 分 ${s % 60} 秒`;
  return `${Math.floor(s / 3600)} 小时 ${Math.floor((s % 3600) / 60)} 分`;
}

export function formatDate(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return '—';
  const d = new Date(ms);
  const p = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

export function formatDay(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return '—';
  const d = new Date(ms);
  const p = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
}

export const VERSION_TYPE_LABEL: Record<string, string> = {
  release: '正式版',
  snapshot: '快照版',
  old_beta: 'Beta 旧版',
  old_alpha: 'Alpha 旧版',
};

export const LOADER_LABEL: Record<string, string> = {
  vanilla: '原版',
  fabric: 'Fabric',
  forge: 'Forge',
  neoforge: 'NeoForge',
  quilt: 'Quilt',
  paper: 'Paper',
  spigot: 'Spigot',
};

export const OVERLAY_KIND_LABEL: Record<string, string> = {
  optifine: 'OptiFine',
  liteloader: 'LiteLoader',
};

export const OVERLAY_SOURCE_LABEL: Record<string, string> = {
  optifine_site: 'OptiFine 官网实时解析',
  fastmcmirror: 'FastMinecraftMirror 镜像',
  liteloader_site: 'LiteLoader 官网',
  builtin_static: '内置静态表',
};

export const PHASE_LABEL: Record<string, string> = {
  download: '下载中',
  verify: '校验中',
  extract: '解压中',
  copy: '复制中',
  install: '安装中',
  backup: '备份中',
  restore: '还原中',
  upload: '上传中',
  ai_generate: 'AI 生成中',
  ai_analyze: 'AI 分析中',
  unknown: '处理中',
};
