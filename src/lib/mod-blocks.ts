// 模组方块库：内置主流模组基础方块包 + 用户导入 JSON 定义表。
// 只描述方块元数据与生成器会用到的结构角色，不包含任何未验证的方块状态；
// 导出的投影/结构文件只引用方块 ID，实际渲染与运行仍以游戏内模组为准。

export interface ModBlockDef {
  id: string;
  name: string;
  /** 材质分类：wood / stone / metal / glass / plant / machine / redstone / light 等 */
  material: string;
  /** 功能分类：decor / storage / machine / farm / logic / light / structure */
  category: string;
  mod: string;
}

export interface ModDef {
  mod: string;
  label: string;
  recommendedVersion: string;
  loaders: string[];
  mcVersions: string[];
  blocks: ModBlockDef[];
}

const C = 'minecraft';

function block(id: string, name: string, material: string, category: string, mod: string): ModBlockDef {
  return { id, name, material, category, mod };
}

export const BUILTIN_MOD_DEFS: ModDef[] = [
  {
    mod: 'create',
    label: 'Create 机械动力',
    recommendedVersion: '0.5.1 / 6.x（对应 MC 1.20.1）',
    loaders: ['forge', 'fabric'],
    mcVersions: ['1.20.1', '1.19.2', '1.18.2'],
    blocks: [
      block('create:shaft', '传动杆', 'metal', 'machine', 'create'),
      block('create:cogwheel', '小齿轮', 'metal', 'machine', 'create'),
      block('create:large_cogwheel', '大齿轮', 'metal', 'machine', 'create'),
      block('create:gearbox', '十字齿轮箱', 'metal', 'machine', 'create'),
      block('create:belt_connector', '传送带', 'metal', 'machine', 'create'),
      block('create:mechanical_press', '动力压机', 'metal', 'machine', 'create'),
      block('create:mechanical_mixer', '动力搅拌器', 'metal', 'machine', 'create'),
      block('create:mechanical_drill', '动力钻头', 'metal', 'machine', 'create'),
      block('create:mechanical_saw', '动力锯', 'metal', 'machine', 'create'),
      block('create:crushing_wheel', '粉碎轮', 'metal', 'machine', 'create'),
      block('create:millstone', '石磨', 'stone', 'machine', 'create'),
      block('create:basin', '工作盆', 'metal', 'machine', 'create'),
      block('create:depot', '置物台', 'metal', 'storage', 'create'),
      block('create:chute', '溜槽', 'metal', 'storage', 'create'),
      block('create:brass_funnel', '黄铜漏斗', 'metal', 'storage', 'create'),
      block('create:andesite_funnel', '安山漏斗', 'metal', 'storage', 'create'),
      block('create:creative_motor', '创造马达', 'metal', 'machine', 'create'),
      block('create:water_wheel', '水车', 'wood', 'machine', 'create'),
    ],
  },
  {
    mod: 'farmersdelight',
    label: 'Farmer’s Delight 农夫乐事',
    recommendedVersion: '1.2.x（对应 MC 1.20.1）',
    loaders: ['forge', 'fabric'],
    mcVersions: ['1.20.1', '1.19.2', '1.18.2'],
    blocks: [
      block('farmersdelight:stove', '炉灶', 'metal', 'machine', 'farmersdelight'),
      block('farmersdelight:cooking_pot', '烹饪锅', 'metal', 'machine', 'farmersdelight'),
      block('farmersdelight:cutting_board', '砧板', 'wood', 'machine', 'farmersdelight'),
      block('farmersdelight:basket', '篮子', 'plant', 'storage', 'farmersdelight'),
      block('farmersdelight:carrot_crate', '胡萝卜箱', 'wood', 'storage', 'farmersdelight'),
      block('farmersdelight:potato_crate', '马铃薯箱', 'wood', 'storage', 'farmersdelight'),
      block('farmersdelight:onion_crate', '洋葱箱', 'wood', 'storage', 'farmersdelight'),
      block('farmersdelight:rice_bale', '稻捆', 'plant', 'decor', 'farmersdelight'),
    ],
  },
  {
    mod: 'storagedrawers',
    label: 'Storage Drawers 储物抽屉',
    recommendedVersion: '1.20.1-11.x',
    loaders: ['forge', 'fabric'],
    mcVersions: ['1.20.1', '1.19.2'],
    blocks: [
      block('storagedrawers:oak_full_drawers_1', '橡木抽屉（1格）', 'wood', 'storage', 'storagedrawers'),
      block('storagedrawers:oak_full_drawers_2', '橡木抽屉（2格）', 'wood', 'storage', 'storagedrawers'),
      block('storagedrawers:oak_full_drawers_4', '橡木抽屉（4格）', 'wood', 'storage', 'storagedrawers'),
      block('storagedrawers:spruce_full_drawers_2', '云杉抽屉（2格）', 'wood', 'storage', 'storagedrawers'),
      block('storagedrawers:dark_oak_full_drawers_2', '深色橡木抽屉（2格）', 'wood', 'storage', 'storagedrawers'),
    ],
  },
  {
    mod: 'chipped',
    label: 'Chipped 更多装饰',
    recommendedVersion: '3.x（对应 MC 1.20.1）',
    loaders: ['forge', 'fabric'],
    mcVersions: ['1.20.1', '1.19.2', '1.18.2'],
    blocks: [
      block('chipped:oak_planks_mosaic', '橡木马赛克地板', 'wood', 'decor', 'chipped'),
      block('chipped:cherry_planks_mosaic', '樱花马赛克地板', 'wood', 'decor', 'chipped'),
      block('chipped:stone_bricks_mosaic', '石砖马赛克', 'stone', 'decor', 'chipped'),
      block('chipped:glass_oak_frame', '橡木边框玻璃', 'glass', 'decor', 'chipped'),
      block('chipped:lantern_wood', '木框灯笼', 'light', 'light', 'chipped'),
    ],
  },
  {
    mod: C,
    label: 'Minecraft 原版',
    recommendedVersion: '对应所选版本',
    loaders: ['java', 'bedrock'],
    mcVersions: ['1.21.1', '1.20.1', '1.19.2', '1.18.2', '1.16.5'],
    blocks: [
      block('minecraft:stone', '石头', 'stone', 'structure', C),
      block('minecraft:cobblestone', '圆石', 'stone', 'structure', C),
      block('minecraft:deepslate', '深板岩', 'stone', 'structure', C),
      block('minecraft:cobbled_deepslate', '深板岩圆石', 'stone', 'structure', C),
      block('minecraft:stone_bricks', '石砖', 'stone', 'structure', C),
      block('minecraft:deepslate_bricks', '深板岩砖', 'stone', 'structure', C),
      block('minecraft:oak_planks', '橡木木板', 'wood', 'structure', C),
      block('minecraft:oak_log', '橡木原木', 'wood', 'structure', C),
      block('minecraft:oak_stairs', '橡木楼梯', 'wood', 'structure', C),
      block('minecraft:spruce_planks', '云杉木板', 'wood', 'structure', C),
      block('minecraft:spruce_log', '云杉原木', 'wood', 'structure', C),
      block('minecraft:spruce_stairs', '云杉楼梯', 'wood', 'structure', C),
      block('minecraft:cherry_planks', '樱花木板', 'wood', 'structure', C),
      block('minecraft:cherry_log', '樱花原木', 'wood', 'structure', C),
      block('minecraft:cherry_stairs', '樱花楼梯', 'wood', 'structure', C),
      block('minecraft:birch_planks', '白桦木板', 'wood', 'structure', C),
      block('minecraft:dark_oak_planks', '深色橡木木板', 'wood', 'structure', C),
      block('minecraft:dark_oak_log', '深色橡木原木', 'wood', 'structure', C),
      block('minecraft:dark_oak_stairs', '深色橡木楼梯', 'wood', 'structure', C),
      block('minecraft:glass', '玻璃', 'glass', 'structure', C),
      block('minecraft:white_wool', '白色羊毛', 'plant', 'decor', C),
      block('minecraft:white_concrete', '白色混凝土', 'stone', 'decor', C),
      block('minecraft:iron_block', '铁块', 'metal', 'decor', C),
      block('minecraft:copper_block', '铜块', 'metal', 'decor', C),
      block('minecraft:lantern', '灯笼', 'light', 'light', C),
      block('minecraft:torch', '火把', 'light', 'light', C),
      block('minecraft:sea_lantern', '海晶灯', 'light', 'light', C),
      block('minecraft:glowstone', '荧石', 'light', 'light', C),
      block('minecraft:chest', '箱子', 'wood', 'storage', C),
      block('minecraft:barrel', '木桶', 'wood', 'storage', C),
      block('minecraft:furnace', '熔炉', 'stone', 'machine', C),
      block('minecraft:blast_furnace', '高炉', 'stone', 'machine', C),
      block('minecraft:smoker', '烟熏炉', 'stone', 'machine', C),
      block('minecraft:crafting_table', '工作台', 'wood', 'machine', C),
      block('minecraft:hopper', '漏斗', 'metal', 'storage', C),
      block('minecraft:redstone_wire', '红石粉', 'redstone', 'logic', C),
      block('minecraft:redstone_torch', '红石火把', 'redstone', 'logic', C),
      block('minecraft:redstone_repeater', '红石中继器', 'redstone', 'logic', C),
      block('minecraft:redstone_comparator', '红石比较器', 'redstone', 'logic', C),
      block('minecraft:piston', '活塞', 'redstone', 'logic', C),
      block('minecraft:sticky_piston', '粘性活塞', 'redstone', 'logic', C),
      block('minecraft:observer', '侦测器', 'redstone', 'logic', C),
      block('minecraft:lever', '拉杆', 'redstone', 'logic', C),
      block('minecraft:stone_button', '石按钮', 'redstone', 'logic', C),
      block('minecraft:stone_pressure_plate', '石压力板', 'redstone', 'logic', C),
      block('minecraft:target', '标靶', 'redstone', 'logic', C),
      block('minecraft:daylight_detector', '阳光探测器', 'redstone', 'logic', C),
      block('minecraft:command_block', '命令方块', 'metal', 'logic', C),
      block('minecraft:barrier', '屏障', 'glass', 'structure', C),
    ],
  },
];

export interface BlockMetadata {
  id: string;
  name: string;
  material: string;
  category: string;
  mod: string;
}

const BUILTIN_MAP = new Map<string, BlockMetadata>();
for (const def of BUILTIN_MOD_DEFS) {
  for (const b of def.blocks) BUILTIN_MAP.set(b.id, b);
}

let customBlocks = new Map<string, BlockMetadata>();
let customMods: ModDef[] = [];

export function getAllBlocks(): BlockMetadata[] {
  return [...BUILTIN_MAP.values(), ...customBlocks.values()];
}

export function getBlockMeta(id: string): BlockMetadata | undefined {
  return customBlocks.get(id) || BUILTIN_MAP.get(id) || undefined;
}

export function getModDefs(): ModDef[] {
  const builtin = BUILTIN_MOD_DEFS.map((d) => ({
    ...d,
    blocks: [...d.blocks, ...(customMods.find((m) => m.mod === d.mod)?.blocks || [])],
  }));
  const extraMods = customMods.filter((m) => !BUILTIN_MOD_DEFS.some((b) => b.mod === m.mod));
  return [...builtin, ...extraMods];
}

export interface ModImportResult {
  ok: boolean;
  imported: number;
  mods: string[];
  errors: string[];
}

const ID_RE = /^[a-z0-9_.-]+:[a-z0-9_./-]+$/;

/** 解析用户导入的 JSON：支持 {blocks:[...]} 或 {mod, label, blocks:[{id,name,material,category}]} 或直接数组 */
export function parseModBlockTable(raw: unknown): { blocks: ModBlockDef[]; mods: ModDef[]; errors: string[] } {
  const errors: string[] = [];
  const blocks: ModBlockDef[] = [];
  const mods: ModDef[] = [];

  const readBlock = (item: unknown, defaultMod?: string): ModBlockDef | null => {
    if (!item || typeof item !== 'object') { errors.push('存在非对象的方块条目'); return null; }
    const obj = item as Record<string, unknown>;
    const id = String(obj.id || obj.blockId || '').trim().toLowerCase();
    if (!ID_RE.test(id)) { errors.push(`方块 ID 不合法：${id || '(空)'}`); return null; }
    const mod = String(obj.mod || defaultMod || id.split(':')[0]).trim();
    return {
      id,
      name: String(obj.name || obj.label || id).slice(0, 60),
      material: String(obj.material || 'unknown').slice(0, 24),
      category: String(obj.category || obj.function || 'decor').slice(0, 24),
      mod,
    };
  };

  if (Array.isArray(raw)) {
    for (const item of raw) {
      const b = readBlock(item);
      if (b) blocks.push(b);
    }
  } else if (raw && typeof raw === 'object') {
    const obj = raw as Record<string, unknown>;
    const mod = String(obj.mod || obj.modId || '').trim();
    const list = Array.isArray(obj.blocks) ? obj.blocks : Array.isArray(obj.items) ? obj.items : null;
    if (!list) {
      errors.push('未找到 blocks 数组');
    } else {
      const defBlocks: ModBlockDef[] = [];
      for (const item of list) {
        const b = readBlock(item, mod || undefined);
        if (!b) continue;
        defBlocks.push(b);
        blocks.push(b);
      }
      if (defBlocks.length) {
        const modId = mod || defBlocks[0].mod;
        mods.push({
          mod: modId,
          label: String(obj.label || obj.modName || modId),
          recommendedVersion: String(obj.recommendedVersion || obj.version || '未指定'),
          loaders: Array.isArray(obj.loaders) ? obj.loaders.map(String) : ['forge', 'fabric'],
          mcVersions: Array.isArray(obj.mcVersions) ? obj.mcVersions.map(String) : ['1.20.1'],
          blocks: defBlocks,
        });
      }
    }
  } else {
    errors.push('JSON 根节点必须是对象或数组');
  }

  const seen = new Set<string>();
  const unique = blocks.filter((b) => {
    if (seen.has(b.id)) return false;
    seen.add(b.id);
    return true;
  });
  return { blocks: unique, mods, errors };
}

export function importModBlocksFromJson(text: string): ModImportResult {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch (err) {
    return { ok: false, imported: 0, mods: [], errors: [`JSON 解析失败：${err instanceof Error ? err.message : '未知错误'}`] };
  }
  const { blocks, mods, errors } = parseModBlockTable(parsed);
  if (!blocks.length) {
    return { ok: false, imported: 0, mods: [], errors: errors.length ? errors : ['没有可导入的方块'] };
  }
  for (const b of blocks) customBlocks.set(b.id, b);
  for (const m of mods) {
    const existing = customMods.find((x) => x.mod === m.mod);
    if (existing) {
      const merged = new Map(existing.blocks.map((b) => [b.id, b]));
      for (const b of m.blocks) merged.set(b.id, b);
      existing.blocks = [...merged.values()];
      existing.label = m.label || existing.label;
      existing.recommendedVersion = m.recommendedVersion || existing.recommendedVersion;
    } else {
      customMods = [...customMods, m];
    }
  }
  return { ok: true, imported: blocks.length, mods: mods.map((m) => m.label), errors };
}

export function resetCustomMods(): void {
  customBlocks = new Map();
  customMods = [];
}

/** 根据描述匹配内置模组，例如 "用Create机械动力做一个自动熔炉组" */
export function matchModsFromPrompt(prompt: string): ModDef[] {
  const p = prompt.toLowerCase();
  const rules: { mod: string; words: string[] }[] = [
    { mod: 'create', words: ['create', '机械动力'] },
    { mod: 'farmersdelight', words: ['农夫乐事', 'farmersdelight', 'farmer'] },
    { mod: 'storagedrawers', words: ['储物抽屉', 'storagedrawers', '抽屉'] },
    { mod: 'chipped', words: ['更多装饰', 'chipped', '马赛克'] },
  ];
  const defs = getModDefs();
  const matched: ModDef[] = [];
  for (const r of rules) {
    if (r.words.some((w) => p.includes(w))) {
      const d = defs.find((x) => x.mod === r.mod);
      if (d) matched.push(d);
    }
  }
  // 动态导入的模组：按方块 id 前缀或标签匹配
  for (const m of customMods) {
    if (matched.some((x) => x.mod === m.mod)) continue;
    if (p.includes(m.mod.toLowerCase()) || p.includes(m.label.toLowerCase()) || m.blocks.some((b) => p.includes(b.id.toLowerCase()))) {
      const d = defs.find((x) => x.mod === m.mod);
      if (d) matched.push(d);
    }
  }
  return matched;
}

export function modsUsedByBlocks(blockIds: string[]): { mod: string; label: string; recommendedVersion: string; blocks: string[] }[] {
  const map = new Map<string, string[]>();
  for (const id of blockIds) {
    const meta = getBlockMeta(id);
    const mod = meta?.mod || (id.includes(':') ? id.split(':')[0] : 'minecraft');
    if (mod === 'minecraft') continue;
    map.set(mod, [...(map.get(mod) || []), id]);
  }
  const defs = getModDefs();
  return [...map.entries()].map(([mod, blocks]) => {
    const def = defs.find((d) => d.mod === mod);
    return {
      mod,
      label: def?.label || mod,
      recommendedVersion: def?.recommendedVersion || '未指定',
      blocks: [...new Set(blocks)],
    };
  });
}

/** 按分类找方块，供生成器选取模组功能方块；fallback 需为真实存在的方块 ID */
export function findModBlock(mod: string, category: string, fallback: string): string {
  const def = getModDefs().find((d) => d.mod === mod);
  const hit = def?.blocks.find((b) => b.category === category);
  return hit?.id || fallback;
}
