// 批量编辑：自然语言替换、正则替换、分类替换、风格转换、区域操作。
// 纯函数，输入输出均为方块数组，直接适配现有 LitematicData / 预览 / 导出。

import { getBlockMeta } from './mod-blocks';
import type { Block } from './enhanced-building';

const BLOCK_ALIASES: Record<string, string> = {
  '圆石': 'minecraft:cobblestone', '深板岩圆石': 'minecraft:cobbled_deepslate', '深板岩': 'minecraft:deepslate',
  '石头': 'minecraft:stone', '石砖': 'minecraft:stone_bricks', '深板岩砖': 'minecraft:deepslate_bricks',
  '橡木木板': 'minecraft:oak_planks', '橡木板': 'minecraft:oak_planks', '橡木': 'minecraft:oak_log', '橡木原木': 'minecraft:oak_log',
  '云杉木板': 'minecraft:spruce_planks', '云杉原木': 'minecraft:spruce_log', '云杉': 'minecraft:spruce_log',
  '樱花木板': 'minecraft:cherry_planks', '樱花原木': 'minecraft:cherry_log', '樱花': 'minecraft:cherry_planks',
  '白桦木板': 'minecraft:birch_planks', '白桦': 'minecraft:birch_planks',
  '深色橡木': 'minecraft:dark_oak_planks', '深色橡木原木': 'minecraft:dark_oak_log',
  '玻璃': 'minecraft:glass', '白色羊毛': 'minecraft:white_wool', '白色混凝土': 'minecraft:white_concrete',
  '铁块': 'minecraft:iron_block', '铜块': 'minecraft:copper_block', '灯笼': 'minecraft:lantern', '火把': 'minecraft:torch',
  '海晶灯': 'minecraft:sea_lantern', '荧石': 'minecraft:glowstone',
  '木台阶': 'minecraft:oak_slab', '石台阶': 'minecraft:stone_slab', '橡木台阶': 'minecraft:oak_slab', '石砖台阶': 'minecraft:stone_brick_slab',
  '橡木楼梯': 'minecraft:oak_stairs', '石砖楼梯': 'minecraft:stone_brick_stairs', '云杉楼梯': 'minecraft:spruce_stairs',
  '深色橡木楼梯': 'minecraft:dark_oak_stairs', '樱花楼梯': 'minecraft:cherry_stairs',
  '水': 'minecraft:water', '岩浆': 'minecraft:lava', '铁轨': 'minecraft:rail',
  '农场': 'minecraft:farmland', '耕地': 'minecraft:farmland', '小麦': 'minecraft:wheat',
  '箱子': 'minecraft:chest', '木桶': 'minecraft:barrel', '熔炉': 'minecraft:furnace', '工作台': 'minecraft:crafting_table',
  '漏斗': 'minecraft:hopper', '活塞': 'minecraft:piston', '粘性活塞': 'minecraft:sticky_piston',
  '红石': 'minecraft:redstone_wire', '中继器': 'minecraft:redstone_repeater', '比较器': 'minecraft:redstone_comparator',
  '命令方块': 'minecraft:command_block', '屏障': 'minecraft:barrier', '基岩': 'minecraft:bedrock',
  '木板': 'minecraft:oak_planks', '原木': 'minecraft:oak_log', '楼梯': 'minecraft:oak_stairs', '台阶': 'minecraft:oak_slab',
};

export function resolveBlockAlias(text: string): string | null {
  const t = text.trim();
  if (/^[a-z0-9_]+:[a-z0-9_./-]+$/.test(t)) return t;
  if (BLOCK_ALIASES[t]) return BLOCK_ALIASES[t];
  // 先按完整别名匹配，再按包含关系（优先长别名，避免“木”误匹配“木台阶”）
  const aliases = Object.keys(BLOCK_ALIASES).sort((a, b) => b.length - a.length);
  for (const alias of aliases) {
    if (t.includes(alias)) return BLOCK_ALIASES[alias];
  }
  return null;
}

export interface ReplaceResult {
  blocks: Block[];
  replaced: number;
  from?: string;
  to?: string;
  error?: string;
}

export function replaceBlocksByRegex(blocks: Block[], pattern: string, replacement: string, flags = 'gi'): ReplaceResult {
  let re: RegExp;
  try {
    re = new RegExp(pattern, flags);
  } catch (err) {
    return { blocks, replaced: 0, error: `正则不合法：${err instanceof Error ? err.message : '未知错误'}` };
  }
  let replaced = 0;
  // 去掉 g 标志，避免 test() 推进 lastIndex 导致相邻匹配漏检
  const probeFlags = flags.replace(/g/g, '');
  const out = blocks.map((b) => {
    if (!new RegExp(pattern, probeFlags).test(b.block)) return b;
    const next = b.block.replace(re, replacement);
    if (next !== b.block) { replaced++; return { ...b, block: next }; }
    return b;
  });
  return { blocks: out, replaced, from: pattern, to: replacement };
}

/** 自然语言替换：解析「把/将 X 换成/改为/替换成 Y」 */
export function replaceBlocksByNaturalLanguage(blocks: Block[], instruction: string): ReplaceResult {
  const text = instruction.trim();
  if (!text) return { blocks, replaced: 0, error: '请输入替换指令，例如：把所有圆石换成深板岩圆石' };

  // 正则模式：把 /正则/ 换成 Y
  const regexMatch = text.match(/(?:把|将)?\s*\/([^/]+)\/\s*(?:换成|改为|替换成|替换为)\s*(.+)/);
  if (regexMatch) {
    const to = resolveBlockAlias(regexMatch[2]) || regexMatch[2].trim();
    return replaceBlocksByRegex(blocks, regexMatch[1], to);
  }

  const patterns = [
    /(?:把|将)?\s*(?:所有|全部)?\s*(.+?)\s*(?:换成|改为|替换成|替换为|变成)\s*(.+?)[。.]?$/,
    /(?:所有|全部)\s*(.+?)\s*(?:替换为|改为)\s*(.+?)[。.]?$/,
  ];
  for (const re of patterns) {
    const m = text.match(re);
    if (!m) continue;
    const fromRaw = m[1].replace(/^(所有|全部的?)/, '').trim();
    const toRaw = m[2].trim();
    const fromId = resolveBlockAlias(fromRaw);
    const toId = resolveBlockAlias(toRaw) || toRaw;
    if (!toId || !/^[a-z0-9_]+:[a-z0-9_./-]+$/.test(toId)) {
      return { blocks, replaced: 0, error: `无法识别目标方块：${toRaw}` };
    }
    if (!fromId) {
      // 按名称/材质分类替换
      const categoryHit = replaceByCategoryOrName(blocks, fromRaw, toId);
      if (categoryHit.replaced > 0) return categoryHit;
      return { blocks, replaced: 0, error: `无法识别源方块或分类：${fromRaw}` };
    }
    // 若源是“木台阶/石台阶”这类分类词，按原版同材质派生方块整体替换（不误伤模组方块）
    const isVanilla = (id: string) => id.startsWith('minecraft:');
    if (fromId === 'minecraft:oak_slab' && toId.endsWith('_slab')) {
      let replaced = 0;
      const out = blocks.map((b) => {
        if (isVanilla(b.block) && /_slab$/.test(b.block) && (getBlockMeta(b.block)?.material === 'wood' || !getBlockMeta(b.block))) { replaced++; return { ...b, block: toId }; }
        return b;
      });
      return { blocks: out, replaced, from: fromRaw, to: toId };
    }
    if (fromId === 'minecraft:stone_slab' && toId.endsWith('_slab')) {
      let replaced = 0;
      const out = blocks.map((b) => {
        if (isVanilla(b.block) && /_slab$/.test(b.block) && (getBlockMeta(b.block)?.material === 'stone' || !getBlockMeta(b.block))) { replaced++; return { ...b, block: toId }; }
        return b;
      });
      return { blocks: out, replaced, from: fromRaw, to: toId };
    }
    let replaced = 0;
    const out = blocks.map((b) => {
      if (b.block === fromId) { replaced++; return { ...b, block: toId }; }
      return b;
    });
    return { blocks: out, replaced, from: fromId, to: toId };
  }
  return { blocks, replaced: 0, error: '没有识别到替换规则，请使用「把 X 换成 Y」的格式' };
}

function replaceByCategoryOrName(blocks: Block[], fromRaw: string, toId: string): ReplaceResult {
  const materialWords: Record<string, string[]> = {
    wood: ['木', '木制', '木头', 'wood', '木质'],
    stone: ['石', '石质', 'stone'],
    metal: ['铁', '金属', 'metal'],
    glass: ['玻璃', 'glass'],
    redstone: ['红石', 'redstone'],
    light: ['灯', '光源', 'light'],
  };
  const categoryWords: Record<string, string[]> = {
    storage: ['储物', '箱子', '容器', 'storage'],
    machine: ['机器', '功能方块', 'machine'],
    decor: ['装饰', 'decor'],
    logic: ['电路', '红石元件', 'logic'],
    light: ['灯具', '灯', 'light'],
  };
  let matchedValue = '';
  for (const [mat, words] of Object.entries(materialWords)) {
    if (words.some((w) => fromRaw.toLowerCase().includes(w))) { matchedValue = mat; break; }
  }
  if (matchedValue) {
    let replaced = 0;
    const out = blocks.map((b) => {
      const meta = getBlockMeta(b.block);
      if (meta?.material === matchedValue) { replaced++; return { ...b, block: toId }; }
      return b;
    });
    return { blocks: out, replaced, from: matchedValue, to: toId };
  }
  for (const [cat, words] of Object.entries(categoryWords)) {
    if (words.some((w) => fromRaw.toLowerCase().includes(w))) {
      let replaced = 0;
      const out = blocks.map((b) => {
        const meta = getBlockMeta(b.block);
        if (meta?.category === cat) { replaced++; return { ...b, block: toId }; }
        return b;
      });
      return { blocks: out, replaced, from: cat, to: toId };
    }
  }
  return { blocks, replaced: 0 };
}

export function replaceBlocksByCategory(blocks: Block[], materialOrCategory: string, toId: string): ReplaceResult {
  return replaceByCategoryOrName(blocks, materialOrCategory, toId);
}

// 风格一键转换：把当前风格对应的方块组映射到目标风格的方块组
const STYLE_GROUPS: Record<string, { primary: string; secondary: string; floor: string; roof: string; pillar: string; accent: string }> = {
  modern: { primary: 'minecraft:white_concrete', secondary: 'minecraft:stone_bricks', floor: 'minecraft:polished_andesite', roof: 'minecraft:smooth_stone', pillar: 'minecraft:stone_bricks', accent: 'minecraft:iron_block' },
  chinese: { primary: 'minecraft:white_wool', secondary: 'minecraft:dark_oak_planks', floor: 'minecraft:oak_planks', roof: 'minecraft:dark_oak_stairs', pillar: 'minecraft:dark_oak_log', accent: 'minecraft:dark_oak_planks' },
  medieval: { primary: 'minecraft:stone_bricks', secondary: 'minecraft:spruce_planks', floor: 'minecraft:oak_planks', roof: 'minecraft:spruce_stairs', pillar: 'minecraft:spruce_log', accent: 'minecraft:spruce_log' },
  scifi: { primary: 'minecraft:iron_block', secondary: 'minecraft:copper_block', floor: 'minecraft:smooth_stone', roof: 'minecraft:iron_block', pillar: 'minecraft:copper_block', accent: 'minecraft:sea_lantern' },
  japanese: { primary: 'minecraft:oak_planks', secondary: 'minecraft:dark_oak_planks', floor: 'minecraft:birch_planks', roof: 'minecraft:dark_oak_stairs', pillar: 'minecraft:dark_oak_log', accent: 'minecraft:birch_planks' },
  pastoral: { primary: 'minecraft:oak_planks', secondary: 'minecraft:spruce_log', floor: 'minecraft:cobblestone', roof: 'minecraft:oak_stairs', pillar: 'minecraft:oak_log', accent: 'minecraft:white_wool' },
};

const STYLE_KEYS: Record<string, string[]> = {
  modern: ['现代', 'modern'], chinese: ['古风', '中式', 'chinese', '古建'], medieval: ['中世纪', 'medieval', '城堡'],
  scifi: ['科幻', '未来', 'scifi'], japanese: ['日式', '和风', 'japanese'], pastoral: ['田园', '乡村', 'pastoral'],
};

export interface StyleResult { blocks: Block[]; from: string; to: string; replaced: number; error?: string }

export function convertStyle(blocks: Block[], instructionOrTarget: string): StyleResult {
  let target = '';
  const m = instructionOrTarget.match(/(?:换成|改成|改为|转成|转换?成?)\s*(.+?)(?:风格)?[。.]?$/);
  const probe = (m ? m[1] : instructionOrTarget).toLowerCase();
  for (const [style, words] of Object.entries(STYLE_KEYS)) {
    if (words.some((w) => probe.includes(w))) { target = style; break; }
  }
  if (!target || !STYLE_GROUPS[target]) {
    return { blocks, from: '', to: '', replaced: 0, error: `无法识别目标风格：${instructionOrTarget}` };
  }
  const used = new Map<string, string>();
  // 只把“当前建筑实际使用风格”的源方块映射到目标风格，避免跨风格误改（如白色羊毛既是古风墙也是田园点缀）
  const usedIds = new Set(blocks.map((b) => b.block));
  let sourceStyle = '';
  let bestHits = 0;
  for (const style of Object.keys(STYLE_GROUPS)) {
    if (style === target) continue;
    const hits = (Object.values(STYLE_GROUPS[style]) as string[]).filter((id) => usedIds.has(id)).length;
    if (hits > bestHits) { bestHits = hits; sourceStyle = style; }
  }
  const sources = sourceStyle ? [sourceStyle] : Object.keys(STYLE_GROUPS).filter((s) => s !== target);
  for (const style of sources) {
    for (const slot of Object.keys(STYLE_GROUPS[style]) as (keyof typeof STYLE_GROUPS[string])[]) {
      used.set(STYLE_GROUPS[style][slot], STYLE_GROUPS[target][slot]);
    }
  }
  let replaced = 0;
  const sourceStyles = sourceStyle ? [sourceStyle] : Object.keys(STYLE_GROUPS).filter((s) => s !== target);
  const out = blocks.map((b) => {
    const to = used.get(b.block);
    if (to && to !== b.block) { replaced++; return { ...b, block: to }; }
    // 楼梯/台阶/门等派生方块按所属风格的前缀做整体映射
    for (const style of sourceStyles) {
      const groups = STYLE_GROUPS[style];
      for (const slot of ['roof', 'pillar'] as const) {
        const base = groups[slot].replace(/stairs$/, '');
        if (b.block.startsWith(base) && b.block !== groups[slot]) {
          const targetBase = STYLE_GROUPS[target][slot].replace(/stairs$/, '');
          replaced++;
          return { ...b, block: targetBase + b.block.slice(base.length) };
        }
      }
    }
    return b;
  });
  return { blocks: out, from: 'detected', to: target, replaced };
}

export interface RegionOp {
  x0: number; y0: number; z0: number; x1: number; y1: number; z1: number;
  action: 'delete' | 'fill' | 'replace' | 'move';
  block?: string;
  from?: string;
  to?: string;
  dx?: number; dy?: number; dz?: number;
}

export function applyRegionOp(blocks: Block[], op: RegionOp): ReplaceResult {
  const ax = Math.min(op.x0, op.x1), bx = Math.max(op.x0, op.x1);
  const ay = Math.min(op.y0, op.y1), by = Math.max(op.y0, op.y1);
  const az = Math.min(op.z0, op.z1), bz = Math.max(op.z0, op.z1);
  const inBox = (b: Block) => b.x >= ax && b.x <= bx && b.y >= ay && b.y <= by && b.z >= az && b.z <= bz;
  let changed = 0;

  if (op.action === 'delete') {
    const out: Block[] = [];
    for (const b of blocks) {
      if (inBox(b)) changed++; else out.push(b);
    }
    return { blocks: out, replaced: changed };
  }
  if (op.action === 'fill') {
    const fillBlock = op.block || 'minecraft:stone';
    const map = new Map<string, Block>();
    for (const b of blocks) map.set(`${b.x},${b.y},${b.z}`, b);
    for (let y = ay; y <= by; y++) for (let z = az; z <= bz; z++) for (let x = ax; x <= bx; x++) {
      if (!map.has(`${x},${y},${z}`)) { map.set(`${x},${y},${z}`, { x, y, z, block: fillBlock }); changed++; }
    }
    return { blocks: [...map.values()], replaced: changed };
  }
  if (op.action === 'replace') {
    const from = op.from || '';
    const to = op.to || '';
    const out = blocks.map((b) => {
      if (inBox(b) && b.block === from) { changed++; return { ...b, block: to }; }
      return b;
    });
    return { blocks: out, replaced: changed };
  }
  if (op.action === 'move') {
    const dx = op.dx || 0, dy = op.dy || 0, dz = op.dz || 0;
    const outside: Block[] = [];
    const moved: Block[] = [];
    for (const b of blocks) {
      if (inBox(b)) {
        changed++;
        moved.push({ ...b, x: b.x + dx, y: b.y + dy, z: b.z + dz });
      } else outside.push(b);
    }
    // 移动后的坐标覆盖原位置
    const map = new Map<string, Block>();
    for (const b of outside) map.set(`${b.x},${b.y},${b.z}`, b);
    for (const b of moved) map.set(`${b.x},${b.y},${b.z}`, b);
    return { blocks: [...map.values()], replaced: changed };
  }
  return { blocks, replaced: 0, error: '未知的区域操作' };
}

/** 分层：过滤出某一 y 层（floorIndex 从 0 开始，按高度均分） */
export function sliceFloor(blocks: Block[], floorIndex: number, floors: number, totalHeight: number): Block[] {
  const floorH = Math.max(1, Math.floor(totalHeight / Math.max(1, floors)));
  const y0 = floorIndex * floorH, y1 = floorIndex === floors - 1 ? totalHeight : (floorIndex + 1) * floorH;
  return blocks.filter((b) => b.y >= y0 && b.y < y1);
}

export function extractLayerRange(blocks: Block[], yMin: number, yMax: number): Block[] {
  return blocks.filter((b) => b.y >= yMin && b.y <= yMax);
}

export function limitHitsForEdit(blocks: Block[], yMin: number, yMax: number, action: (layer: Block[]) => Block[]): Block[] {
  const layers = blocks.filter((b) => b.y >= yMin && b.y <= yMax);
  const rest = blocks.filter((b) => b.y < yMin || b.y > yMax);
  return [...rest, ...action(layers)];
}
