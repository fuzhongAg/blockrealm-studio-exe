import { describe, it, expect } from 'vitest';
import {
  generateEnhancedBuilding, parseEnhancedSpec, rotateBlocksBy, mirrorBlocks, stretchBlocks, translateBlocks,
  buildingToBlocks, blocksToLitematicData,
} from '../src/lib/enhanced-building';
import {
  REDSTONE_TEMPLATES, matchRedstoneTemplates, buildRedstoneTemplate, validateRedstone, simulateRedstone,
  validateCommandSyntax, validateCommands, buildCompatReport,
} from '../src/lib/redstone';
import {
  replaceBlocksByNaturalLanguage, replaceBlocksByRegex, convertStyle, applyRegionOp, sliceFloor,
} from '../src/lib/batch-edit';
import {
  BUILTIN_MOD_DEFS, getModDefs, importModBlocksFromJson, matchModsFromPrompt, modsUsedByBlocks,
  parseModBlockTable, resetCustomMods, getBlockMeta,
} from '../src/lib/mod-blocks';
import { encodeLitematic, decodeLitematic } from '../src/lib/litematic';

describe('增强建筑生成', () => {
  const base = {
    prompt: '', name: '测试', width: 15, depth: 12, height: 10, floors: 2,
    style: 'modern' as const, palette: 'oak' as const, version: '1.21.1', includeInterior: true,
  };

  it('一句话描述解析出风格、功能、尺寸、楼层和开关', () => {
    const spec = parseEnhancedSpec('两层古风生存基地 15x12x10，带内饰和楼梯，生存友好', base);
    expect(spec.style).toBe('chinese');
    expect(spec.buildingFunction).toBe('survival_base');
    expect(spec.width).toBe(15);
    expect(spec.depth).toBe(12);
    expect(spec.height).toBe(10);
    expect(spec.floors).toBe(2);
    expect(spec.includeInterior).toBe(true);
    expect(spec.withStairs).toBe(true);
    expect(spec.survivalFriendly).toBe(true);
  });

  it('生成完整建筑：包含地基、楼板、内饰和楼梯，而非空心外壳', () => {
    const data = generateEnhancedBuilding(
      { ...base, prompt: '两层农场，带内饰和楼梯', style: 'pastoral', buildingFunction: 'farm', floors: 2 },
      '两层农场，带内饰和楼梯',
    );
    const blocks = buildingToBlocks(data);
    expect(blocks.length).toBeGreaterThan(200);
    expect(blocks.some((b) => b.block === 'minecraft:farmland')).toBe(true);
    expect(blocks.some((b) => b.block === 'minecraft:crafting_table')).toBe(true);
    expect(blocks.some((b) => b.block === 'minecraft:torch' || b.block === 'minecraft:lantern' || b.block === 'minecraft:sea_lantern')).toBe(true);
    // 楼板：y=floorH 处有整块地板
    const floorH = Math.floor((data.sizeY - 1) / 2);
    const layer = blocks.filter((b) => b.y === floorH);
    expect(layer.length).toBeGreaterThan(20);
    // 生成后仍可无损往返 litematic
    const decoded = decodeLitematic(encodeLitematic(data));
    expect(decoded.blocks.length).toBe(data.blocks.length);
  });

  it('生成后仍可无损往返 litematic 与提取方块', () => {
    const blocks = [
      { x: 0, y: 0, z: 0, block: 'minecraft:stone' },
      { x: 1, y: 0, z: 0, block: 'minecraft:oak_planks', properties: { axis: 'x' } },
    ];
    const data = blocksToLitematicData(blocks, '往返测试', 'desc');
    const decoded = decodeLitematic(encodeLitematic(data));
    expect(decoded.blocks.length).toBe(2);
    expect(decoded.palette.some((p) => p.name === 'minecraft:oak_planks')).toBe(true);
  });

  it('生存友好模式替换创造专属方块', () => {
    const data = generateEnhancedBuilding(
      { ...base, prompt: '生存基地', buildingFunction: 'redstone_lab', survivalFriendly: true },
      '生存基地',
    );
    const ids = data.palette.map((p) => p.name);
    expect(ids).not.toContain('minecraft:command_block');
    expect(ids).not.toContain('minecraft:barrier');
    expect(ids).not.toContain('minecraft:spawner');
    expect(ids).not.toContain('minecraft:bedrock');
  });

  it('旋转 90° 四次回到原坐标', () => {
    const blocks = [
      { x: 0, y: 0, z: 0, block: 'minecraft:stone' },
      { x: 2, y: 0, z: 1, block: 'minecraft:stone' },
      { x: 1, y: 1, z: 3, block: 'minecraft:stone' },
    ];
    const r1 = rotateBlocksBy(blocks, 90);
    expect(r1.map((b) => `${b.x},${b.y},${b.z}`).sort()).not.toEqual(blocks.map((b) => `${b.x},${b.y},${b.z}`).sort());
    const r4 = rotateBlocksBy(rotateBlocksBy(rotateBlocksBy(r1, 90), 90), 90);
    expect(r4.map((b) => `${b.x},${b.y},${b.z}`).sort()).toEqual(blocks.map((b) => `${b.x},${b.y},${b.z}`).sort());
    // 镜像后再镜像恢复
    const m = mirrorBlocks(blocks, 'x');
    expect(mirrorBlocks(m, 'x').map((b) => `${b.x},${b.y},${b.z}`).sort()).toEqual(blocks.map((b) => `${b.x},${b.y},${b.z}`).sort());
    // 拉伸与平移
    expect(stretchBlocks(blocks, 2, 1, 2).length).toBeGreaterThan(0);
    expect(translateBlocks(blocks, 1, 0, 1)[0]).toMatchObject({ x: 1, z: 1 });
  });

  it('模组描述会插入 Create 与农夫乐事方块', () => {
    const data = generateEnhancedBuilding(
      { ...base, prompt: '用Create机械动力做一个自动熔炉组，用农夫乐事做一个农场', useMods: true, buildingFunction: 'mod_factory' },
      '用Create机械动力做一个自动熔炉组，用农夫乐事做一个农场',
    );
    const ids = data.palette.map((p) => p.name);
    expect(ids.some((id) => id.startsWith('create:'))).toBe(true);
    expect(ids.some((id) => id.startsWith('farmersdelight:'))).toBe(true);
  });
});

describe('红石与命令校验', () => {
  it('内置至少 10 个常用机关模板', () => {
    expect(REDSTONE_TEMPLATES.length).toBeGreaterThanOrEqual(10);
    const ids = REDSTONE_TEMPLATES.map((t) => t.id);
    expect(new Set(ids).size).toBe(ids.length);
  });

  it('自然语言能匹配到对应机关并生成 litematic', () => {
    expect(matchRedstoneTemplates('做一个2×2活塞自动门')[0].id).toBe('piston_door_2x2');
    expect(matchRedstoneTemplates('做一个4位数字密码锁')[0].id).toBe('code_lock_4');
    expect(matchRedstoneTemplates('做一个物品分类器')[0].id).toBe('item_sorter');
    expect(matchRedstoneTemplates('做一个昼夜感应灯火系统')[0].id).toBe('daylight_lamp');
    expect(matchRedstoneTemplates('做一个刷石机')[0].id).toBe('cobblestone_gen');
    const tpl = REDSTONE_TEMPLATES[0];
    const built = buildRedstoneTemplate(tpl);
    expect(built.litematic.blocks.length).toBe(tpl.blocks.length);
    const decoded = decodeLitematic(encodeLitematic(built.litematic));
    expect(decoded.blocks.length).toBe(built.blocks.length);
  });

  it('模拟红石信号：拉杆通电后红石线获得 1-15 信号并随距离衰减', () => {
    const tpl = REDSTONE_TEMPLATES.find((t) => t.id === 'daylight_lamp')!;
    const blocks = tpl.blocks.map((b) => ({ ...b }));
    const sim = simulateRedstone(blocks);
    const wire = blocks.find((b) => b.block === 'minecraft:redstone_wire')!;
    expect(sim.strength.get(`${wire.x},${wire.y},${wire.z}`)).toBeGreaterThan(0);
    // 信号强度在 0-15 范围内
    for (const v of sim.strength.values()) {
      expect(v).toBeGreaterThan(0);
      expect(v).toBeLessThanOrEqual(15);
    }
  });

  it('校验发现孤立红石线、坏中继器延迟与未知命令', () => {
    const issues = validateRedstone(
      [
        { x: 0, y: 0, z: 0, block: 'minecraft:redstone_wire' },
        { x: 5, y: 0, z: 0, block: 'minecraft:redstone_repeater', meta: { delay: 9 } },
        { x: 2, y: 0, z: 0, block: 'minecraft:piston' },
      ],
      [{ id: 'c1', x: 1, y: 0, z: 0, block: 'minecraft:impulse_command_block', command: '/notacommand foo', commandKind: 'impulse', conditional: false, auto: false, facing: 'east' }],
    );
    const codes = issues.map((i) => i.code);
    expect(codes).toContain('FLOATING_WIRE');
    expect(codes).toContain('REPEATER_DELAY');
    expect(codes).toContain('PISTON_NO_DIRECTION');
    expect(codes).toContain('UNKNOWN_COMMAND');
  });

  it('命令语法检测覆盖未知命令、缺失坐标、选择器和版本差异', () => {
    expect(validateCommandSyntax('say hello', '1.21.1')[0]?.code).toBeUndefined();
    expect(validateCommandSyntax('give @p minecraft:diamond 1', '1.21.1')).toHaveLength(0);
    expect(validateCommandSyntax('foobar 1 2 3', '1.21.1').some((i) => i.code === 'UNKNOWN_COMMAND')).toBe(true);
    expect(validateCommandSyntax('setblock 1 2', '1.21.1').some((i) => i.code === 'MISSING_ARGS' || i.code === 'MISSING_COORDS')).toBe(true);
    expect(validateCommandSyntax('tp @p abc def ghi', '1.21.1').some((i) => i.code === 'BAD_COORD')).toBe(true);
    expect(validateCommandSyntax('say hi @p[broken]', '1.21.1').some((i) => i.code === 'BAD_SELECTOR')).toBe(true);
    expect(validateCommandSyntax('fillbiome ~ ~ ~ ~ ~ ~ plains', '1.16.5').some((i) => i.code === 'VERSION_UNSUPPORTED')).toBe(true);
    expect(validateCommandSyntax('fillbiome ~ ~ ~ ~ ~ ~ plains', '1.21.1').some((i) => i.code === 'VERSION_UNSUPPORTED')).toBe(false);
  });

  it('validateCommands 给出行号', () => {
    const issues = validateCommands([
      { command: 'say ok', commandKind: 'impulse', conditional: false },
      { command: 'badcmd', commandKind: 'chain', conditional: true },
    ]);
    expect(issues[0].line).toBe(2);
  });

  it('版本兼容报告：1.20.1 之前提及樱花木给替换建议', () => {
    const report = buildCompatReport(['minecraft:cherry_planks', 'minecraft:stone'], [], '1.19.2');
    expect(report.issues.some((i) => i.block === 'minecraft:cherry_planks' && i.suggestion.includes('oak_planks'))).toBe(true);
    const ok = buildCompatReport(['minecraft:cherry_planks'], [], '1.21.1');
    expect(ok.issues.some((i) => i.block === 'minecraft:cherry_planks')).toBe(false);
  });
});

describe('批量替换与编辑', () => {
  const blocks = [
    { x: 0, y: 0, z: 0, block: 'minecraft:cobblestone' },
    { x: 1, y: 1, z: 0, block: 'minecraft:oak_planks' },
    { x: 2, y: 1, z: 1, block: 'minecraft:oak_stairs' },
    { x: 3, y: 2, z: 2, block: 'minecraft:white_wool' },
    { x: 4, y: 2, z: 2, block: 'minecraft:stone' },
  ];

  it('自然语言替换：把所有圆石换成深板岩圆石', () => {
    const res = replaceBlocksByNaturalLanguage(blocks, '把所有圆石换成深板岩圆石');
    expect(res.error).toBeUndefined();
    expect(res.replaced).toBe(1);
    expect(res.blocks[0].block).toBe('minecraft:cobbled_deepslate');
  });

  it('自然语言按材质分类替换木台阶', () => {
    const woodSlabBlocks = [
      { x: 0, y: 0, z: 0, block: 'minecraft:oak_slab' },
      { x: 1, y: 0, z: 0, block: 'minecraft:oak_stairs' },
      { x: 2, y: 0, z: 0, block: 'minecraft:stone' },
    ];
    const res = replaceBlocksByNaturalLanguage(woodSlabBlocks, '把所有木台阶换成石台阶');
    expect(res.error).toBeUndefined();
    expect(res.blocks[0].block).toBe('minecraft:stone_slab');
    expect(res.blocks[1].block).toBe('minecraft:oak_stairs');
    expect(res.blocks[2].block).toBe('minecraft:stone');
  });

  it('正则替换支持按前缀替换所有石质方块', () => {
    const res = replaceBlocksByRegex(blocks, '^minecraft:(cobblestone|stone)$', 'minecraft:deepslate');
    expect(res.replaced).toBe(2);
    expect(res.blocks[0].block).toBe('minecraft:deepslate');
    expect(res.blocks[4].block).toBe('minecraft:deepslate');
  });

  it('风格转换：古风方块换成现代风格', () => {
    const chinese = [
      { x: 0, y: 0, z: 0, block: 'minecraft:white_wool' },
      { x: 0, y: 1, z: 0, block: 'minecraft:dark_oak_log' },
      { x: 1, y: 0, z: 0, block: 'minecraft:dark_oak_planks' },
      { x: 2, y: 0, z: 0, block: 'minecraft:dark_oak_stairs' },
    ];
    const res = convertStyle(chinese, '把这个古风建筑换成现代风格');
    expect(res.error).toBeUndefined();
    expect(res.to).toBe('modern');
    expect(res.replaced).toBeGreaterThan(0);
    expect(res.blocks[0].block).toBe('minecraft:white_concrete');
    expect(res.blocks.some((b) => b.block === 'minecraft:stone_bricks' || b.block === 'minecraft:stone_brick_stairs')).toBe(true);
  });
  it('区域操作：删除、填充、替换、移动', () => {
    const del = applyRegionOp(blocks, { x0: 0, y0: 0, z0: 0, x1: 1, y1: 1, z1: 0, action: 'delete' });
    expect(del.replaced).toBe(2);
    expect(del.blocks.length).toBe(3);
    const fill = applyRegionOp(blocks, { x0: 0, y0: 0, z0: 1, x1: 0, y1: 0, z1: 1, action: 'fill', block: 'minecraft:glass' });
    expect(fill.blocks.some((b) => b.x === 0 && b.y === 0 && b.z === 1 && b.block === 'minecraft:glass')).toBe(true);
    const rep = applyRegionOp(blocks, { x0: 0, y0: 0, z0: 0, x1: 9, y1: 9, z1: 9, action: 'replace', from: 'minecraft:stone', to: 'minecraft:iron_block' });
    expect(rep.blocks.find((b) => b.x === 4)?.block).toBe('minecraft:iron_block');
    const move = applyRegionOp(blocks, { x0: 0, y0: 0, z0: 0, x1: 0, y1: 0, z1: 0, action: 'move', dx: 5, dy: 0, dz: 0 });
    expect(move.blocks.some((b) => b.x === 5 && b.y === 0 && b.z === 0)).toBe(true);
  });

  it('分层切片只返回对应高度的方块', () => {
    const floor0 = sliceFloor(blocks, 0, 2, 4);
    expect(floor0.every((b) => b.y < 2)).toBe(true);
    expect(floor0.length).toBe(3);
  });
});

describe('模组方块导入', () => {
  it('内置模组库包含 Create、农夫乐事、储物抽屉、更多装饰', () => {
    const ids = BUILTIN_MOD_DEFS.map((m) => m.mod);
    expect(ids).toContain('create');
    expect(ids).toContain('farmersdelight');
    expect(ids).toContain('storagedrawers');
    expect(ids).toContain('chipped');
    expect(getBlockMeta('create:mechanical_press')?.category).toBe('machine');
  });

  it('导入合法 JSON 定义表后能识别并使用该模组方块', () => {
    resetCustomMods();
    const res = importModBlocksFromJson(JSON.stringify({
      mod: 'mymod', label: '我的模组', recommendedVersion: '1.0.0', mcVersions: ['1.20.1'],
      blocks: [
        { id: 'mymod:magic_ore', name: '魔法矿石', material: 'stone', category: 'decor' },
        { id: 'mymod:auto_farm', name: '自动农场', material: 'metal', category: 'farm' },
      ],
    }));
    expect(res.ok).toBe(true);
    expect(res.imported).toBe(2);
    expect(getBlockMeta('mymod:magic_ore')?.name).toBe('魔法矿石');
    expect(getModDefs().some((m) => m.mod === 'mymod')).toBe(true);
    expect(matchModsFromPrompt('用mymod做一个自动化装置').some((m) => m.mod === 'mymod')).toBe(true);
    resetCustomMods();
  });

  it('导入非法定义表会给出错误且不污染已加载库', () => {
    const res = importModBlocksFromJson('{ not valid json');
    expect(res.ok).toBe(false);
    expect(res.errors.length).toBeGreaterThan(0);
    const parsed = parseModBlockTable({ blocks: [{ id: 'Bad ID!!', name: 'x' }] });
    expect(parsed.blocks).toHaveLength(0);
    expect(parsed.errors.length).toBeGreaterThan(0);
  });

  it('modsUsedByBlocks 列出非原版方块所属模组与推荐版本', () => {
    const used = modsUsedByBlocks(['minecraft:stone', 'create:shaft', 'farmersdelight:stove']);
    expect(used.map((m) => m.mod)).toEqual(['create', 'farmersdelight']);
    expect(used[0].recommendedVersion).toBeTruthy();
  });
});
