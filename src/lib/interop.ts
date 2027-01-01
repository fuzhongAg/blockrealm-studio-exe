// 桌面 ⇄ 安卓「数据互通」最小链路（M20）：
// 以纯文本「互通码」（JSON）在两端之间复制/粘贴迁移本地设置与资料。
// 不依赖 SAF/文件系统/原生插件，桌面端与 Android WebView 均可用；不导出 API Key。

export const INTEROP_FORMAT = 'blockrealm-interop';
export const INTEROP_VERSION = 1;
export const INTEROP_MAX_CHARS = 2 * 1024 * 1024;

/** 允许互通的 localStorage 键（其余键不迁移，避免把缓存/无关数据带过去）。 */
export const INTEROP_KEYS = [
  'br_ai_settings_v1',
  'br_profile_v1',
  'br_custom_mods_v1',
  'br_redstone_favorites_v1',
] as const;

type StorageLike = Pick<Storage, 'getItem' | 'setItem'>;

export interface InteropBundle {
  format: typeof INTEROP_FORMAT;
  version: number;
  exportedAt: number;
  data: Record<string, string>;
}

function stripSecrets(key: string, raw: string): string {
  if (key !== 'br_ai_settings_v1') return raw;
  try {
    const obj = JSON.parse(raw) as Record<string, unknown>;
    if (obj && typeof obj === 'object') {
      delete obj.apiKey;
      return JSON.stringify(obj);
    }
  } catch {
    /* 原样保留 */
  }
  return raw;
}

export function buildInteropBundle(storage: StorageLike = localStorage, now = Date.now()): InteropBundle {
  const data: Record<string, string> = {};
  for (const key of INTEROP_KEYS) {
    const raw = storage.getItem(key);
    if (raw === null) continue;
    data[key] = stripSecrets(key, raw);
  }
  return { format: INTEROP_FORMAT, version: INTEROP_VERSION, exportedAt: now, data };
}

export function exportInteropBundle(storage: StorageLike = localStorage): string {
  return JSON.stringify(buildInteropBundle(storage));
}

export function parseInteropBundle(text: string): InteropBundle {
  const trimmed = text.trim();
  if (!trimmed) throw new Error('互通码为空，请先粘贴或生成互通码');
  if (trimmed.length > INTEROP_MAX_CHARS) throw new Error('互通码过大（超过 2MB），请只复制本应用生成的互通码');
  let parsed: unknown;
  try {
    parsed = JSON.parse(trimmed);
  } catch {
    throw new Error('互通码不是有效的 JSON，请确认完整复制');
  }
  if (!parsed || typeof parsed !== 'object') throw new Error('互通码格式不正确');
  const obj = parsed as Record<string, unknown>;
  if (obj.format !== INTEROP_FORMAT) throw new Error('不是方界 MC Studio 的互通码（format 不匹配）');
  if (obj.version !== INTEROP_VERSION) throw new Error(`互通码版本不支持：${String(obj.version)}（当前仅支持 v${INTEROP_VERSION}）`);
  if (!obj.data || typeof obj.data !== 'object' || Array.isArray(obj.data)) throw new Error('互通码缺少 data 字段');
  const data: Record<string, string> = {};
  for (const [k, v] of Object.entries(obj.data as Record<string, unknown>)) {
    if (!(INTEROP_KEYS as readonly string[]).includes(k)) continue;
    if (typeof v !== 'string') throw new Error(`互通码字段 ${k} 必须是字符串`);
    if (v.length > 512 * 1024) throw new Error(`互通码字段 ${k} 过大`);
    data[k] = v;
  }
  if (Object.keys(data).length === 0) throw new Error('互通码中没有可导入的数据');
  return {
    format: INTEROP_FORMAT,
    version: INTEROP_VERSION,
    exportedAt: typeof obj.exportedAt === 'number' ? obj.exportedAt : 0,
    data,
  };
}

export function importInteropBundle(text: string, storage: StorageLike = localStorage): { keys: string[] } {
  const bundle = parseInteropBundle(text);
  const keys = Object.keys(bundle.data);
  for (const key of keys) {
    storage.setItem(key, bundle.data[key]);
  }
  return { keys };
}
