// 建筑生成器增强：在 V1 generateBuilding 的基础上扩展风格、功能、内饰、楼梯、朝向、
// 分层、生存友好、整体变换（旋转/镜像/拉伸/平移）与模组方块插入。
// 保持输出 LitematicData 结构不变，直接兼容现有导出/预览/存储体系。

import type { BuildingSpec } from '../types';
import { addToPalette, type LitematicData, type PaletteEntry } from '../lib/litematic';
import { matchModsFromPrompt, findModBlock } from './mod-blocks';

export type BuildingStyle = BuildingSpec['style'] | 'scifi' | 'japanese' | 'pastoral';

export type BuildingFunction =
  | 'house' | 'survival_base' | 'mob_farm' | 'item_sorter' | 'farm'
  | 'warehouse' | 'train_station' | 'redstone_lab' | 'mod_factory';

export interface EnhancedBuildingSpec extends Omit<BuildingSpec, 'style'> {
  style: BuildingStyle;
  /** 功能类型 */
  buildingFunction?: BuildingFunction;
  /** 朝向：0=东，90=南，180=西，270=北 */
  facing?: 0 | 90 | 180 | 270;
  /** 是否生成楼梯（室内连通） */
  withStairs?: boolean;
  /** 生存友好：替换创造专属方块 */
  survivalFriendly?: boolean;
  /** 是否插入模组方块（由描述或手动指定） */
  useMods?: boolean;
}

export interface Block {
  x: number; y: number; z: number; block: string; properties?: Record<string, string>;
}

// 风格 → 调色板
const STYLE_PALETTES: Record<string, { primary: string; secondary: string; floor: string; roof: string; accent: string; glass: string; light: string; pillar: string; slab: string }> = {
  modern: { primary: 'minecraft:white_concrete', secondary: 'minecraft:stone_bricks', floor: 'minecraft:polished_andesite', roof: 'minecraft:smooth_stone', accent: 'minecraft:iron_block', glass: 'minecraft:glass', light: 'minecraft:sea_lantern', pillar: 'minecraft:stone_bricks', slab: 'minecraft:stone_slab' },
  chinese: { primary: 'minecraft:white_wool', secondary: 'minecraft:dark_oak_planks', floor: 'minecraft:oak_planks', roof: 'minecraft:dark_oak_stairs', accent: 'minecraft:dark_oak_planks', glass: 'minecraft:glass', light: 'minecraft:lantern', pillar: 'minecraft:dark_oak_log', slab: 'minecraft:oak_slab' },
  medieval: { primary: 'minecraft:stone_bricks', secondary: 'minecraft:spruce_planks', floor: 'minecraft:oak_planks', roof: 'minecraft:spruce_stairs', accent: 'minecraft:spruce_log', glass: 'minecraft:glass', light: 'minecraft:lantern', pillar: 'minecraft:spruce_log', slab: 'minecraft:spruce_slab' },
  scifi: { primary: 'minecraft:iron_block', secondary: 'minecraft:copper_block', floor: 'minecraft:smooth_stone', roof: 'minecraft:iron_block', accent: 'minecraft:sea_lantern', glass: 'minecraft:glass', light: 'minecraft:glowstone', pillar: 'minecraft:copper_block', slab: 'minecraft:stone_slab' },
  japanese: { primary: 'minecraft:oak_planks', secondary: 'minecraft:dark_oak_planks', floor: 'minecraft:birch_planks', roof: 'minecraft:dark_oak_stairs', accent: 'minecraft:birch_planks', glass: 'minecraft:glass', light: 'minecraft:lantern', pillar: 'minecraft:dark_oak_log', slab: 'minecraft:oak_slab' },
  pastoral: { primary: 'minecraft:oak_planks', secondary: 'minecraft:spruce_log', floor: 'minecraft:cobblestone', roof: 'minecraft:oak_stairs', accent: 'minecraft:white_wool', glass: 'minecraft:glass', light: 'minecraft:torch', pillar: 'minecraft:oak_log', slab: 'minecraft:cobblestone_slab' },
  survival: { primary: 'minecraft:cobblestone', secondary: 'minecraft:oak_log', floor: 'minecraft:oak_planks', roof: 'minecraft:oak_stairs', accent: 'minecraft:oak_planks', glass: 'minecraft:glass', light: 'minecraft:torch', pillar: 'minecraft:oak_log', slab: 'minecraft:oak_slab' },
};

const STYLE_META: Record<string, { label: string; keywords: string[] }> = {
  modern: { label: '现代', keywords: ['现代', 'modern', '玻璃幕墙'] },
  chinese: { label: '古风', keywords: ['古风', '中式', '庭院', '古建', 'chinese'] },
  medieval: { label: '中世纪', keywords: ['中世纪', '城堡', '骑士', 'medieval', 'castle'] },
  scifi: { label: '科幻', keywords: ['科幻', '未来', '太空', 'scifi', 'sci-fi'] },
  japanese: { label: '日式', keywords: ['日式', '和风', '日本', 'japanese'] },
  pastoral: { label: '田园', keywords: ['田园', '乡村', '农舍', '农场', 'pastoral'] },
  survival: { label: '生存', keywords: ['生存', '木屋', 'cabin', 'survival'] },
};

const FUNCTION_META: Record<BuildingFunction, { label: string; keywords: string[] }> = {
  house: { label: '普通房屋', keywords: ['房屋', '小屋', 'house', '别墅'] },
  survival_base: { label: '生存基地', keywords: ['生存基地', '基地', '基地', 'shelter', 'base'] },
  mob_farm: { label: '刷怪塔', keywords: ['刷怪塔', '刷怪', 'mob farm', 'mobfarm'] },
  item_sorter: { label: '物品分类站', keywords: ['物品分类', '分类站', '分类器', 'sorter'] },
  farm: { label: '农场', keywords: ['农场', '农田', 'farm', '种植'] },
  warehouse: { label: '仓库', keywords: ['仓库', '储物', 'warehouse', 'storage room'] },
  train_station: { label: '火车站', keywords: ['火车站', '车站', '月台', 'station', 'railway'] },
  redstone_lab: { label: '红石实验室', keywords: ['红石', 'redstone', '实验室'] },
  mod_factory: { label: '模组自动化工厂', keywords: ['熔炉组', '流水线', 'factory', '工厂'] },
};

// 生存模式下可获取性：创造专属方块 → 生存等价物
const SURVIVAL_REPLACEMENTS: Record<string, string> = {
  'minecraft:barrier': 'minecraft:stone_bricks',
  'minecraft:command_block': 'minecraft:redstone_block',
  'minecraft:impulse_command_block': 'minecraft:redstone_block',
  'minecraft:repeating_command_block': 'minecraft:redstone_block',
  'minecraft:chain_command_block': 'minecraft:redstone_block',
  'minecraft:structure_block': 'minecraft:smooth_stone',
  'minecraft:spawner': 'minecraft:cobblestone',
  'minecraft:bedrock': 'minecraft:cobblestone',
  'minecraft:light': 'minecraft:lantern',
  'minecraft:jigsaw': 'minecraft:smooth_stone',
  'minecraft:debug_stick': 'minecraft:stone',
  'minecraft:end_portal_frame': 'minecraft:end_stone_bricks',
  'minecraft:dragon_egg': 'minecraft:stone',
  'minecraft:enchanting_table': 'minecraft:crafting_table',
};

interface Builder {
  palette: PaletteEntry[];
  blocks: Map<string, Block>;
  set(x: number, y: number, z: number, block: string, properties?: Record<string, string>): void;
  box(x0: number, y0: number, z0: number, x1: number, y1: number, z1: number, block: string, properties?: Record<string, string>): void;
  clear(x: number, y: number, z: number): void;
  fill(type: string): void;
  has(x: number, y: number, z: number): boolean;
}

function createBuilder(): Builder {
  const palette: PaletteEntry[] = [];
  const blocks = new Map<string, Block>();
  const key = (x: number, y: number, z: number) => `${x},${y},${z}`;
  return {
    palette,
    blocks,
    set(x, y, z, block, properties) {
      if (x < 0 || y < 0 || z < 0) return;
      blocks.set(key(x, y, z), { x, y, z, block, properties });
      addToPalette(palette, block, properties);
    },
    box(x0, y0, z0, x1, y1, z1, block, properties) {
      const ax = Math.min(x0, x1), bx = Math.max(x0, x1);
      const ay = Math.min(y0, y1), by = Math.max(y0, y1);
      const az = Math.min(z0, z1), bz = Math.max(z0, z1);
      for (let y = ay; y <= by; y++)
        for (let z = az; z <= bz; z++)
          for (let x = ax; x <= bx; x++) this.set(x, y, z, block, properties);
    },
    clear(x, y, z) { blocks.delete(key(x, y, z)); },
    fill(type) {
      for (const b of blocks.values()) { b.block = type; }
    },
    has(x, y, z) { return blocks.has(key(x, y, z)); },
  };
}

export function parseEnhancedSpec(prompt: string, base: EnhancedBuildingSpec): EnhancedBuildingSpec {
  const p = prompt.toLowerCase();
  const next: EnhancedBuildingSpec = { ...base };
  if (p.trim()) {
    for (const [style, meta] of Object.entries(STYLE_META)) {
      if (meta.keywords.some((k) => p.includes(k.toLowerCase()))) {
        next.style = style as BuildingStyle;
        break;
      }
    }
    for (const [fn, meta] of Object.entries(FUNCTION_META)) {
      if (meta.keywords.some((k) => p.includes(k.toLowerCase()))) {
        next.buildingFunction = fn as BuildingFunction;
        break;
      }
    }
    const sizeMatch = p.match(/(\d+)\s*[x×*]\s*(\d+)(?:\s*[x×*]\s*(\d+))?/);
    if (sizeMatch) {
      next.width = Math.max(5, Math.min(48, Number(sizeMatch[1])));
      next.depth = Math.max(5, Math.min(48, Number(sizeMatch[2])));
      if (sizeMatch[3]) next.height = Math.max(4, Math.min(64, Number(sizeMatch[3])));
    }
    const floorsMatch = p.match(/(\d+)\s*[层楼]/);
    if (floorsMatch) next.floors = Math.max(1, Math.min(8, Number(floorsMatch[1])));
    if (/生存友好|生存模式|survival friendly|不用创造方块/.test(p)) next.survivalFriendly = true;
    if (/不要内饰|无内饰/.test(p)) next.includeInterior = false;
    if (/带内饰|有内饰/.test(p)) next.includeInterior = true;
    if (/楼梯/.test(p)) next.withStairs = true;
    if (/带照明|照明/.test(p)) next.includeInterior = true;
    if (/用\s*(create|机械动力|农夫乐事|储物抽屉|更多装饰|模组)/i.test(prompt)) next.useMods = true;
    if (/朝东|面东/.test(p)) next.facing = 0;
    if (/朝南|面南/.test(p)) next.facing = 90;
    if (/朝西|面西/.test(p)) next.facing = 180;
    if (/朝北|面北/.test(p)) next.facing = 270;
  }
  return next;
}

export function generateEnhancedBuilding(input: EnhancedBuildingSpec, prompt: string = input.prompt): LitematicData {
  const s: EnhancedBuildingSpec = parseEnhancedSpec(prompt, input);
  const styleDef = STYLE_PALETTES[s.style] || STYLE_PALETTES.survival;
  const W = Math.max(5, Math.min(48, Math.round(s.width || 15)));
  const D = Math.max(5, Math.min(48, Math.round(s.depth || 12)));
  const H = Math.max(4, Math.min(64, Math.round(s.height || 10)));
  const floors = Math.max(1, Math.min(8, Math.round(s.floors || Math.max(1, Math.floor(H / 4)))));
  const b = createBuilder();
  const fn = s.buildingFunction || 'house';

  // 地基
  b.box(0, 0, 0, W - 1, 0, D - 1, styleDef.floor);
  buildShell(b, styleDef, W, D, H, floors, fn);
  if (s.withStairs === true) buildStairs(b, styleDef, W, D, H, floors);
  if (s.includeInterior) buildInterior(b, styleDef, W, D, H, floors, fn);
  buildFunctionFeatures(b, styleDef, W, D, H, floors, fn, prompt, s.useMods ?? false);
  if (s.survivalFriendly || s.style === 'survival') applySurvivalFriendly(b);

  let blocks = [...b.blocks.values()];
  blocks = rotateBlocks(blocks, s.facing || 0);
  blocks = applySurvivalFriendlyToBlocks(blocks, s.survivalFriendly || s.style === 'survival');
  return finalize(s, styleDef, blocks, W, D, H, floors, fn);
}

function buildShell(
  b: Builder,
  c: typeof STYLE_PALETTES[string],
  W: number, D: number, H: number, floors: number, fn: BuildingFunction,
) {
  const floorH = Math.max(3, Math.floor((H - 1) / floors));
  const totalH = floorH * floors;
  const hasInteriorFloors = floors > 1;

  // 各层外墙 + 楼板
  for (let f = 0; f < floors; f++) {
    const baseY = 1 + f * floorH;
    const topY = baseY + floorH - 1;
    // 楼板
    if (f > 0) b.box(0, baseY - 1, 0, W - 1, baseY - 1, D - 1, c.floor);
    for (let y = baseY; y <= topY; y++) {
      for (let x = 0; x < W; x++) {
        for (let z = 0; z < D; z++) {
          const edgeX = x === 0 || x === W - 1;
          const edgeZ = z === 0 || z === D - 1;
          if (!edgeX && !edgeZ) continue;
          const corner = edgeX && edgeZ;
          const pillar = corner || (edgeX ? z % 4 === 0 : x % 4 === 0);
          if (pillar) b.set(x, y, z, c.pillar);
          else if (y === baseY || y === topY) b.set(x, y, z, c.primary);
          else if (y === baseY + 1 && f === 0 && z === 0 && Math.abs(x - W / 2) <= 1) b.clear(x, y, z); // 门洞
          else b.set(x, y, z, (x + z + y) % 7 === 0 ? c.glass : c.primary);
        }
      }
    }
    // 层内壁柱，让建筑不是纯空心
    if (hasInteriorFloors) {
      for (let k = 4; k < W - 2; k += 6) {
        b.set(k, baseY, Math.floor(D / 2), c.pillar);
        b.set(k, baseY + 1, Math.floor(D / 2), c.pillar);
        b.set(Math.floor(W / 2), baseY, k > D - 2 ? 1 : k % (D - 1), c.pillar);
      }
    }
  }

  // 屋顶
  const roofY = 1 + totalH;
  if (fn === 'mob_farm' || fn === 'farm') {
    // 开放式栅栏顶
    b.box(0, roofY, 0, W - 1, roofY, D - 1, c.secondary);
    for (let x = 0; x < W; x += 4) b.set(x, roofY + 1, 0, c.pillar);
  } else if (s_flatRoof(fn)) {
    b.box(0, roofY, 0, W - 1, roofY, D - 1, c.roof);
    b.box(1, roofY + 1, 1, W - 2, roofY + 1, D - 2, c.secondary);
  } else {
    // 四坡屋顶
    let inset = 0;
    const maxLayers = Math.max(2, Math.floor(Math.min(W, D) / 2) - 1);
    for (let y = roofY; y < roofY + maxLayers && y < H + 6; y++) {
      const x0 = inset, x1 = W - 1 - inset, z0 = inset, z1 = D - 1 - inset;
      if (x0 > x1 || z0 > z1) break;
      for (let x = x0; x <= x1; x++) {
        for (let z = z0; z <= z1; z++) {
          const edge = x === x0 || x === x1 || z === z0 || z === z1;
          if (edge) b.set(x, y, z, c.roof);
          else if (inset === 0 && y === roofY) b.set(x, y, z, c.secondary);
        }
      }
      inset++;
    }
  }
}

function s_flatRoof(fn: BuildingFunction): boolean {
  return fn === 'warehouse' || fn === 'train_station' || fn === 'mod_factory' || fn === 'item_sorter';
}

function buildStairs(b: Builder, c: typeof STYLE_PALETTES[string], W: number, D: number, _H: number, floors: number) {
  if (floors <= 1) return;
  const floorH = Math.max(3, Math.floor((_H - 1) / floors));
  // 沿内墙的直梯，每层错位 1 格防止贯穿
  for (let f = 1; f < floors; f++) {
    const y = 1 + f * floorH - floorH;
    const x = f % 2 === 0 ? 1 : W - 2;
    for (let z = 1; z < Math.min(D - 1, floorH + 1); z++) {
      b.set(x, y, z, c.floor);
    }
    for (let k = 0; k < floorH; k++) {
      b.set(x, y + k, 1, c.slab);
    }
  }
}

function buildInterior(
  b: Builder,
  c: typeof STYLE_PALETTES[string],
  W: number, D: number, _H: number, floors: number, fn: BuildingFunction,
) {
  const floorH = Math.max(3, Math.floor((_H - 1) / floors));
  for (let f = 0; f < floors; f++) {
    const y = 1 + f * floorH;
    // 照明
    for (let x = 2; x < W - 1; x += 4) {
      for (let z = 2; z < D - 1; z += 4) {
        if (!b.has(x, y + 1, z)) b.set(x, y + 1, z, c.light);
      }
    }
    // 家具与功能设施
    const cx = Math.floor(W / 2), cz = Math.floor(D / 2);
    if (f === 0) {
      b.set(cx, y, 1, 'minecraft:crafting_table');
      b.set(cx + 2, y, 1, 'minecraft:furnace');
      b.set(cx + 3, y, 1, 'minecraft:chest');
    }
    if (fn === 'warehouse' || fn === 'survival_base') {
      for (let x = 2; x < W - 2; x += 3) {
        if (!b.has(x, y, 2)) b.set(x, y, 2, 'minecraft:barrel');
      }
      for (let z = 2; z < D - 2; z += 3) {
        if (!b.has(2, y, z)) b.set(2, y, z, 'minecraft:chest');
      }
    }
    if (fn === 'farm' || fn === 'survival_base') {
      if (W >= 7 && D >= 7) {
        for (let x = 2; x < W - 2; x++) {
          for (let z = 3; z < Math.min(D - 2, 6); z++) {
            b.set(x, y, z, 'minecraft:farmland');
            b.set(x, y + 1, z, x % 2 === 0 ? 'minecraft:wheat' : 'minecraft:carrot');
          }
        }
      }
    }
    if (fn === 'redstone_lab') {
      b.set(cx, y, 1, 'minecraft:redstone_block');
      b.set(cx + 1, y, 1, 'minecraft:redstone_lamp');
      b.set(cx - 1, y, 1, 'minecraft:lever');
      b.set(cx, y, 2, 'minecraft:observer');
    }
  }
}

function buildFunctionFeatures(
  b: Builder, c: typeof STYLE_PALETTES[string],
  W: number, D: number, H: number, floors: number,
  fn: BuildingFunction, prompt: string, useMods: boolean,
) {
  const floorH = Math.max(3, Math.floor((H - 1) / floors));
  if (fn === 'mob_farm') {
    // 刷怪塔：内部多层平台 + 中央掉落口
    for (let y = 2; y < H - 2; y += 3) {
      for (let x = 2; x < W - 2; x++) {
        for (let z = 2; z < D - 2; z++) {
          const center = Math.abs(x - W / 2) < 1.5 && Math.abs(z - D / 2) < 1.5;
          if (!center && (x + z) % 3 !== 0) b.set(x, y, z, c.secondary);
        }
      }
    }
    // 顶部漏斗收集
    b.set(Math.floor(W / 2), 1, Math.floor(D / 2), 'minecraft:hopper');
  }
  if (fn === 'item_sorter') {
    const y = 1;
    for (let x = 2; x < Math.min(W - 2, D - 2); x++) {
      b.set(x, y, 2, 'minecraft:hopper');
      b.set(x, y + 1, 2, 'minecraft:chest');
      if (x % 3 === 0) b.set(x, y, 3, 'minecraft:redstone_comparator');
    }
  }
  if (fn === 'train_station') {
    // 月台与铁轨
    for (let x = 1; x < W - 1; x++) {
      b.set(x, 1, 1, 'minecraft:stone_bricks');
      b.set(x, 1, 2, 'minecraft:rail');
      if (x % 6 === 0) b.set(x, 2, 1, c.light);
    }
  }
  if (fn === 'farm') {
    // 开放式农田 + 水渠（从 z=3 开始，避免覆盖室内工作台/箱子）
    for (let x = 1; x < W - 1; x++) {
      for (let z = 3; z < D - 1; z++) {
        if (Math.abs(x - W / 2) < 1) b.set(x, 1, z, 'minecraft:water');
        else if (z % 2 === 0) b.set(x, 1, z, 'minecraft:farmland');
      }
    }
  }
  if (fn === 'mod_factory' || useMods) {
    const mods = matchModsFromPrompt(prompt);
    const useCreate = mods.some((m) => m.mod === 'create') || /create|机械动力/i.test(prompt);
    const useFarmer = mods.some((m) => m.mod === 'farmersdelight') || /农夫乐事|farmersdelight/i.test(prompt);
    const useDrawers = mods.some((m) => m.mod === 'storagedrawers') || /储物抽屉|storagedrawers/i.test(prompt);
    const baseY = 1;
    if (useCreate) {
      const shaft = findModBlock('create', 'machine', 'create:shaft');
      const press = 'create:mechanical_press';
      const basin = 'create:basin';
      b.set(2, baseY, 2, shaft);
      b.set(3, baseY, 2, press);
      b.set(4, baseY, 2, basin);
      b.set(5, baseY, 2, 'create:mechanical_mixer');
      b.set(2, baseY + 1, 2, 'create:gearbox');
      b.set(3, baseY + 1, 2, 'create:belt_connector');
      b.set(6, baseY, 2, 'create:depot');
      b.set(7, baseY, 2, 'create:chute');
    }
    if (useFarmer) {
      b.set(2, baseY, 3, 'farmersdelight:stove');
      b.set(3, baseY, 3, 'farmersdelight:cooking_pot');
      b.set(4, baseY, 3, 'farmersdelight:cutting_board');
      b.set(5, baseY, 3, 'farmersdelight:basket');
      for (let x = 2; x < Math.min(W - 2, 8); x++) b.set(x, baseY, 4, 'minecraft:farmland');
    }
    if (useDrawers) {
      for (let x = 2; x < Math.min(W - 2, 8); x++) {
        b.set(x, baseY + 1, 3, 'storagedrawers:oak_full_drawers_2');
      }
    }
  }
}

function applySurvivalFriendly(b: Builder) {
  for (const block of b.blocks.values()) {
    const rep = SURVIVAL_REPLACEMENTS[block.block];
    if (rep) block.block = rep;
  }
}

function applySurvivalFriendlyToBlocks(blocks: Block[], enabled: boolean): Block[] {
  if (!enabled) return blocks;
  return blocks.map((block) => {
    const rep = SURVIVAL_REPLACEMENTS[block.block];
    return rep ? { ...block, block: rep } : block;
  });
}

export function rotateBlocks(blocks: Block[], facing: number): Block[] {
  return rotateBlocksBy(blocks, facing);
}

/** 统一 90° 旋转（走位数组式，避免多次旋转尺寸错乱） */
export function rotateBlocksBy(blocks: Block[], degrees: number): Block[] {
  const steps = ((Math.round(degrees / 90) % 4) + 4) % 4;
  let current = blocks;
  for (let i = 0; i < steps; i++) {
    let minX = Infinity, minZ = Infinity, maxX = -Infinity, maxZ = -Infinity;
    for (const b of current) {
      minX = Math.min(minX, b.x); maxX = Math.max(maxX, b.x);
      minZ = Math.min(minZ, b.z); maxZ = Math.max(maxZ, b.z);
    }
    const D = maxZ - minZ + 1;
    current = current.map((b) => ({ ...b, x: D - 1 - (b.z - minZ), z: b.x - minX }));
  }
  return current;
}

export function mirrorBlocks(blocks: Block[], axis: 'x' | 'z'): Block[] {
  let minX = Infinity, minZ = Infinity, maxX = -Infinity, maxZ = -Infinity;
  for (const b of blocks) {
    minX = Math.min(minX, b.x); maxX = Math.max(maxX, b.x);
    minZ = Math.min(minZ, b.z); maxZ = Math.max(maxZ, b.z);
  }
  return blocks.map((b) => axis === 'x'
    ? { ...b, x: maxX - (b.x - minX) }
    : { ...b, z: maxZ - (b.z - minZ) });
}

/** 整体拉伸/压缩：scale 分别作用于 x/z/y；返回值自动落回整数网格 */
export function stretchBlocks(blocks: Block[], sx: number, sy: number, sz: number): Block[] {
  const fx = Math.max(0.2, sx), fy = Math.max(0.2, sy), fz = Math.max(0.2, sz);
  const seen = new Set<string>();
  const out: Block[] = [];
  for (const b of blocks) {
    const x = Math.floor(b.x * fx), y = Math.floor(b.y * fy), z = Math.floor(b.z * fz);
    const k = `${x},${y},${z}`;
    if (seen.has(k)) continue;
    seen.add(k);
    out.push({ ...b, x, y, z });
  }
  return out;
}

export function translateBlocks(blocks: Block[], dx: number, dy: number, dz: number): Block[] {
  return blocks.map((b) => ({ ...b, x: b.x + dx, y: b.y + dy, z: b.z + dz }));
}

export function buildingToBlocks(data: LitematicData): Block[] {
  return data.blocks.map((b) => ({
    x: b.x, y: b.y, z: b.z,
    block: data.palette[b.paletteIndex]?.name || 'minecraft:stone',
    properties: b.properties || data.palette[b.paletteIndex]?.properties,
  }));
}

export function blocksToLitematicData(
  blocks: Block[], name: string, description = '', author = '方界 MC Studio',
): LitematicData {
  let maxX = 0, maxY = 0, maxZ = 0;
  for (const b of blocks) {
    maxX = Math.max(maxX, b.x); maxY = Math.max(maxY, b.y); maxZ = Math.max(maxZ, b.z);
  }
  const palette: PaletteEntry[] = [];
  const saved = blocks.map((b) => {
    const key = b.properties ? `${b.block}|${JSON.stringify(b.properties)}` : b.block;
    let idx = palette.findIndex((p) => (p.properties ? `${p.name}|${JSON.stringify(p.properties)}` : p.name) === key);
    if (idx < 0) {
      palette.push({ name: b.block, properties: b.properties });
      idx = palette.length - 1;
    }
    return { x: b.x, y: b.y, z: b.z, paletteIndex: idx };
  });
  return {
    name, description, author, version: 6,
    sizeX: Math.max(1, maxX + 1), sizeY: Math.max(1, maxY + 1), sizeZ: Math.max(1, maxZ + 1),
    minX: 0, minY: 0, minZ: 0, palette, blocks: saved, region: {},
  };
}

function finalize(
  s: EnhancedBuildingSpec, c: typeof STYLE_PALETTES[string],
  blocks: Block[], W: number, _D: number, H: number, floors: number, fn: BuildingFunction,
): LitematicData {
  let maxX = 0, maxY = 0, maxZ = 0;
  for (const b of blocks) {
    maxX = Math.max(maxX, b.x); maxY = Math.max(maxY, b.y); maxZ = Math.max(maxZ, b.z);
  }
  const sizeX = Math.max(W, maxX + 1), sizeY = Math.max(H, maxY + 1), sizeZ = Math.max(_D, maxZ + 1);
  const palette: PaletteEntry[] = [];
  for (const b of blocks) addToPalette(palette, b.block, b.properties);
  const saved = blocks.map((b) => {
    const key = b.properties ? `${b.block}|${JSON.stringify(b.properties)}` : b.block;
    const idx = palette.findIndex((p) => (p.properties ? `${p.name}|${JSON.stringify(p.properties)}` : p.name) === key);
    return { x: b.x, y: b.y, z: b.z, paletteIndex: idx >= 0 ? idx : 0 };
  });
  const styleLabel = STYLE_META[s.style]?.label || s.style;
  const fnLabel = FUNCTION_META[fn]?.label || '建筑';
  const description = s.prompt?.trim() || `${styleLabel}风格 · ${fnLabel} · ${floors} 层 · ${sizeX}×${sizeZ}`;
  return {
    name: s.name, description, author: '方界 MC Studio', version: 6,
    sizeX, sizeY, sizeZ, minX: 0, minY: 0, minZ: 0, palette, blocks: saved, region: {},
  };
}

export { STYLE_META, FUNCTION_META };
