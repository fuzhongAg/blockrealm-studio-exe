// 红石机关与命令校验：模板库（10+ 常用机关）、信号/连通性检查、命令语法与版本兼容检查。
// 全部为纯函数，前端本地计算；不模拟游戏内真实 tick，只做结构层面的静态校验。

import type { CommandVoxel } from '../types';

export interface RedstoneTemplate {
  id: string;
  name: string;
  description: string;
  keywords: string[];
  size: { x: number; y: number; z: number };
  blocks: { x: number; y: number; z: number; block: string; meta?: Record<string, string | number> }[];
  /** 可通电的输入源坐标，用于信号模拟 */
  input?: { x: number; y: number; z: number };
}

const R = 'minecraft:redstone_wire';
const RT = 'minecraft:redstone_torch';
const REP = 'minecraft:redstone_repeater';
const CMP = 'minecraft:redstone_comparator';
const PISTON = 'minecraft:piston';
const SPISTON = 'minecraft:sticky_piston';

function line(
  from: [number, number, number], to: [number, number, number], block: string,
): { x: number; y: number; z: number; block: string }[] {
  const out: { x: number; y: number; z: number; block: string }[] = [];
  const dx = Math.sign(to[0] - from[0]);
  const dy = Math.sign(to[1] - from[1]);
  const dz = Math.sign(to[2] - from[2]);
  let x = from[0], y = from[1], z = from[2];
  let guard = 0;
  while (guard++ < 200) {
    out.push({ x, y, z, block });
    if (x === to[0] && y === to[1] && z === to[2]) break;
    x += dx; y += dy; z += dz;
  }
  return out;
}

export const REDSTONE_TEMPLATES: RedstoneTemplate[] = [
  {
    id: 'piston_door_2x2', name: '2×2 活塞自动门', description: '拉杆控制两侧粘性活塞推动 2×2 门板',
    keywords: ['2x2', '2×2', '活塞', '自动门', 'piston'],
    size: { x: 6, y: 4, z: 5 },
    blocks: [
      { x: 1, y: 1, z: 2, block: 'minecraft:lever', meta: { powered: 0 } },
      ...line([1, 1, 1], [4, 1, 1], R),
      ...line([4, 1, 1], [4, 1, 3], R),
      { x: 2, y: 1, z: 2, block: REP, meta: { delay: 1, facing: 'east' } },
      { x: 2, y: 2, z: 2, block: SPISTON, meta: { facing: 'up' } },
      { x: 3, y: 2, z: 2, block: SPISTON, meta: { facing: 'up' } },
      { x: 2, y: 1, z: 3, block: SPISTON, meta: { facing: 'up' } },
      { x: 3, y: 1, z: 3, block: SPISTON, meta: { facing: 'up' } },
      { x: 2, y: 2, z: 1, block: 'minecraft:smooth_stone' },
      { x: 3, y: 2, z: 1, block: 'minecraft:smooth_stone' },
    ],
    input: { x: 1, y: 1, z: 2 },
  },
  {
    id: 'iron_door_switch', name: '铁门按钮自动开关', description: '按钮触发中继器延时开门',
    keywords: ['铁门', '按钮', '自动门', '门'],
    size: { x: 5, y: 3, z: 4 },
    blocks: [
      { x: 0, y: 1, z: 1, block: 'minecraft:stone_button', meta: { powered: 0 } },
      ...line([1, 1, 1], [2, 1, 1], R),
      { x: 3, y: 1, z: 1, block: REP, meta: { delay: 2, facing: 'east' } },
      { x: 3, y: 1, z: 2, block: 'minecraft:iron_door', meta: { powered: 0 } },
      { x: 3, y: 2, z: 2, block: 'minecraft:iron_door', meta: { half: 'upper' } },
    ],
    input: { x: 0, y: 1, z: 1 },
  },
  {
    id: 'code_lock_4', name: '4 位数字密码锁', description: '比较器检测四个拉杆的组合信号',
    keywords: ['密码', '密码锁', '4位', 'lock'],
    size: { x: 8, y: 2, z: 4 },
    blocks: [
      { x: 0, y: 1, z: 0, block: 'minecraft:lever' },
      { x: 0, y: 1, z: 1, block: 'minecraft:lever' },
      { x: 0, y: 1, z: 2, block: 'minecraft:lever' },
      { x: 0, y: 1, z: 3, block: 'minecraft:lever' },
      ...line([1, 1, 0], [4, 1, 0], R),
      ...line([1, 1, 1], [4, 1, 1], R),
      ...line([1, 1, 2], [4, 1, 2], R),
      ...line([1, 1, 3], [4, 1, 3], R),
      { x: 5, y: 1, z: 0, block: CMP, meta: { signal_strength: 15 } },
      { x: 5, y: 1, z: 2, block: CMP, meta: { signal_strength: 12 } },
      ...line([6, 1, 0], [6, 1, 2], R),
      { x: 7, y: 1, z: 1, block: 'minecraft:iron_door' },
    ],
    input: { x: 0, y: 1, z: 0 },
  },
  {
    id: 'item_sorter', name: '物品分类器', description: '漏斗+比较器组成的单品分类装置',
    keywords: ['分类', '物品分类', 'sorter'],
    size: { x: 5, y: 3, z: 3 },
    blocks: [
      { x: 0, y: 2, z: 1, block: 'minecraft:hopper', meta: { facing: 'east' } },
      { x: 1, y: 2, z: 1, block: 'minecraft:hopper', meta: { facing: 'east' } },
      { x: 2, y: 2, z: 1, block: 'minecraft:hopper', meta: { facing: 'east' } },
      { x: 3, y: 2, z: 1, block: 'minecraft:hopper', meta: { facing: 'east' } },
      { x: 2, y: 1, z: 0, block: CMP, meta: { signal_strength: 15 } },
      { x: 3, y: 1, z: 0, block: REP, meta: { delay: 1 } },
      ...line([1, 1, 0], [1, 1, 1], R),
      { x: 1, y: 1, z: 2, block: 'minecraft:redstone_torch' },
      { x: 0, y: 1, z: 2, block: RT },
      { x: 0, y: 0, z: 1, block: 'minecraft:chest' },
    ],
  },
  {
    id: 'daylight_lamp', name: '昼夜感应灯火系统', description: '阳光探测器通过红石火把反相点亮灯',
    keywords: ['昼夜', '阳光', '感应', '灯', 'daylight'],
    size: { x: 5, y: 3, z: 2 },
    blocks: [
      { x: 0, y: 1, z: 0, block: 'minecraft:daylight_detector' },
      ...line([0, 1, 1], [2, 1, 1], R),
      { x: 2, y: 1, z: 0, block: RT },
      { x: 3, y: 2, z: 0, block: 'minecraft:lantern' },
      { x: 3, y: 2, z: 1, block: 'minecraft:lantern' },
      { x: 4, y: 2, z: 0, block: 'minecraft:lantern' },
      { x: 4, y: 2, z: 1, block: 'minecraft:lantern' },
    ],
    input: { x: 0, y: 1, z: 0 },
  },
  {
    id: 'cobblestone_gen', name: '刷石机', description: '岩浆与水交汇处生成圆石，活塞推出',
    keywords: ['刷石', '刷石机', 'cobblestone', 'generator'],
    size: { x: 5, y: 4, z: 3 },
    blocks: [
      { x: 0, y: 1, z: 1, block: 'minecraft:lava' },
      { x: 1, y: 1, z: 1, block: 'minecraft:water' },
      { x: 2, y: 1, z: 1, block: PISTON, meta: { facing: 'west' } },
      { x: 3, y: 1, z: 1, block: 'minecraft:observer', meta: { facing: 'west' } },
      { x: 4, y: 1, z: 1, block: RT },
      { x: 2, y: 2, z: 1, block: 'minecraft:smooth_stone' },
      { x: 3, y: 2, z: 1, block: 'minecraft:smooth_stone' },
      { x: 1, y: 2, z: 1, block: 'minecraft:glass' },
    ],
    input: { x: 3, y: 1, z: 1 },
  },
  {
    id: 'furnace_array', name: '熔炉组', description: '成排熔炉配合漏斗与红石比较器',
    keywords: ['熔炉', '熔炉组', 'furnace', 'smelt'],
    size: { x: 8, y: 4, z: 4 },
    blocks: [
      { x: 1, y: 2, z: 1, block: 'minecraft:furnace' },
      { x: 2, y: 2, z: 1, block: 'minecraft:furnace' },
      { x: 3, y: 2, z: 1, block: 'minecraft:furnace' },
      { x: 4, y: 2, z: 1, block: 'minecraft:furnace' },
      { x: 1, y: 3, z: 1, block: 'minecraft:hopper' },
      { x: 2, y: 3, z: 1, block: 'minecraft:hopper' },
      { x: 3, y: 3, z: 1, block: 'minecraft:hopper' },
      { x: 4, y: 3, z: 1, block: 'minecraft:hopper' },
      { x: 1, y: 1, z: 1, block: 'minecraft:hopper' },
      { x: 2, y: 1, z: 1, block: 'minecraft:hopper' },
      { x: 3, y: 1, z: 1, block: 'minecraft:hopper' },
      { x: 4, y: 1, z: 1, block: 'minecraft:hopper' },
      { x: 5, y: 1, z: 2, block: 'minecraft:chest' },
      { x: 1, y: 1, z: 3, block: 'minecraft:chest' },
      ...line([0, 1, 1], [0, 1, 2], R),
      { x: 0, y: 1, z: 2, block: 'minecraft:lever' },
      { x: 5, y: 2, z: 2, block: CMP },
      { x: 6, y: 2, z: 2, block: REP, meta: { delay: 1 } },
    ],
    input: { x: 0, y: 1, z: 2 },
  },
  {
    id: 'elevator', name: '简易电梯', description: '灵魂沙+水柱组成的气泡电梯（向上）',
    keywords: ['电梯', '升降', 'elevator', '气泡'],
    size: { x: 4, y: 12, z: 4 },
    blocks: [
      { x: 1, y: 0, z: 1, block: 'minecraft:soul_sand' },
      { x: 1, y: 1, z: 1, block: 'minecraft:water' },
      { x: 1, y: 2, z: 1, block: 'minecraft:water' },
      { x: 1, y: 3, z: 1, block: 'minecraft:water' },
      { x: 1, y: 4, z: 1, block: 'minecraft:water' },
      { x: 1, y: 5, z: 1, block: 'minecraft:water' },
      { x: 1, y: 6, z: 1, block: 'minecraft:water' },
      { x: 1, y: 7, z: 1, block: 'minecraft:water' },
      { x: 1, y: 8, z: 1, block: 'minecraft:water' },
      { x: 1, y: 9, z: 1, block: 'minecraft:water' },
      ...line([0, 10, 0], [2, 10, 0], 'minecraft:glass'),
      { x: 1, y: 10, z: 0, block: 'minecraft:iron_block' },
      { x: 2, y: 10, z: 0, block: 'minecraft:glass' },
    ],
    input: { x: 1, y: 5, z: 1 },
  },
  {
    id: 'hidden_door_2x1', name: '2×1 隐藏活塞门', description: '单个粘性活塞侧推隐藏门板',
    keywords: ['隐藏门', '隐形门', 'secret'],
    size: { x: 5, y: 3, z: 3 },
    blocks: [
      { x: 0, y: 1, z: 1, block: 'minecraft:stone_button' },
      ...line([1, 1, 1], [2, 1, 1], R),
      { x: 3, y: 1, z: 1, block: SPISTON, meta: { facing: 'up' } },
      { x: 3, y: 2, z: 1, block: 'minecraft:smooth_stone' },
      { x: 0, y: 2, z: 0, block: 'minecraft:stone_bricks' },
      { x: 0, y: 2, z: 2, block: 'minecraft:stone_bricks' },
    ],
    input: { x: 0, y: 1, z: 1 },
  },
  {
    id: 'tnt_cannon', name: 'TNT 发射器', description: '拉杆触发脉冲点亮红石引爆炸药',
    keywords: ['tnt', '炸药', '发射器', '火炮'],
    size: { x: 5, y: 3, z: 3 },
    blocks: [
      { x: 0, y: 1, z: 1, block: 'minecraft:lever' },
      ...line([1, 1, 1], [2, 1, 1], R),
      { x: 3, y: 1, z: 1, block: 'minecraft:dispenser', meta: { facing: 'east' } },
      { x: 4, y: 1, z: 1, block: 'minecraft:tnt' },
      { x: 3, y: 2, z: 1, block: 'minecraft:stone' },
    ],
    input: { x: 0, y: 1, z: 1 },
  },
  {
    id: 'iron_door_lock', name: '拉杆密码门（2 拉杆）', description: '两个拉杆同时通电才开门',
    keywords: ['密码门', '双拉杆', '组合锁'],
    size: { x: 6, y: 3, z: 4 },
    blocks: [
      { x: 0, y: 1, z: 0, block: 'minecraft:lever' },
      { x: 0, y: 1, z: 2, block: 'minecraft:lever' },
      ...line([1, 1, 0], [2, 1, 0], R),
      ...line([1, 1, 2], [2, 1, 2], R),
      { x: 3, y: 1, z: 0, block: RT },
      { x: 3, y: 1, z: 2, block: RT },
      ...line([4, 1, 0], [4, 1, 2], R),
      { x: 5, y: 1, z: 1, block: 'minecraft:iron_door', meta: { powered: 0 } },
    ],
    input: { x: 0, y: 1, z: 0 },
  },
];

export function matchRedstoneTemplates(text: string): RedstoneTemplate[] {
  const p = text.toLowerCase();
  if (!p.trim()) return [];
  const scored = REDSTONE_TEMPLATES.map((t) => {
    const score = t.keywords.filter((k) => p.includes(k.toLowerCase())).length;
    return { t, score };
  }).filter((x) => x.score > 0).sort((a, b) => b.score - a.score);
  return scored.map((x) => x.t);
}

export function buildRedstoneTemplate(template: RedstoneTemplate, originX = 0, originY = 0, originZ = 0): { litematic: import('./litematic').LitematicData; blocks: { x: number; y: number; z: number; block: string; meta?: Record<string, string | number> }[] } {
  const blocks = template.blocks.map((b) => ({ ...b, x: b.x + originX, y: b.y + originY, z: b.z + originZ }));
  return {
    blocks,
    litematic: blocksToLitematic(blocks, template.size, template.name),
  };
}

function blocksToLitematic(
  blocks: { x: number; y: number; z: number; block: string; meta?: Record<string, string | number> }[],
  size: { x: number; y: number; z: number }, name: string,
): import('./litematic').LitematicData {
  const palette: import('./litematic').PaletteEntry[] = [];
  const saved: import('./litematic').SavedBlock[] = [];
  for (const b of blocks) {
    const props: Record<string, string> | undefined = b.meta
      ? Object.fromEntries(Object.entries(b.meta).map(([k, v]) => [k, String(v)])) : undefined;
    let idx = palette.findIndex((p) => p.name === b.block && JSON.stringify(p.properties || null) === JSON.stringify(props || null));
    if (idx < 0) { palette.push({ name: b.block, properties: props }); idx = palette.length - 1; }
    saved.push({ x: b.x, y: b.y, z: b.z, paletteIndex: idx });
  }
  return {
    name, description: `红石机关 · ${name}`, author: '方界 MC Studio', version: 6,
    sizeX: size.x, sizeY: size.y, sizeZ: size.z, minX: 0, minY: 0, minZ: 0,
    palette, blocks: saved, region: {},
  };
}

// ---------------- 信号模拟与校验 ----------------

export interface RedstoneIssue {
  severity: 'error' | 'warning';
  code: string;
  message: string;
  position?: { x: number; y: number; z: number };
  /** 对应命令方块的行号（从 1 开始） */
  line?: number;
}

const REDSTONE_SOURCES = new Set([
  'minecraft:redstone_block', 'minecraft:daylight_detector', 'minecraft:redstone_torch',
  'minecraft:lever', 'minecraft:stone_button', 'minecraft:stone_pressure_plate',
  'minecraft:observer', 'minecraft:target',
]);

const REDSTONE_SINKS = new Set([
  'minecraft:piston', 'minecraft:sticky_piston', 'minecraft:dispenser', 'minecraft:dropper',
  'minecraft:redstone_lamp', 'minecraft:iron_door', 'minecraft:command_block',
  'minecraft:impulse_command_block', 'minecraft:chain_command_block', 'minecraft:repeating_command_block',
  'minecraft:iron_trapdoor', 'minecraft:note_block',
]);

const CONDUCTORS = new Set([
  R, RT, REP, CMP, 'minecraft:observer', 'minecraft:redstone_block', 'minecraft:redstone_lamp',
]);

export interface RedstoneBlock {
  x: number; y: number; z: number; block: string;
  meta?: Record<string, string | number>;
}

export interface SignalResult {
  /** 每个红石元件的信号强度 0-15 */
  strength: Map<string, number>;
  activeSet: Set<string>;
}

const key = (x: number, y: number, z: number) => `${x},${y},${z}`;

/** 从输入源出发做广度传播，衰减 1/格；最大 15。仅用于可视化与结构检查。 */
export function simulateRedstone(blocks: RedstoneBlock[], input?: { x: number; y: number; z: number }): SignalResult {
  const map = new Map<string, RedstoneBlock>();
  for (const b of blocks) map.set(key(b.x, b.y, b.z), b);
  const strength = new Map<string, number>();
  const queue: { x: number; y: number; z: number; s: number }[] = [];
  for (const b of blocks) {
    const isSource = (input && key(b.x, b.y, b.z) === key(input.x, input.y, input.z))
      || (REDSTONE_SOURCES.has(b.block) && b.block !== 'minecraft:redstone_torch')
      || (b.meta && Number(b.meta['powered'] ?? 0) > 0);
    if (isSource) {
      const s = 15;
      const k = key(b.x, b.y, b.z);
      if ((strength.get(k) || 0) < s) { strength.set(k, s); queue.push({ x: b.x, y: b.y, z: b.z, s }); }
    }
  }
  if (!input) {
    // 没有显式输入时，把拉杆/按钮也当作触发源，便于可视化预览
    for (const b of blocks) {
      if (b.block === 'minecraft:lever' || b.block === 'minecraft:stone_button' || b.block === 'minecraft:stone_pressure_plate') {
        const k = key(b.x, b.y, b.z);
        if ((strength.get(k) || 0) < 15) { strength.set(k, 15); queue.push({ x: b.x, y: b.y, z: b.z, s: 15 }); }
      }
    }
  }
  const dirs: [number, number, number][] = [[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]];
  let head = 0;
  while (head < queue.length) {
    const cur = queue[head++];
    if (cur.s <= 1) continue;
    const curBlock = map.get(key(cur.x, cur.y, cur.z));
    if (!curBlock) continue;
    // 中继器会满信号输出，比较器衰减 1
    let next = cur.s - 1;
    if (curBlock.block === REP) next = 15;
    if (curBlock.block === CMP) next = cur.s - 1;
    for (const [dx, dy, dz] of dirs) {
      const nx = cur.x + dx, ny = cur.y + dy, nz = cur.z + dz;
      const nb = map.get(key(nx, ny, nz));
      const isWireLike = nb && (CONDUCTORS.has(nb.block) || REDSTONE_SINKS.has(nb.block));
      if (!isWireLike) continue;
      const nk = key(nx, ny, nz);
      if ((strength.get(nk) || 0) < next) {
        strength.set(nk, next);
        queue.push({ x: nx, y: ny, z: nz, s: next });
      }
    }
  }
  const activeSet = new Set([...strength.entries()].filter(([, s]) => s > 0).map(([k]) => k));
  return { strength, activeSet };
}

export function validateRedstone(blocks: RedstoneBlock[], commands: CommandVoxel[] = [], version = '1.21.1'): RedstoneIssue[] {
  const issues: RedstoneIssue[] = [];
  const map = new Map<string, RedstoneBlock>();
  for (const b of blocks) map.set(key(b.x, b.y, b.z), b);

  // 1. 连通性：每个输入源所在的连通分量是否到达活塞/门/命令方块/灯等输出
  const outputs = blocks.filter((b) => REDSTONE_SINKS.has(b.block) || b.block.includes('command_block'));
  if (outputs.length > 0) {
    for (const out of outputs) {
      const sim = simulateRedstone(blocks, { x: out.x, y: out.y, z: out.z });
      // 自输出点反向看能否连到任一源（拉杆/按钮/中继器/比较器）
      if (!sim.activeSet.has(key(out.x, out.y, out.z))) {
        const near = blocks.some((b) => CONDUCTORS.has(b.block) && Math.abs(b.x - out.x) + Math.abs(b.y - out.y) + Math.abs(b.z - out.z) === 1);
        if (!near) {
          issues.push({ severity: 'warning', code: 'ISOLATED_OUTPUT', message: `${out.block.replace('minecraft:', '')} 附近没有红石元件连接`, position: { x: out.x, y: out.y, z: out.z } });
        }
      }
    }
  }

  // 2. 红石线悬空无相邻元件
  for (const b of blocks) {
    if (b.block !== R) continue;
    const neighbors = [[1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1], [0, 1, 0], [0, -1, 0]]
      .map(([dx, dy, dz]) => map.get(key(b.x + dx, b.y + dy, b.z + dz)));
    const connected = neighbors.some((n) => n && (CONDUCTORS.has(n.block) || REDSTONE_SINKS.has(n.block) || REDSTONE_SOURCES.has(n.block)));
    if (!connected) {
      issues.push({ severity: 'warning', code: 'FLOATING_WIRE', message: '红石线孤立，未连接任何元件', position: { x: b.x, y: b.y, z: b.z } });
    }
  }

  // 3. 活塞朝向缺失
  for (const b of blocks) {
    if ((b.block === PISTON || b.block === SPISTON) && !(b.meta && b.meta['facing'])) {
      issues.push({ severity: 'warning', code: 'PISTON_NO_DIRECTION', message: '活塞缺少 facing 朝向状态', position: { x: b.x, y: b.y, z: b.z } });
    }
  }

  // 4. 中继器/比较器延迟合理性
  for (const b of blocks) {
    if (b.block === REP) {
      const d = Number(b.meta?.['delay'] ?? 1);
      if (!Number.isInteger(d) || d < 1 || d > 4) {
        issues.push({ severity: 'error', code: 'REPEATER_DELAY', message: `中继器 delay=${d} 超出 1-4`, position: { x: b.x, y: b.y, z: b.z } });
      }
    }
  }

  // 5. 死循环风险：循环命令方块指向自己或链式回环（基于坐标相邻关系近似）
  const repeatBlocks = commands.filter((c) => c.commandKind === 'repeat');
  for (const c of repeatBlocks) {
    if (/\/tp\s+@s\s+~?\s*~/i.test(c.command) || /execute.*run\s+tp/i.test(c.command)) {
      // 仅提示，不视为错误
      issues.push({ severity: 'warning', code: 'POSSIBLE_LOOP', message: '循环命令方块包含传送类指令，注意信号自触发循环', line: commands.indexOf(c) + 1 });
    }
  }

  // 6. 命令语法与版本兼容
  issues.push(...validateCommands(commands, version));

  return issues;
}

// ---------------- 命令校验 ----------------

const COMMAND_IDS = new Set([
  'say', 'tell', 'tellraw', 'msg', 'title', 'subtitle', 'actionbar', 'give', 'tp', 'teleport',
  'setblock', 'fill', 'clone', 'summon', 'kill', 'effect', 'gamerule', 'weather', 'time', 'difficulty',
  'gamemode', 'defaultgamemode', 'experience', 'xp', 'clear', 'enchant', 'particle', 'playsound',
  'function', 'execute', 'scoreboard', 'tag', 'team', 'locate', 'spawnpoint', 'setworldspawn',
  'worldborder', 'bossbar', 'attribute', 'data', 'item', 'place', 'setblock', 'schedule',
  'tick', 'damage', 'ride', 'loot', 'recipe', 'advancement', 'whitelist', 'ban', 'op', 'deop',
  'kick', 'pardon', 'stop', 'reload', 'save-all', 'seed', 'list', 'help', 'trigger', 'return',
  'fillbiome', 'forceload', 'jfr', 'perf', 'me', 'publish', 'random', 'transfer', 'warden_spawn_tracker',
]);

const SELECTOR_RE = /@[aeprs](\[[^\]]*\])?/g;
const COORD_RE = /(~?\^?-?\d*\.?\d+)\s+(~?\^?-?\d*\.?\d+)\s+(~?\^?-?\d*\.?\d+)/;

export interface CommandIssue {
  severity: 'error' | 'warning';
  code: string;
  message: string;
  line?: number;
}

/** 检查一条命令；返回问题列表。lineNo 为从 1 开始的行号。 */
export function validateCommandSyntax(command: string, version = '1.21.1', lineNo?: number): CommandIssue[] {
  const issues: CommandIssue[] = [];
  const text = command.trim();
  if (!text) {
    return []; // 空命令方块允许存在
  }
  const withoutSlash = text.replace(/^\//, '');
  const parts = withoutSlash.split(/\s+/);
  const root = parts[0].toLowerCase();

  if (!/^[a-z_]+$/.test(root)) {
    issues.push({ severity: 'error', code: 'INVALID_COMMAND', message: `无法识别的命令：${parts[0]}`, line: lineNo });
    return issues;
  }
  if (!COMMAND_IDS.has(root)) {
    issues.push({ severity: 'error', code: 'UNKNOWN_COMMAND', message: `未知命令 /${root}`, line: lineNo });
    return issues;
  }
  // 以 / 开头但根命令不合法（如 /notacommand）：直接按未知命令报错

  // 目标选择器检查
  const selectors = withoutSlash.match(SELECTOR_RE) || [];
  for (const sel of selectors) {
    const args = sel.slice(2).replace(/^\[|\]$/g, '');
    if (args) {
      for (const pair of args.split(',')) {
        const eq = pair.indexOf('=');
        if (eq <= 0) {
          issues.push({ severity: 'error', code: 'BAD_SELECTOR', message: `选择器参数不合法：${pair}`, line: lineNo });
        } else {
          const keyName = pair.slice(0, eq).trim();
          if (!/^[a-z_]+$/.test(keyName)) {
            issues.push({ severity: 'error', code: 'BAD_SELECTOR', message: `选择器参数名不合法：${keyName}`, line: lineNo });
          }
        }
      }
    }
  }

  // 简单参数数量检查
  const minArgs: Record<string, number> = {
    say: 1, tell: 2, msg: 2, give: 2, tp: 2, teleport: 2, setblock: 4, fill: 7, clone: 6,
    summon: 1, kill: 0, effect: 2, gamerule: 2, weather: 2, time: 1, difficulty: 1,
    gamemode: 1, clear: 0, enchant: 2, particle: 3, playsound: 1, tag: 2, spawnpoint: 0,
    setworldspawn: 0, title: 3, tellraw: 2, xp: 2, experience: 2, stop: 0, reload: 0,
  };
  if (minArgs[root] !== undefined) {
    // 含空格前缀的命令（如 tellraw 的 JSON）按原文参数计算
    const argCount = parts.length - 1;
    if (argCount < minArgs[root]) {
      issues.push({ severity: 'error', code: 'MISSING_ARGS', message: `/${root} 缺少参数（至少 ${minArgs[root]} 个）`, line: lineNo });
    }
  }

  // 坐标合法性：fill/setblock/tp 需要坐标
  if (['setblock', 'fill', 'clone', 'tp', 'teleport', 'summon'].includes(root)) {
    const coordSource = withoutSlash;
    const coordMatch = coordSource.match(COORD_RE);
    if ((root === 'setblock' || root === 'fill') && !coordMatch) {
      issues.push({ severity: 'error', code: 'MISSING_COORDS', message: `/${root} 缺少坐标`, line: lineNo });
    }
    if (coordMatch) {
      for (const c of [coordMatch[1], coordMatch[2], coordMatch[3]]) {
        if (!/^(~|\^)?-?\d*\.?\d*$/.test(c)) {
          issues.push({ severity: 'error', code: 'BAD_COORD', message: `坐标格式不合法：${c}`, line: lineNo });
        }
      }
    } else if ((root === 'tp' || root === 'teleport') && parts.length >= 5) {
      // 形如 tp @p abc def ghi：取最后三个参数作为坐标并检查
      const tail = parts.slice(-3);
      if (tail.some((c) => !/^(~|\^)?-?\d*\.?\d*$/.test(c))) {
        issues.push({ severity: 'error', code: 'BAD_COORD', message: `坐标格式不合法：${tail.join(' ')}`, line: lineNo });
      }
    }
  }

  // 版本支持表：只列出版本差异明确的项
  if (version === '1.16.5' && root === 'fillbiome') {
    issues.push({ severity: 'error', code: 'VERSION_UNSUPPORTED', message: 'fillbiome 需要 1.19+', line: lineNo });
  }
  if ((version === '1.16.5' || version === '1.18.2') && root === 'random') {
    issues.push({ severity: 'warning', code: 'VERSION_UNSUPPORTED', message: '/random 需要 1.20.2+', line: lineNo });
  }
  if (version === '1.16.5' && root === 'tick') {
    issues.push({ severity: 'warning', code: 'VERSION_UNSUPPORTED', message: '/tick 需要 1.20.2+', line: lineNo });
  }
  if (version === '1.21.1' && root === 'give' && /\b(id|Count)\b/.test(text)) {
    issues.push({ severity: 'warning', code: 'VERSION_SYNTAX', message: '1.20.5+ 的 give 使用物品组件语法，旧 NBT 写法可能无效', line: lineNo });
  }

  return issues;
}

export function validateCommands(commands: Pick<CommandVoxel, 'command' | 'commandKind' | 'conditional'>[], version = '1.21.1'): RedstoneIssue[] {
  const issues: RedstoneIssue[] = [];
  commands.forEach((cmd, i) => {
    const line = i + 1;
    for (const issue of validateCommandSyntax(cmd.command, version, line)) {
      issues.push({ ...issue, line });
    }
  });
  return issues;
}

// ---------------- 版本兼容报告 ----------------

export interface CompatReport {
  mcVersion: string;
  supported: boolean;
  issues: { block: string; reason: string; suggestion: string; severity?: 'error' | 'warning' }[];
}

const VERSION_BLOCK_TABLE: { min: string; blocks: string[]; note: string; suggestion: string }[] = [
  { min: '1.20.1', blocks: ['minecraft:cherry_planks', 'minecraft:cherry_log', 'minecraft:cherry_stairs'], note: '樱花木系列需要 1.20+', suggestion: '替换为 minecraft:oak_planks / oak_log / oak_stairs' },
  { min: '1.19.2', blocks: ['minecraft:mangrove_planks', 'minecraft:mangrove_log'], note: '红树木系列需要 1.19+', suggestion: '替换为 minecraft:spruce_planks' },
  { min: '1.20.1', blocks: ['minecraft:calcite', 'minecraft:tuff'], note: '凝灰岩/方解石在较早版本不存在', suggestion: '替换为 minecraft:stone' },
];

function compareVersion(a: string, b: string): number {
  const pa = a.split('.').map(Number);
  const pb = b.split('.').map(Number);
  for (let i = 0; i < 3; i++) {
    if ((pa[i] || 0) !== (pb[i] || 0)) return (pa[i] || 0) - (pb[i] || 0);
  }
  return 0;
}

export function buildCompatReport(
  blockIds: string[],
  commands: Pick<CommandVoxel, 'command'>[],
  version: string,
): CompatReport {
  const unique = [...new Set(blockIds)];
  const issues: CompatReport['issues'] = [];
  for (const rule of VERSION_BLOCK_TABLE) {
    if (compareVersion(version, rule.min) < 0) {
      for (const b of unique) {
        if (rule.blocks.includes(b)) issues.push({ block: b, reason: rule.note, suggestion: rule.suggestion, severity: 'error' });
      }
    }
  }
  // 模组方块提示
  for (const b of unique) {
    if (b.includes(':') && !b.startsWith('minecraft:')) {
      const mod = b.split(':')[0];
      if (!unique.some((x) => x.startsWith('minecraft:'))) {
        issues.push({ block: b, reason: `来自模组 ${mod}`, suggestion: `请确认已安装对应版本模组，否则方块会显示为缺失`, severity: 'warning' });
      }
    }
  }
  for (const c of commands) {
    for (const i of validateCommandSyntax(c.command, version)) {
      if (i.code.startsWith('VERSION_')) {
        issues.push({ block: `/${c.command.split(/\s+/)[0].replace(/^\//, '')}`, reason: i.message, suggestion: '升级 Minecraft 版本或替换等价命令', severity: i.severity });
      }
    }
  }
  return {
    mcVersion: version,
    supported: issues.every((i) => i.severity !== 'error'),
    issues,
  };
}
