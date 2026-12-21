import { describe, it, expect } from 'vitest';
import { NbtReader, NbtWriter, N, getString } from '../src/lib/nbt';
import { encodeLitematic, decodeLitematic } from '../src/lib/litematic';
import { encodeMcStructure, decodeMcStructure } from '../src/lib/mcstructure';
import { generateBuilding, generateCommandArea, commandsToProjectionLitematic } from '../src/lib/generators';
import {
  detectLangFiles, parseLanguageFile, protectPlaceholders, isTranslatable,
  targetFileName, dumpLanguage, buildResourcePack, readArchive,
} from '../src/lib/localize-core';

describe('NBT / Litematic', () => {
  it('round-trips compound with various tag types', () => {
    const bytes = NbtWriter.encode('root', {
      a: N.string('hello'),
      b: N.int(42),
      c: N.long(9007199254740991),
      d: N.double(3.5),
      e: N.float(1.5),
      f: N.byte(1),
      g: N.intArray([1, 2, 3]),
    });
    const { root } = NbtReader.decode(bytes);
    expect(getString(root, 'a')).toBe('hello');
    expect(root.b.value).toBe(42);
    expect(root.c.value).toBe(9007199254740991);
    expect(root.d.value).toBeCloseTo(3.5);
    expect(root.f.value).toBe(1);
    expect(root.g.value).toEqual([1, 2, 3]);
  });

  it('encodes and decodes litematic region with palette and properties', () => {
    const data = {
      name: '测试', description: 'desc', author: 'me', version: 6,
      sizeX: 3, sizeY: 2, sizeZ: 1, minX: 1, minY: 2, minZ: 3,
      palette: [
        { name: 'minecraft:oak_planks' },
        { name: 'minecraft:glass', properties: { waterlogged: 'false' } },
      ],
      blocks: [
        { x: 0, y: 0, z: 0, paletteIndex: 0 },
        { x: 1, y: 0, z: 0, paletteIndex: 1 },
      ],
      region: {},
    };
    const decoded = decodeLitematic(encodeLitematic(data));
    expect(decoded.name).toBe('测试');
    expect(decoded.sizeX).toBe(3);
    expect(decoded.minX).toBe(1);
    expect(decoded.palette[1].name).toBe('minecraft:glass');
    expect(decoded.blocks).toHaveLength(2);
    expect(decoded.blocks[1].paletteIndex).toBe(1);
  });

  it('encodes and decodes mcstructure', () => {
    const mc: import('../src/lib/mcstructure').McStructureData = {
      formatVersion: 1,
      size: [2, 1, 2],
      structure: { blockIndices: [0, 1, -1, -1], palette: [{ name: 'minecraft:stone' }, { name: 'minecraft:dirt' }], entities: [] },
      origin: [0, 0, 0],
    };
    const decoded = decodeMcStructure(encodeMcStructure(mc));
    expect(decoded.size).toEqual([2, 1, 2]);
    expect(decoded.structure.blockIndices).toEqual([0, 1, -1, -1]);
    expect(decoded.structure.palette[1].name).toBe('minecraft:dirt');
  });
});

describe('generators', () => {
  it('generates building litematic with expected structure', () => {
    const data = generateBuilding({
      prompt: '两层中式庭院', name: '庭院', width: 15, depth: 12, height: 10, floors: 2,
      style: 'chinese', palette: 'cherry', version: '1.21.1', includeInterior: true,
    });
    expect(data.blocks.length).toBeGreaterThan(50);
    expect(data.sizeX).toBe(15);
    expect(data.sizeY).toBeGreaterThanOrEqual(10);
    expect(data.sizeZ).toBe(12);
    expect(data.palette.some((p) => p.name === 'minecraft:cherry_planks')).toBe(true);
    expect(data.palette.some((p) => p.name === 'minecraft:glass')).toBe(true);
    const decoded = decodeLitematic(encodeLitematic(data));
    expect(decoded.blocks.length).toBe(data.blocks.length);
  });

  it('generates command area with protection frame and commands', () => {
    const { litematic, commands } = generateCommandArea({
      prompt: '回家传送与装备礼包', name: '礼包区', width: 7, height: 4, depth: 7,
      reasoning: 'low', protection: 'bedrock', direction: 'horizontal', version: '1.21.1',
    });
    expect(commands.length).toBeGreaterThan(3);
    expect(commands.some((c) => c.command.includes('tp @p'))).toBe(true);
    expect(commands.some((c) => c.command.includes('give @p'))).toBe(true);
    const blockNames = new Set(litematic.palette.map((p) => p.name));
    expect(blockNames.has('minecraft:bedrock')).toBe(true);
    const rebuilt = commandsToProjectionLitematic(commands, { x: 7, y: 4, z: 7 }, '礼包区');
    expect(rebuilt.blocks.length).toBe(commands.length);
  });
});

describe('localize-core', () => {
  const jsonLang = JSON.stringify({ item: { sword: 'Diamond Sword' }, gui: { title: 'Welcome to the realm' } });
  const legacyLang = 'item.apple=Apple\nitem.stone=Stone Block\n# comment\n';

  it('detects en_us json/lang files', () => {
    const files = { 'assets/modid/lang/en_us.json': new TextEncoder().encode(jsonLang) };
    const found = detectLangFiles(files);
    expect(found).toHaveLength(1);
    expect(found[0].modId).toBe('modid');
    expect(found[0].format).toBe('json');
  });

  it('parses json and legacy lang files', () => {
    const jsonLines = parseLanguageFile('json', jsonLang);
    expect(jsonLines.map((l) => l.key)).toContain('item.sword');
    const legacyLines = parseLanguageFile('lang', legacyLang);
    expect(legacyLines).toHaveLength(2);
    expect(legacyLines[0]).toEqual({ key: 'item.apple', source: 'Apple' });
  });

  it('protects placeholders and restores them', () => {
    const p = protectPlaceholders('Hello %s, you have {0} gold §a!');
    expect(p.masked).not.toContain('%s');
    const restored = p.restore('你好 @@0@@，你有 @@1@@ 黄金 @@2@@！');
    expect(restored).toBe('你好 %s，你有 {0} 黄金 §a！');
    expect(p.restore('缺少占位符')).toBeUndefined();
  });

  it('filters non-translatable strings', () => {
    expect(isTranslatable('Diamond Sword')).toBe(true);
    expect(isTranslatable('12345')).toBe(false);
    expect(isTranslatable('https://example.com')).toBe(false);
  });

  it('builds a resource pack zip and reads it back', () => {
    const target = targetFileName('assets/mod/lang/en_us.json', 'zh-CN', 'json');
    expect(target).toBe('assets/mod/lang/zh_cn.json');
    const content = dumpLanguage('json', [{ key: 'a', source: '' }, { key: 'item.sword', source: '钻石剑' }]);
    const zip = buildResourcePack([{ targetPath: target, content }], { packFormat: 15, description: '测试包' });
    const files = readArchive(zip);
    expect(files['pack.mcmeta']).toBeTruthy();
    expect(new TextDecoder().decode(files[target])).toContain('钻石剑');
    expect(JSON.parse(new TextDecoder().decode(files['pack.mcmeta'])).pack.pack_format).toBe(15);
  });
});
