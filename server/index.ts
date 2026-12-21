// 服务端：翻译代理、引擎测速、模型对话与生成脚本接口。
// 免费线路由服务端代为请求，避免浏览器 CORS 限制；不保存任何用户 Key。

import express from 'express';
import { translateTextSmart, probeAllEngines, chatWithProvider, executeEngine, type ExtraProvider } from './engines';

const app = express();
const PORT = Number(process.env.PORT || 3001);

app.use(express.json({ limit: '8mb' }));

app.get('/api/health', (_req, res) => {
  res.json({ ok: true, name: 'blockrealm-studio', version: '0.1.0', time: Date.now() });
});

app.post('/api/translate', async (req, res) => {
  const { text, target, mode, engine, extraProviders } = req.body as {
    text?: string; target?: 'zh-CN' | 'zh-TW'; mode?: 'fast' | 'balanced';
    engine?: string; extraProviders?: ExtraProvider[];
  };
  if (typeof text !== 'string' || !text.trim()) {
    res.status(400).json({ error: '缺少待翻译文本' });
    return;
  }
  if (text.length > 4000) {
    res.status(400).json({ error: '单条文本超过 4000 字符' });
    return;
  }
  try {
    if (engine) {
      const result = await executeEngine(engine, text, target === 'zh-TW' ? 'zh-TW' : 'zh-CN', extraProviders ?? []);
      if (!result.ok || !result.text) throw new Error(result.error || '该线路暂时不可用');
      res.json({ original: text, translated: result.text, engine: result.engine });
      return;
    }
    const result = await translateTextSmart(
      text,
      target === 'zh-TW' ? 'zh-TW' : 'zh-CN',
      mode === 'balanced' ? 'balanced' : 'fast',
      [],
      extraProviders ?? [],
    );
    res.json(result);
  } catch (err) {
    res.status(502).json({ error: err instanceof Error ? err.message : '翻译失败' });
  }
});

app.post('/api/batch-translate', async (req, res) => {
  const { lines, target, mode, extraProviders } = req.body as {
    lines?: { key: string; text: string }[]; target?: 'zh-CN' | 'zh-TW'; mode?: 'fast' | 'balanced';
    extraProviders?: ExtraProvider[];
  };
  if (!Array.isArray(lines)) {
    res.status(400).json({ error: '缺少 lines' });
    return;
  }
  if (lines.length > 800) {
    res.status(400).json({ error: '一次最多 800 条语言条目' });
    return;
  }
  const limit = 4;
  const out: { key: string; source: string; target: string; engine: string; failed?: boolean }[] = new Array(lines.length);
  let cursor = 0;
  const worker = async () => {
    while (cursor < lines.length) {
      const i = cursor++;
      const line = lines[i];
      try {
        const r = await translateTextSmart(line.text, target === 'zh-TW' ? 'zh-TW' : 'zh-CN', mode === 'balanced' ? 'balanced' : 'fast', [], extraProviders ?? []);
        out[i] = { key: line.key, source: line.text, target: r.translated, engine: r.engine };
      } catch {
        out[i] = { key: line.key, source: line.text, target: line.text, engine: 'none', failed: true };
      }
    }
  };
  await Promise.all(Array.from({ length: Math.min(limit, lines.length) }, worker));
  res.json({ results: out });
});

app.post('/api/engines/probe', async (req, res) => {
  const { mode, extraProviders } = req.body as { mode?: 'fast' | 'balanced'; extraProviders?: ExtraProvider[] };
  try {
    const results = await probeAllEngines(mode === 'balanced' ? 'balanced' : 'fast', extraProviders ?? []);
    res.json({ results });
  } catch (err) {
    res.status(502).json({ error: err instanceof Error ? err.message : '测速失败' });
  }
});

app.post('/api/ai/chat', async (req, res) => {
  const { prompt, system, provider } = req.body as { prompt?: string; system?: string; provider?: ExtraProvider };
  if (!prompt || !provider) {
    res.status(400).json({ error: '缺少 prompt 或 provider' });
    return;
  }
  try {
    const result = await chatWithProvider(prompt, system || '你是 Minecraft 创作助手。', provider);
    res.json(result);
  } catch (err) {
    res.status(502).json({ error: err instanceof Error ? err.message : '模型请求失败' });
  }
});

app.use(express.static('dist'));
import { existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
const distDir = join(dirname(fileURLToPath(import.meta.url)), '..', 'dist');

app.use((req, res, next) => {
  if (req.method !== 'GET' || req.path.startsWith('/api')) {
    next();
    return;
  }
  const indexFile = join(distDir, 'index.html');
  if (!existsSync(indexFile)) {
    res.status(404).send('前端尚未构建，请先执行 npm run build');
    return;
  }
  res.sendFile(indexFile);
});

app.listen(PORT, '0.0.0.0', () => {
  console.log(`[blockrealm] API listening on http://localhost:${PORT}`);
});
