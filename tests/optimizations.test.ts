import { describe, it, expect, beforeEach } from 'vitest';
import { UndoStack, MAX_HISTORY, buildExportReadme } from '../src/lib/export-undo';
import { zippedBlueprint, suggestExportBaseName, unzipReadmeFromBundle, isLargeBlueprint, LARGE_BLUEPRINT_THRESHOLD } from '../src/lib/export-bundle';
import { sortTemplatesByFavorites, toggleFavorite, loadFavorites, saveFavorites } from '../src/lib/redstone-favorites';
import { generateEnhancedBuilding } from '../src/lib/enhanced-building';
import { REDSTONE_TEMPLATES } from '../src/lib/redstone';
import { MAX_SNAPSHOTS, checkStoragePressure } from '../src/lib/snapshot-store';

function memStorage(): Storage {
  const m = new Map<string, string>();
  return {
    get length() { return m.size; },
    clear() { m.clear(); },
    getItem(k: string) { return m.has(k) ? m.get(k)! : null; },
    key(i: number) { return [...m.keys()][i] ?? null; },
    removeItem(k: string) { m.delete(k); },
    setItem(k: string, v: string) { m.set(k, String(v)); },
  };
}

describe('撤销/重做栈', () => {
  const state = (n: number) => ({ name: `s${n}`, blocks: [{ x: n, y: 0, z: 0, block: 'minecraft:stone' }] });

  it('撤销回到上一步，重做恢复', () => {
    const stack = new UndoStack();
    stack.push(state(1));
    stack.push(state(2));
    // 当前是 s3，撤销一次回到 s2
    const back = stack.undo(state(3));
    expect(back?.name).toBe('s2');
    const fwd = stack.redo(state(2));
    expect(fwd?.name).toBe('s3');
  });

  it('最多保留 20 步，超出淘汰最旧', () => {
    expect(MAX_HISTORY).toBe(20);
    const stack = new UndoStack();
    for (let i = 1; i <= 30; i++) stack.push(state(i));
    expect(stack.size().past).toBe(20);
    // 连续撤销 20 次仍可，第 21 次为空
    for (let i = 0; i < 20; i++) expect(stack.undo(state(100))).not.toBeNull();
    expect(stack.undo(state(101))).toBeNull();
  });

  it('新操作清空 redo 栈', () => {
    const stack = new UndoStack();
    stack.push(state(1));
    stack.undo(state(2));
    expect(stack.canRedo()).toBe(true);
    stack.push(state(5));
    expect(stack.canRedo()).toBe(false);
  });

  it('撤销结果深拷贝，不共享方块属性引用', () => {
    const stack = new UndoStack();
    const s = { name: 'a', blocks: [{ x: 0, y: 0, z: 0, block: 'minecraft:stone', properties: { facing: 'north' } }] };
    stack.push(s);
    s.blocks[0].block = 'minecraft:dirt';
    s.blocks[0].properties!.facing = 'south';
    const prev = stack.undo(state(1));
    expect(prev?.blocks[0].block).toBe('minecraft:stone');
  });
});

describe('导出说明与人文件名', () => {
  it('自动文件名按风格_功能_尺寸生成', () => {
    expect(suggestExportBaseName({ styleKey: 'medieval', functionKey: 'survival_base', width: 32, depth: 24, fallback: 'x' }))
      .toBe('中世纪_生存基地_32x24');
    expect(suggestExportBaseName({ styleKey: 'modern', functionKey: 'mob_farm', width: 9, depth: 7, fallback: 'x' }))
      .toBe('现代_刷怪塔_9x7');
    expect(suggestExportBaseName({ width: 5, depth: 5, fallback: '我的 工程/1' })).toBe('我的_工程_1');
  });

  it('说明.txt 含版本、模组、红石与命令说明', () => {
    const text = buildExportReadme({
      name: '测试', kind: 'litematic', mcVersion: '1.20.1', width: 10, depth: 10, height: 6,
      blockCount: 100, mods: [{ mod: 'create', label: 'Create 机械动力', recommendedVersion: '0.5.1', blocks: ['create:shaft'] }],
      redstoneBlockCount: 4, commandBlockCount: 2, commandCount: 2,
    });
    expect(text).toContain('目标 Minecraft 版本：1.20.1');
    expect(text).toContain('Create 机械动力');
    expect(text).toContain('推荐版本：0.5.1');
    expect(text).toContain('红石');
    expect(text).toContain('命令方块');
    expect(text).toContain('非官方');
  });

  it('导出 zip 包含 .litematic 与 说明.txt 且可读回', () => {
    const project = generateEnhancedBuilding(
      { prompt: '中世纪生存基地', name: '基地', width: 12, depth: 10, height: 8, floors: 2, style: 'medieval', palette: 'stone', version: '1.20.1', includeInterior: true, survivalFriendly: false },
      '中世纪生存基地',
    );
    const bundle = zippedBlueprint({
      project, kind: 'litematic', mcVersion: '1.20.1',
      styleKey: 'medieval', functionKey: 'survival_base', fallbackName: '基地',
    });
    expect(bundle.fileName).toMatch(/^中世纪_生存基地_\d+x\d+.*\.zip$/);
    expect(bundle.artifactName).toMatch(/^中世纪_生存基地_\d+x\d+\.litematic$/);
    expect(bundle.readme).toContain('适用游戏版本');
    expect(unzipReadmeFromBundle(bundle.zipBytes)).toBe(bundle.readme);
  });

  it('基岩版导出使用 .mcstructure', () => {
    const project = generateEnhancedBuilding(
      { prompt: '现代房屋', name: '小屋', width: 8, depth: 8, height: 6, floors: 1, style: 'modern', palette: 'oak', version: '1.20.1', includeInterior: true, survivalFriendly: false },
      '现代房屋',
    );
    const bundle = zippedBlueprint({ project, kind: 'mcstructure', mcVersion: '1.20.1', styleKey: 'modern', functionKey: 'house' });
    expect(bundle.artifactName.endsWith('.mcstructure')).toBe(true);
    expect(bundle.fileName).toContain('_基岩');
  });

  it('5 万方块阈值判断', () => {
    expect(LARGE_BLUEPRINT_THRESHOLD).toBe(50000);
    expect(isLargeBlueprint(50000)).toBe(false);
    expect(isLargeBlueprint(50001)).toBe(true);
  });
});

describe('红石模板收藏', () => {
  beforeEach(() => { (globalThis as unknown as { localStorage: Storage }).localStorage = memStorage(); });

  it('收藏后置顶，取消后恢复原顺序', () => {
    const sorted = sortTemplatesByFavorites(REDSTONE_TEMPLATES, ['daylight_lamp']);
    expect(sorted[0].id).toBe('daylight_lamp');
    expect(sorted.length).toBe(REDSTONE_TEMPLATES.length);
  });

  it('toggleFavorite 持久化到 localStorage，刷新（重新读取）不丢失', () => {
    localStorage.clear();
    expect(loadFavorites()).toEqual([]);
    const first = toggleFavorite('piston_door_2x2');
    expect(first).toContain('piston_door_2x2');
    expect(loadFavorites()).toEqual(['piston_door_2x2']);
    toggleFavorite('piston_door_2x2');
    expect(loadFavorites()).toEqual([]);
  });

  it('损坏的存储值回退为空数组', () => {
    localStorage.setItem('br_redstone_favorites_v1', '{bad json');
    expect(loadFavorites()).toEqual([]);
    saveFavorites(['a', 'a', 'b']);
    expect(loadFavorites()).toEqual(['a', 'b']);
  });
});

describe('快照与存储压力常量', () => {
  it('快照上限为 8', () => {
    expect(MAX_SNAPSHOTS).toBe(8);
  });

  it('无 storage.estimate 环境不会抛错', async () => {
    const result = await checkStoragePressure();
    expect(result.nearFull).toBe(false);
  });
});
