// 翻译线路服务端实现：对应现有 MCModAutoChinese/translate.py 的免费 HTTP 线路，
// 统一加超时、错误分类、缓存（按引擎+目标语言+原文），综合模式增加差异比较与投票。

import { protectPlaceholders, isTranslatable } from '../src/lib/localize-core';
import { offlineTranslate } from './glossary';

export interface EngineAttempt {
  engine: string;
  label: string;
  text?: string;
  error?: string;
  latencyMs: number;
  ok: boolean;
}

interface FreeEngine {
  id: string;
  label: string;
  translate(text: string, target: 'zh-CN' | 'zh-TW', signal: AbortSignal): Promise<string>;
}

const cache = new Map<string, { text: string; engine: string; at: number }>();
const MAX_CACHE = 500;

function cacheGet(text: string, target: string, engine: string): string | undefined {
  const entry = cache.get(`${engine}|${target}|${text}`);
  if (!entry) return undefined;
  return entry.text;
}

function cacheSet(text: string, target: string, translated: string, engine: string): void {
  if (cache.size >= MAX_CACHE) {
    const oldestKey = cache.keys().next().value;
    if (oldestKey) cache.delete(oldestKey);
  }
  cache.set(`${engine}|${target}|${text}`, { text: translated, engine, at: Date.now() });
}

function friendlyError(err: unknown): string {
  const msg = err instanceof Error ? err.message : String(err);
  if (/timeout|abort/i.test(msg)) return '请求超时';
  if (/fetch failed|ENOTFOUND|ECONNREFUSED|network/i.test(msg)) return '网络不可用';
  return msg.slice(0, 120);
}

// 读取响应时按文本获取，便于识别被区域限制/风控拦截而返回空 body 或 HTML 的情况
async function readBody(res: Response): Promise<string> {
  return await res.text();
}

async function requestBody(url: string, init: RequestInit, signal: AbortSignal, timeoutMs = 12000): Promise<{ status: number; body: string }> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  const onAbort = () => controller.abort();
  signal.addEventListener('abort', onAbort);
  try {
    const res = await fetch(url, { ...init, signal: controller.signal });
    const body = await readBody(res);
    return { status: res.status, body };
  } finally {
    clearTimeout(timer);
    signal.removeEventListener('abort', onAbort);
  }
}

function parseJsonBody<T>(body: string, label: string): T {
  const trimmed = body.trim();
  if (!trimmed) throw new Error(`${label}返回空内容（可能被地区限制或风控拦截）`);
  if (trimmed.startsWith('<')) throw new Error(`${label}返回了网页而非数据`);
  try {
    return JSON.parse(trimmed) as T;
  } catch {
    throw new Error(`${label}返回的数据格式异常`);
  }
}

function toTarget(target: 'zh-CN' | 'zh-TW'): { google: string; baidu: string; libre: string; youdao: string } {
  const tw = target === 'zh-TW';
  return { google: tw ? 'zh-TW' : 'zh-CN', baidu: tw ? 'cht' : 'zh', libre: tw ? 'zt' : 'zh', youdao: tw ? 'EN2ZH_TW' : 'EN2ZH_CN' };
}

export const FREE_ENGINES: FreeEngine[] = [
  {
    id: 'google_free', label: 'Google 翻译',
    async translate(text, target, signal) {
      const params = new URLSearchParams({ client: 'gtx', sl: 'en', tl: toTarget(target).google, dt: 't', q: text });
      const res = await requestBody(`https://translate.googleapis.com/translate_a/single?${params}`, { headers: { 'User-Agent': UA } }, signal);
      if (res.status >= 400) throw new Error(`HTTP ${res.status}`);
      const data = parseJsonBody<unknown[]>(res.body, 'Google 翻译');
      const segs = (data[0] as unknown[]) || [];
      const out = segs.map((seg) => (Array.isArray(seg) ? String(seg[0] ?? '') : '')).join('');
      if (!out.trim()) throw new Error('传回空结果');
      return out;
    },
  },
  {
    id: 'baidu_free', label: '百度翻译',
    async translate(text, target, signal) {
      const body = new URLSearchParams({ from: 'en', to: toTarget(target).baidu, query: text, source: 'txt' });
      const res = await requestBody('https://fanyi.baidu.com/transapi', {
        method: 'POST', headers: { 'User-Agent': UA, Referer: 'https://fanyi.baidu.com/', 'Content-Type': 'application/x-www-form-urlencoded' },
        body,
      }, signal);
      if (res.status >= 400) throw new Error(`HTTP ${res.status}`);
      const data = parseJsonBody<{ errno?: number; errmsg?: string; data?: { dst?: string }[]; trans_result?: { dst?: string }[] }>(res.body, '百度翻译');
      if (data.errno) throw new Error(data.errmsg || `错误码 ${data.errno}`);
      const rows = data.data || data.trans_result || [];
      const out = rows.map((r) => r.dst || '').join('');
      if (!out.trim()) throw new Error('传回空结果');
      return out;
    },
  },
  {
    id: 'youdao_free', label: '有道翻译',
    async translate(text, target, signal) {
      const body = new URLSearchParams({ doctype: 'json', type: toTarget(target).youdao, i: text });
      const res = await requestBody('https://fanyi.youdao.com/translate', {
        method: 'POST', headers: { 'User-Agent': UA, Referer: 'https://fanyi.youdao.com/', 'Content-Type': 'application/x-www-form-urlencoded' },
        body,
      }, signal);
      if (res.status >= 400) throw new Error(`HTTP ${res.status}`);
      const data = parseJsonBody<{ translateResult?: { tgt?: string }[][] }>(res.body, '有道翻译');
      const out = (data.translateResult || []).flat().map((r) => r.tgt || '').join('');
      if (!out.trim()) throw new Error('传回空结果');
      return out;
    },
  },
  {
    id: 'mymemory', label: 'MyMemory',
    async translate(text, target, signal) {
      if (text.length > 450) throw new Error('单条超过 450 字符，已跳过');
      const params = new URLSearchParams({ q: text, langpair: `en|${toTarget(target).google}` });
      const res = await requestBody(`https://api.mymemory.translated.net/get?${params}`, { headers: { 'User-Agent': UA } }, signal);
      const data = res.body ? JSON.parse(res.body) as { responseStatus?: number; responseData?: { translatedText?: string } } : {};
      const translated = data.responseData?.translatedText || '';
      if (res.status === 429) throw new Error('今日免费额度已用完');
      if (res.status >= 400) throw new Error(`HTTP ${res.status}`);
      if (!translated.trim()) throw new Error('无有效结果');
      if (/MYMEMORY WARNING/i.test(translated)) throw new Error('今日免费额度已用完');
      return translated;
    },
  },
  {
    id: 'libre', label: 'LibreTranslate',
    async translate(text, target, signal) {
      const mirrors = [
        'https://libretranslate.com/translate',
        'https://translate.argosopentech.com/translate',
        'https://libretranslate.de/translate',
        'https://lt.vern.cc/translate',
        'https://translate.terraprint.co/translate',
      ];
      let lastErr: unknown;
      for (const url of mirrors) {
        try {
          const res = await requestBody(url, {
            method: 'POST', headers: { 'User-Agent': UA, 'Content-Type': 'application/json' },
            body: JSON.stringify({ q: text, source: 'en', target: toTarget(target).libre, format: 'text' }),
          }, signal, 8000);
          if (res.status >= 400) throw new Error(`HTTP ${res.status}`);
          const data = parseJsonBody<{ translatedText?: string }>(res.body, 'LibreTranslate');
          if (data.translatedText?.trim()) return data.translatedText;
          throw new Error('传回空结果');
        } catch (err) {
          lastErr = err;
        }
      }
      throw lastErr instanceof Error ? lastErr : new Error('所有镜像均不可用');
    },
  },
];

const UA = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) BlockRealm-MC-Studio/0.1';

export interface EngineCandidate { id: string; label: string; translate: FreeEngine['translate'] }

export interface ExtraProvider { baseUrl: string; model: string; apiKey?: string; label?: string }

// 第三方翻译线路不涉及用户密钥；额外模型只接受用户自己的 OpenAI 兼容端点
export async function executeEngine(engineId: string, text: string, target: 'zh-CN' | 'zh-TW', extra: ExtraProvider[]): Promise<EngineAttempt> {
  const engine = engineId.startsWith('custom_')
    ? extraEngines(extra)[Number(engineId.slice(7))]
    : FREE_ENGINES.find((e) => e.id === engineId);
  if (!engine) {
    return { engine: engineId, label: '未知线路', error: '线路不存在', latencyMs: 0, ok: false };
  }
  return runOne(engine, text, target, new AbortController().signal);
}

export function freeEngineIds(): string[] {
  return FREE_ENGINES.map((e) => e.id);
}

function extraEngines(providers: ExtraProvider[]): EngineCandidate[] {
  const valid = providers.filter((p) => p.baseUrl && p.model);
  return valid.map((p, i) => ({
      id: `custom_${i}`, label: p.label || p.model,
      async translate(text, target, signal) {
        const controller = new AbortController();
        const timer = setTimeout(() => controller.abort(), 30000);
        const onAbort = () => controller.abort();
        signal.addEventListener('abort', onAbort);
        try {
          const url = p.baseUrl.replace(/\/+$/, '') + '/chat/completions';
          const res = await fetch(url, {
            method: 'POST',
            signal: controller.signal,
            headers: {
              'Content-Type': 'application/json',
              ...(p.apiKey ? { Authorization: `Bearer ${p.apiKey}` } : {}),
            },
            body: JSON.stringify({
              model: p.model,
              temperature: 0.1,
              messages: [
                { role: 'system', content: `You are a Minecraft localization translator. Translate the user text into ${target === 'zh-TW' ? 'Traditional Chinese' : 'Simplified Chinese'}. Keep placeholders like {0}, %s and color codes untouched. Output only the translation.` },
                { role: 'user', content: text },
              ],
            }),
          });
          if (!res.ok) throw new Error(`HTTP ${res.status}`);
          const data = await res.json() as { choices?: { message?: { content?: string } }[] };
          const out = data.choices?.[0]?.message?.content?.trim();
          if (!out) throw new Error('模型返回空结果');
          return out;
        } finally {
          clearTimeout(timer);
          signal.removeEventListener('abort', onAbort);
        }
      },
  }));
}

export function getEnginePool(extra: ExtraProvider[]): EngineCandidate[] {
  return [
    ...FREE_ENGINES.map((e) => ({ id: e.id, label: e.label, translate: e.translate })),
    ...extraEngines(extra),
  ];
}

function cjkRatio(text: string): number {
  const cjk = (text.match(/[\u4e00-\u9fff]/g) || []).length;
  return text.length ? cjk / text.length : 0;
}

async function runOne(engine: EngineCandidate, text: string, target: 'zh-CN' | 'zh-TW', signal: AbortSignal): Promise<EngineAttempt> {
  const start = performance.now();
  const cached = cacheGet(text, target, engine.id);
  if (cached !== undefined) {
    return { engine: engine.id, label: engine.label, text: cached, latencyMs: 0, ok: true };
  }
  try {
    const protectedText = protectPlaceholders(text);
    const translated = await engine.translate(protectedText.masked, target, signal);
    const restored = protectedText.restore(translated.trim());
    if (!restored || restored === text) throw new Error('译文无效或占位符丢失');
    if (cjkRatio(restored) < 0.15 && !/[A-Za-z]{3,}/.test(restored)) throw new Error('译文缺少中文字符');
    cacheSet(text, target, restored, engine.id);
    return { engine: engine.id, label: engine.label, text: restored, latencyMs: Math.round(performance.now() - start), ok: true };
  } catch (err) {
    return { engine: engine.id, label: engine.label, error: friendlyError(err), latencyMs: Math.round(performance.now() - start), ok: false };
  }
}

export interface TranslateResult {
  original: string;
  translated: string;
  mode: 'fast' | 'balanced';
  engine: string;
  candidates: EngineAttempt[];
  conflict: boolean;
}

function normalizeForCompare(text: string): string {
  return text.replace(/\s+/g, '').replace(/[，。,.!?！？、；;：:]/g, '');
}

function offlineFallback(text: string, target: 'zh-CN' | 'zh-TW'): string | undefined {
  return offlineTranslate(text, target);
}

export async function translateTextSmart(
  text: string,
  target: 'zh-CN' | 'zh-TW',
  mode: 'fast' | 'balanced',
  engineIds: string[],
  extra: ExtraProvider[],
): Promise<TranslateResult> {
  const pool = getEnginePool(extra).filter((e) => engineIds.length === 0 || engineIds.includes(e.id));
  if (!pool.length) throw new Error('没有可用的翻译线路');
  if (!isTranslatable(text)) {
    return { original: text, translated: text, mode, engine: 'passthrough', candidates: [], conflict: false };
  }

  // 常见短术语先查内置离线词典，避免外部请求
  const localHit = offlineFallback(text, target);
  if (localHit) {
    return { original: text, translated: localHit, mode, engine: 'offline_glossary', candidates: [], conflict: false };
  }

  if (mode === 'fast') {
    const controller = new AbortController();
    const attempts: EngineAttempt[] = [];
    const winner = await new Promise<EngineAttempt>((resolve, reject) => {
      let pending = pool.length;
      for (const engine of pool) {
        runOne(engine, text, target, controller.signal).then((result) => {
          attempts.push(result);
          if (result.ok) {
            controller.abort();
            resolve(result);
          } else if (--pending === 0) {
            reject(new Error('所有翻译线路均失败'));
          }
        });
      }
    }).catch((err: Error) => err);
    if (!(winner instanceof Error)) {
      return { original: text, translated: winner.text!, mode, engine: winner.engine, candidates: attempts, conflict: false };
    }
    const fallback = offlineFallback(text, target);
    if (fallback) {
      return {
        original: text, translated: fallback, mode, engine: 'offline_glossary', candidates: attempts, conflict: false,
      };
    }
    throw new Error(`${winner.message}：${attempts.map((a) => `${a.label}(${a.error})`).join('；')}`);
  }

  // 综合模式：全部线路并行，全部结果返回后按票数与置信度综合
  const controller = new AbortController();
  const all = await Promise.all(pool.map((engine) => runOne(engine, text, target, controller.signal)));
  const ok = all.filter((a) => a.ok && a.text);
  if (!ok.length) {
    const fallback = offlineFallback(text, target);
    if (fallback) {
      return { original: text, translated: fallback, mode, engine: 'offline_glossary', candidates: all, conflict: false };
    }
    throw new Error(`所有翻译线路均失败：${all.map((a) => `${a.label}(${a.error})`).join('；')}`);
  }
  const groups = new Map<string, { text: string; count: number; speed: number }>();
  for (const attempt of ok) {
    const key = normalizeForCompare(attempt.text!);
    const existing = groups.get(key);
    if (existing) {
      existing.count++;
      existing.speed += attempt.latencyMs;
    } else {
      groups.set(key, { text: attempt.text!, count: 1, speed: attempt.latencyMs });
    }
  }
  const ranked = [...groups.values()].sort((a, b) => b.count - a.count || a.speed - b.speed);
  const best = ranked[0];
  const chosen = ok
    .filter((a) => normalizeForCompare(a.text!) === normalizeForCompare(best.text))
    .sort((a, b) => a.latencyMs - b.latencyMs)[0];
  return {
    original: text,
    translated: chosen.text!,
    mode,
    engine: chosen.engine,
    candidates: all,
    conflict: groups.size > 1,
  };
}

export async function probeAllEngines(mode: 'fast' | 'balanced', extra: ExtraProvider[]) {
  const pool = getEnginePool(extra);
  const target: 'zh-CN' = 'zh-CN';
  const results = await Promise.all(pool.map(async (engine) => {
    try {
      // 测速时只走在线引擎，强制绕过离线词典命中
      const res = await runOne(engine, 'Diamond Pickaxe', target, new AbortController().signal);
      return {
        id: res.engine, label: res.label, ok: res.ok, latencyMs: res.latencyMs,
        engine: res.engine, error: res.error, preview: res.text,
      };
    } catch (err) {
      return { id: engine.id, label: engine.label, ok: false, latencyMs: 0, engine: engine.id, error: friendlyError(err) };
    }
  }));
  const glossary = offlineTranslate('Diamond Pickaxe', 'zh-CN');
  return [...results, { id: 'offline_glossary', label: '内置离线词典', ok: !!glossary, latencyMs: 0, engine: 'offline_glossary', preview: glossary }];
}

// 模型对话：OpenAI 兼容 /chat/completions，仅透传用户自填配置
export async function chatWithProvider(prompt: string, system: string, provider: ExtraProvider): Promise<{ text: string; provider: string }> {
  if (!provider.baseUrl || !provider.model) throw new Error('模型配置不完整');
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 45000);
  try {
    const url = provider.baseUrl.replace(/\/+$/, '') + '/chat/completions';
    const res = await fetch(url, {
      method: 'POST',
      signal: controller.signal,
      headers: { 'Content-Type': 'application/json', ...(provider.apiKey ? { Authorization: `Bearer ${provider.apiKey}` } : {}) },
      body: JSON.stringify({
        model: provider.model, temperature: 0.4,
        messages: [{ role: 'system', content: system }, { role: 'user', content: prompt }],
      }),
    });
    if (!res.ok) throw new Error(`模型服务返回 HTTP ${res.status}`);
    const data = await res.json() as { choices?: { message?: { content?: string } }[] };
    const text = data.choices?.[0]?.message?.content?.trim();
    if (!text) throw new Error('模型返回空内容');
    return { text, provider: provider.model };
  } finally {
    clearTimeout(timer);
  }
}

export { cache as translationCache };
