import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import {
  INTEROP_KEYS,
  buildInteropBundle,
  exportInteropBundle,
  importInteropBundle,
  parseInteropBundle,
} from '../src/lib/interop';
import { ANDROID_LAUNCH_TIP, detectPlatform, isTauriRuntime } from '../src/lib/platform';

function fakeStorage(initial: Record<string, string> = {}) {
  const map = new Map(Object.entries(initial));
  return {
    map,
    getItem(k: string) { return map.has(k) ? map.get(k)! : null; },
    setItem(k: string, v: string) { map.set(k, v); },
  };
}

describe('M20 数据互通（互通码）', () => {
  it('导出只包含白名单键，且剥离 AI 设置里的 API Key', () => {
    const storage = fakeStorage({
      br_ai_settings_v1: JSON.stringify({ provider: 'deepseek', model: 'chat', apiKey: 'sk-secret' }),
      br_profile_v1: JSON.stringify({ name: '建筑师', bio: '', avatar: '' }),
      br_custom_mods_v1: '[]',
      br_theme_bg_v2: 'data:image/webp;base64,xxx',
      unrelated_key: 'should-not-export',
    });
    const bundle = buildInteropBundle(storage);
    expect(Object.keys(bundle.data).sort()).toEqual([...INTEROP_KEYS].sort().filter((k) => k !== 'br_redstone_favorites_v1').sort());
    expect(bundle.data.br_ai_settings_v1).not.toContain('sk-secret');
    expect(bundle.data.br_ai_settings_v1).toContain('deepseek');
    expect(bundle.data.br_theme_bg_v2).toBeUndefined();
    expect(bundle.data.unrelated_key).toBeUndefined();
  });

  it('导出 → 解析 → 导入可完整往返且忽略未知键', () => {
    const src = fakeStorage({
      br_ai_settings_v1: JSON.stringify({ provider: 'p', apiKey: 'k' }),
      br_profile_v1: JSON.stringify({ name: 'A' }),
    });
    const text = exportInteropBundle(src);
    const parsed = parseInteropBundle(text);
    expect(parsed.data.br_profile_v1).toContain('"A"');
    const dst = fakeStorage();
    const result = importInteropBundle(text, dst);
    expect(result.keys.sort()).toEqual(['br_ai_settings_v1', 'br_profile_v1']);
    expect(JSON.parse(dst.getItem('br_profile_v1')!).name).toBe('A');
    expect(JSON.parse(dst.getItem('br_ai_settings_v1')!).apiKey).toBeUndefined();
  });

  it('非法互通码给出可操作的中文错误', () => {
    expect(() => parseInteropBundle('')).toThrow(/互通码为空/);
    expect(() => parseInteropBundle('{not json')).toThrow(/不是有效的 JSON/);
    expect(() => parseInteropBundle('{"format":"other","version":1,"data":{}}')).toThrow(/format 不匹配/);
    expect(() => parseInteropBundle(JSON.stringify({ format: 'blockrealm-interop', version: 99, data: {} }))).toThrow(/版本不支持/);
    expect(() => parseInteropBundle(JSON.stringify({ format: 'blockrealm-interop', version: 1, data: { unknown: 'x' } }))).toThrow(/没有可导入的数据/);
  });
});

describe('M17/M19 平台判定与 Android 启动提示', () => {
  it('提示文案包含「下一期实现」且不依赖 Tauri 运行时', () => {
    expect(ANDROID_LAUNCH_TIP).toContain('下一期实现');
    expect(detectPlatform()).toBe('desktop');
    expect(isTauriRuntime()).toBe(false);
  });

  it('手机竖屏响应式规则存在（<=480px 与安全区）', () => {
    const css = readFileSync(resolve(__dirname, '../src/theme.css'), 'utf8');
    expect(css).toContain('@media (max-width: 480px)');
    expect(css).toContain('env(safe-area-inset-bottom)');
    expect(css).toContain('font-size: 16px');
  });
});
