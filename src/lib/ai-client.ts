// AI 调度层：移植现有翻译线路与多模型思路，新增快速/综合两种真实调度。
// 浏览器端直接请求免费翻译线路会受 CORS 限制，因此统一通过 /api 代理转发。

import type { AiMode, AiSettings, ProviderConfig } from '../types';

export interface TranslationAttempt {
  engine: string;
  label: string;
  text?: string;
  error?: string;
  latencyMs: number;
  ok: boolean;
}

export interface TranslateResponse {
  original: string;
  translated: string;
  mode: AiMode;
  engine: string;
  candidates: TranslationAttempt[];
  conflict: boolean;
}

const FREE_ENGINES = [
  { id: 'google_free', label: 'Google 翻译' },
  { id: 'baidu_free', label: '百度翻译' },
  { id: 'youdao_free', label: '有道翻译' },
  { id: 'mymemory', label: 'MyMemory' },
  { id: 'libre', label: 'LibreTranslate' },
] as const;

export function listFreeEngines() {
  return [...FREE_ENGINES];
}

export async function translateText(
  text: string,
  target: 'zh-CN' | 'zh-TW',
  settings: Pick<AiSettings, 'mode' | 'extraProviders'>,
  options: { engine?: string; extraProviders?: ProviderConfig[] } = {},
): Promise<{ translated: string; engine: string }> {
  const body = {
    text,
    target,
    mode: settings.mode,
    engine: options.engine,
    extraProviders: options.extraProviders?.filter((p) => p.baseUrl && p.model).map((p) => ({
      baseUrl: p.baseUrl, model: p.model, apiKey: p.apiKey, label: p.label,
    })) ?? [],
  };
  const res = await fetch('/api/translate', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
  if (!res.ok) {
    const msg = await res.text().catch(() => '');
    throw new Error(`翻译服务请求失败 (${res.status})${msg ? `：${msg.slice(0, 200)}` : ''}`);
  }
  return (await res.json()) as { translated: string; engine: string };
}

export async function probeEngines(settings: Pick<AiSettings, 'mode' | 'extraProviders'>): Promise<{
  id: string;
  label: string;
  ok: boolean;
  latencyMs: number;
  engine: string;
  error?: string;
  preview?: string;
}[]> {
  const res = await fetch('/api/engines/probe', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ mode: settings.mode, extraProviders: settings.extraProviders ?? [] }),
  });
  if (!res.ok) throw new Error(`测速请求失败 (${res.status})`);
  const data = (await res.json()) as { results: {
    id: string; label: string; ok: boolean; latencyMs: number; engine: string; error?: string; preview?: string;
  }[] };
  return data.results;
}

export async function askModel(
  prompt: string,
  provider: ProviderConfig | { id: string; label: string; baseUrl: string; model: string; apiKey: string },
  system = '你是 Minecraft 创作助手，只输出简洁、可执行的中文建议。',
): Promise<{ text: string; provider: string }> {
  const res = await fetch('/api/ai/chat', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ prompt, system, provider }),
  });
  if (!res.ok) {
    const msg = await res.text().catch(() => '');
    throw new Error(`模型请求失败 (${res.status})${msg ? `：${msg.slice(0, 200)}` : ''}`);
  }
  return (await res.json()) as { text: string; provider: string };
}

export const FREE_ENGINE_IDS = FREE_ENGINES.map((e) => e.id);
