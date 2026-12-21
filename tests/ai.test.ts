import { describe, it, expect } from 'vitest';
import { translateTextSmart, executeEngine, probeAllEngines } from '../server/engines';

describe('AI 调度：快速/综合模式与离线词典', () => {
  it('内置词典命中时返回 offline_glossary 且不请求外网', async () => {
    const res = await translateTextSmart('Diamond Pickaxe', 'zh-CN', 'fast', [], []);
    expect(res.translated).toBe('钻石镐');
    expect(res.engine).toBe('offline_glossary');
    expect(res.candidates).toHaveLength(0);
  });

  it('繁体目标语言词典转换为繁体', async () => {
    const res = await translateTextSmart('Diamond Sword', 'zh-TW', 'balanced', [], []);
    expect(res.translated).toBe('鑽石劍');
  });

  it('不可翻译文本直接原样返回', async () => {
    const res = await translateTextSmart('12345', 'zh-CN', 'fast', [], []);
    expect(res.engine).toBe('passthrough');
    expect(res.translated).toBe('12345');
  });

  it('指定引擎不存在时返回明确错误', async () => {
    const r = await executeEngine('not_exists', 'Hello world', 'zh-CN', []);
    expect(r.ok).toBe(false);
    expect(r.error).toBe('线路不存在');
  });

  it('长句会走在线线路并保留占位符', async () => {
    try {
      const res = await translateTextSmart('Hello %s, welcome to the realm', 'zh-CN', 'fast', ['baidu_free', 'mymemory'], []);
      expect(res.translated.length).toBeGreaterThan(0);
      expect(res.translated).toContain('%s');
    } catch (err) {
      // 第三方免费线路在测试环境可能全部限流，失败仅记为跳过而不是功能缺陷
      expect(String(err)).toMatch(/所有翻译线路均失败/);
    }
  }, 30000);

  it('全部线路不可用时给出聚合错误', async () => {
    await expect(translateTextSmart('Some sentence that cannot be translated', 'zh-CN', 'fast', ['not_exists'], []))
      .rejects.toThrow();
  }, 10000);

  it('测速结果包含离线词典条目', async () => {
    const results = await probeAllEngines('fast', []);
    const entry = results.find((r) => r.id === 'offline_glossary');
    expect(entry?.ok).toBe(true);
    expect(entry?.preview).toBe('钻石镐');
  }, 60000);
});
