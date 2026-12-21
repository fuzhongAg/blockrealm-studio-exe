import type { BuildingSpec, CommandSpec, CommandVoxel, Voxel } from '../types';
import { addToPalette, type LitematicData, type PaletteEntry } from '../lib/litematic';
import { N, NbtWriter } from '../lib/nbt';

const PALETTES: Record<BuildingSpec['palette'], { primary: string; secondary: string; floor: string; roof: string; accent: string; glass: string; light: string }> = {
  oak: {
    primary: 'minecraft:oak_planks',
    secondary: 'minecraft:oak_log',
    floor: 'minecraft:oak_planks',
    roof: 'minecraft:oak_stairs',
    accent: 'minecraft:dark_oak_planks',
    glass: 'minecraft:glass',
    light: 'minecraft:lantern',
  },
  stone: {
    primary: 'minecraft:stone_bricks',
    secondary: 'minecraft:stone_bricks',
    floor: 'minecraft:polished_andesite',
    roof: 'minecraft:stone_brick_stairs',
    accent: 'minecraft:cobblestone',
    glass: 'minecraft:glass',
    light: 'minecraft:lantern',
  },
  cherry: {
    primary: 'minecraft:cherry_planks',
    secondary: 'minecraft:cherry_log',
    floor: 'minecraft:cherry_planks',
    roof: 'minecraft:cherry_stairs',
    accent: 'minecraft:birch_planks',
    glass: 'minecraft:glass',
    light: 'minecraft:lantern',
  },
};

const STYLE_ROOF: Record<BuildingSpec['style'], { roof: string; wall?: string; pillar?: string }> = {
  modern: { roof: 'flat' },
  chinese: { roof: 'minecraft:dark_oak_stairs', pillar: 'minecraft:dark_oak_log', wall: 'minecraft:white_wool' },
  medieval: { roof: 'minecraft:spruce_stairs', pillar: 'minecraft:spruce_log', wall: 'minecraft:stone_bricks' },
  survival: { roof: 'minecraft:oak_stairs', pillar: 'minecraft:oak_log', wall: 'minecraft:oak_planks' },
};

interface Builder {
  palette: PaletteEntry[];
  blocks: Map<string, { x: number; y: number; z: number; block: string; properties?: Record<string, string> }>;
  set(x: number, y: number, z: number, block: string, properties?: Record<string, string>): void;
  box(x0: number, y0: number, z0: number, x1: number, y1: number, z1: number, block: string): void;
  clear(x: number, y: number, z: number): void;
}

function createBuilder(): Builder {
  const palette: PaletteEntry[] = [];
  const blocks = new Map<string, { x: number; y: number; z: number; block: string; properties?: Record<string, string> }>();
  const key = (x: number, y: number, z: number) => `${x},${y},${z}`;
  return {
    palette,
    blocks,
    set(x, y, z, block, properties) {
      if (x < 0 || y < 0 || z < 0) return;
      blocks.set(key(x, y, z), { x, y, z, block, properties });
      addToPalette(palette, block, properties);
    },
    box(x0, y0, z0, x1, y1, z1, block) {
      const ax = Math.min(x0, x1); const bx = Math.max(x0, x1);
      const ay = Math.min(y0, y1); const by = Math.max(y0, y1);
      const az = Math.min(z0, z1); const bz = Math.max(z0, z1);
      for (let y = ay; y <= by; y++)
        for (let z = az; z <= bz; z++)
          for (let x = ax; x <= bx; x++) this.set(x, y, z, block);
    },
    clear(x, y, z) {
      blocks.delete(key(x, y, z));
    },
  };
}

function normalizeSpec(spec: BuildingSpec): BuildingSpec {
  const clamp = (v: number, min: number, max: number) => Math.max(min, Math.min(max, Math.round(v || min)));
  return {
    ...spec,
    name: (spec.name || '方界建筑').slice(0, 48),
    width: clamp(spec.width, 5, 64),
    depth: clamp(spec.depth, 5, 64),
    height: clamp(spec.height, 4, 96),
    floors: clamp(spec.floors, 1, 12),
  };
}

export function generateBuilding(spec: BuildingSpec): LitematicData {
  const s = normalizeSpec(spec);
  const palette = PALETTES[s.palette];
  const style = STYLE_ROOF[s.style];
  const b = createBuilder();
  const { width: W, depth: D, height: H, floors } = s;
  const floorH = Math.max(3, Math.floor(H / floors));
  const trim = style.pillar || palette.secondary;
  const wall = style.wall || palette.primary;

  // 地基
  b.box(0, 0, 0, W - 1, 0, D - 1, palette.floor);
  // 四周墙柱与楼板
  for (let f = 0; f < floors; f++) {
    const baseY = 1 + f * floorH;
    const topY = baseY + floorH - 1;
    if (f > 0) b.box(0, baseY - 1, 0, W - 1, baseY - 1, C(D) - 1, palette.floor);

    for (let y = baseY; y < topY; y++) {
      for (let x = 0; x < W; x++) {
        for (let z = 0; z < D; z++) {
          const edgeX = x === 0 || x === W - 1;
          const edgeZ = z === 0 || z === D - 1;
          if (!edgeX && !edgeZ) continue;
          const corner = (x === 0 || x === W - 1) && (z === 0 || z === D - 1);
          const pillar = corner || ((x === 0 || x === W - 1) ? z % 4 === 0 : x % 4 === 0);
          if (pillar) {
            b.set(x, y, z, trim);
          } else if (y === baseY || y === topY - 1) {
            b.set(x, y, z, wall);
          } else {
            b.set(x, y, z, palette.glass);
          }
        }
      }
    }
    // 屋顶 / 上层地板
    const roofY = topY;
    if (s.style === 'modern') {
      b.box(0, roofY, 0, W - 1, roofY, D - 1, palette.secondary);
    } else {
      // 坡屋顶：逐层内收
      let inset = 0;
      for (let y = roofY; y < roofY + Math.max(2, Math.floor(floorH / 2)) + 2 && y < H + 4; y++) {
        const x0 = inset, x1 = W - 1 - inset, z0 = inset, z1 = D - 1 - inset;
        if (x0 > x1 || z0 > z1) break;
        for (let x = x0; x <= x1; x++) {
          for (let z = z0; z <= z1; z++) {
            const edge = x === x0 || x === x1 || z === z0 || z === z1;
            if (edge) b.set(x, y, z, style.roof || palette.roof);
            else if (y === roofY) b.set(x, y, z, palette.floor);
          }
        }
        inset++;
      }
    }
    // 每层灯光
    for (let x = 2; x < W - 1; x += 4) {
      for (let z = 2; z < D - 1; z += 4) {
        if (s.includeInterior || f === 0) {
          b.set(x, topY - 1, z, palette.light);
        }
      }
    }
  }

  // 入口门洞
  const midX = Math.floor(W / 2);
  for (let y = 1; y <= 2 && y < H; y++) {
    b.clear(midX, y, 0);
    if (W > 6) b.clear(midX - 1, y, 0);
  }
  // 屋顶边缘压条
  const topY = 1 + floors * floorH - 1;
  if (topY < H) {
    b.box(0, topY, 0, W - 1, topY, D - 1, palette.accent);
  }

  // 收束到包围盒
  let maxX = 0, maxY = 0, maxZ = 0;
  for (const block of b.blocks.values()) {
    maxX = Math.max(maxX, block.x);
    maxY = Math.max(maxY, block.y);
    maxZ = Math.max(maxZ, block.z);
  }
  const sizeX = Math.min(W, maxX + 1) || W;
  const sizeY = Math.max(H, maxY + 1);
  const sizeZ = Math.min(D, maxZ + 1) || D;

  const paletteIndex = new Map<string, number>();
  const paletteEntries: PaletteEntry[] = [];
  const blocks = [...b.blocks.values()].map((block, i) => {
    const key = block.properties ? `${block.block}|${JSON.stringify(block.properties)}` : block.block;
    let idx = paletteIndex.get(key);
    if (idx === undefined) {
      idx = paletteEntries.length;
      paletteEntries.push({ name: block.block, properties: block.properties });
      paletteIndex.set(key, idx);
    }
    return { x: block.x, y: block.y, z: block.z, paletteIndex: idx };
  });

  const description =
    s.prompt?.trim() ||
    `${styleLabel(s.style)}风格 · ${floors} 层 · ${W}×${D} · ${paletteLabel(s.palette)}配色`;

  return {
    name: s.name,
    description,
    author: '方界 MC Studio',
    version: 6,
    sizeX,
    sizeY,
    sizeZ,
    minX: 0,
    minY: 0,
    minZ: 0,
    palette: paletteEntries,
    blocks,
    region: {},
  };
}

const C = (n: number) => Math.max(1, n);

function styleLabel(style: BuildingSpec['style']): string {
  return { modern: '现代', chinese: '中式', medieval: '中世纪', survival: '生存' }[style] || '现代';
}

function paletteLabel(palette: BuildingSpec['palette']): string {
  return { oak: '橡木', stone: '石质', cherry: '樱花木' }[palette] || '橡木';
}

export function buildingToVoxels(data: LitematicData): Voxel[] {
  return data.blocks.map((block, i) => ({
    id: `b${i}`,
    x: block.x,
    y: block.y,
    z: block.z,
    block: data.palette[block.paletteIndex]?.name || 'minecraft:stone',
    properties: data.palette[block.paletteIndex]?.properties,
  }));
}

// ---------------- 指令区工坊 ----------------

export function generateCommandArea(spec: CommandSpec): { litematic: LitematicData; commands: CommandVoxel[] } {
  const width = Math.max(3, Math.min(64, Math.round(spec.width || 9)));
  const depth = Math.max(3, Math.min(64, Math.round(spec.depth || 9)));
  const height = Math.max(3, Math.min(24, Math.round(spec.height || 4)));
  const commandBlocks: CommandVoxel[] = [];

  const templates = buildCommandTemplates(spec);
  const count = Math.min(templates.length, width * depth);
  const facade = spec.protection !== 'none';
  const frame = spec.protection === 'bedrock' ? 'minecraft:bedrock' : 'minecraft:barrier';

  for (let i = 0; i < count; i++) {
    const x = i % width;
    const z = Math.floor(i / width) % depth;
    const tpl = templates[i];
    const commandKind = tpl.kind;
    commandBlocks.push({
      id: `cmd${i}`,
      x: x + 1,
      y: 1 + Math.floor(z / 8) * 2,
      z: z + 1,
      block: `minecraft:${commandKind === 'impulse' ? 'impulse_command_block' : commandKind === 'chain' ? 'chain_command_block' : 'repeating_command_block'}`,
      command: tpl.command,
      commandKind,
      conditional: tpl.conditional ?? false,
      auto: tpl.auto ?? commandKind === 'repeat',
      facing: tpl.facing ?? 'east',
      properties: {
        command: tpl.command,
        conditional: String(tpl.conditional ?? false),
        auto: String(tpl.auto ?? commandKind === 'repeat'),
        facing: tpl.facing ?? 'east',
        powered: '0',
      },
    });
  }

  const blocks: LitematicData['blocks'] = [];
  const palette: PaletteEntry[] = [];
  const pushBlock = (x: number, y: number, z: number, block: string, properties?: Record<string, string>) => {
    let idx = palette.findIndex((p) => p.name === block && JSON.stringify(p.properties || {}) === JSON.stringify(properties || {}));
    if (idx < 0) {
      palette.push({ name: block, properties });
      idx = palette.length - 1;
    }
    blocks.push({ x, y, z, paletteIndex: idx });
  };

  // 地面与边框
  for (let x = 0; x < width + 2; x++) {
    for (let z = 0; z < depth + 2; z++) {
      pushBlock(x, 0, z, facade ? frame : 'minecraft:smooth_stone');
    }
  }
  if (facade) {
    for (let y = 1; y <= height; y++) {
      for (let x = 0; x < width + 2; x++) {
        pushBlock(x, y, 0, frame);
        pushBlock(x, y, depth + 1, frame);
      }
      for (let z = 0; z < depth + 2; z++) {
        pushBlock(0, y, z, frame);
        pushBlock(width + 1, y, z, frame);
      }
    }
  }
  for (const cmd of commandBlocks) {
    // 命令方块本体用链方块表达（携带完整方块状态）
    pushBlock(cmd.x, cmd.y, cmd.z, cmd.block, cmd.properties);
  }

  const litematic: LitematicData = {
    name: spec.name || '指令区工程',
    description: spec.prompt?.trim() || `指令区工坊 · ${spec.reasoning} 推演 · ${spec.direction === 'horizontal' ? '水平' : '垂直'}排布`,
    author: '方界 MC Studio',
    version: 6,
    sizeX: width + 2,
    sizeY: height + 1,
    sizeZ: depth + 2,
    minX: 0,
    minY: 0,
    minZ: 0,
    palette,
    blocks,
    region: {},
  };
  return { litematic, commands: commandBlocks };
}

interface CommandTemplate {
  command: string;
  kind: CommandVoxel['commandKind'];
  conditional?: boolean;
  auto?: boolean;
  facing?: CommandVoxel['facing'];
}

function buildCommandTemplates(spec: CommandSpec): CommandTemplate[] {
  const prompt = (spec.prompt || '').toLowerCase();
  const has = (words: string[]) => words.some((w) => prompt.includes(w));
  const base: CommandTemplate[] = [];

  // 初始化：出生点、时间、天气
  base.push({ command: 'gamerule doDaylightCycle true', kind: 'impulse', facing: 'east' });
  base.push({ command: 'gamerule keepInventory true', kind: 'impulse', facing: 'east' });
  base.push({ command: 'time set day', kind: 'impulse', facing: 'east' });
  base.push({ command: 'weather clear', kind: 'impulse', facing: 'east' });

  if (has(['传送', 'tp', 'teleport', '回家', '回城'])) {
    base.push({ command: 'tp @p ~ ~ ~', kind: 'chain', conditional: true, facing: 'east' });
    base.push({ command: 'title @p title {"text":"欢迎回家"}', kind: 'chain', conditional: true, facing: 'east' });
  }
  if (has(['工具', 'kit', '装备', '礼包', '武器'])) {
    base.push({ command: 'give @p minecraft:diamond_sword 1', kind: 'chain', conditional: true, facing: 'east' });
    base.push({ command: 'give @p minecraft:diamond_pickaxe 1', kind: 'chain', conditional: true, facing: 'east' });
    base.push({ command: 'give @p minecraft:golden_apple 16', kind: 'chain', conditional: true, facing: 'east' });
  }
  if (has(['商店', 'shop', '购买', '交易'])) {
    base.push({ command: 'tellraw @p {"text":"打开商店"}', kind: 'chain', conditional: true, facing: 'east' });
  }
  if (has(['一键', '清理', 'destroy', '清除', '拆除'])) {
    base.push({ command: 'kill @e[type=item]', kind: 'chain', conditional: true, facing: 'east' });
  }
  if (has(['昼夜', '夜视', '特效', '效果', 'buff'])) {
    base.push({ command: 'effect give @p minecraft:night_vision 60 1', kind: 'chain', conditional: true, facing: 'east' });
  }
  // 脉冲启动命令方块：始终置于链首
  base.push({ command: `say 指令区已启动：${spec.name || '工程'}`, kind: 'impulse', facing: 'east' });

  // 去重
  const seen = new Set<string>();
  const unique = base.filter((t) => {
    if (seen.has(t.command)) return false;
    seen.add(t.command);
    return true;
  });

  // 重复循环模式：将首条改为 repeating
  if (spec.direction === 'vertical' && unique.length) {
    unique[unique.length - 1] = { ...unique[unique.length - 1], kind: 'repeat', auto: true };
  }
  return unique;
}

export function commandsToLitematicVoxels(litematic: LitematicData): CommandVoxel[] {
  return litematic.blocks
    .filter((b) => {
      const name = litematic.palette[b.paletteIndex]?.name || '';
      return name.includes('command_block');
    })
    .map((b, i) => {
      const entry = litematic.palette[b.paletteIndex];
      const props = entry?.properties || {};
      const kind: CommandVoxel['commandKind'] = entry?.name.includes('repeating') ? 'repeat' : entry?.name.includes('chain') ? 'chain' : 'impulse';
      return {
        id: `cmd${i}`,
        x: b.x, y: b.y, z: b.z,
        block: entry?.name || 'minecraft:impulse_command_block',
        command: props.command || '',
        commandKind: kind,
        conditional: props.conditional === 'true',
        auto: props.auto === 'true',
        facing: (props.facing as CommandVoxel['facing']) || 'east',
        properties: props,
      };
    });
}

export function commandsToProjectionLitematic(commands: CommandVoxel[], size: { x: number; y: number; z: number }, name: string): LitematicData {
  const palette: PaletteEntry[] = [];
  const blocks: LitematicData['blocks'] = [];
  for (const cmd of commands) {
    const properties: Record<string, string> = {
      command: cmd.command,
      conditional: String(cmd.conditional),
      auto: String(cmd.auto),
      facing: cmd.facing,
      powered: '0',
    };
    const block = `minecraft:${cmd.commandKind === 'impulse' ? 'impulse_command_block' : cmd.commandKind === 'chain' ? 'chain_command_block' : 'repeating_command_block'}`;
    let idx = palette.findIndex((p) => p.name === block && JSON.stringify(p.properties || {}) === JSON.stringify(properties));
    if (idx < 0) {
      palette.push({ name: block, properties });
      idx = palette.length - 1;
    }
    blocks.push({ x: cmd.x, y: cmd.y, z: cmd.z, paletteIndex: idx });
  }
  return {
    name,
    description: `指令区共 ${commands.length} 个命令方块`,
    author: '方界 MC Studio',
    version: 6,
    sizeX: size.x, sizeY: size.y, sizeZ: size.z,
    minX: 0, minY: 0, minZ: 0,
    palette, blocks, region: {},
  };
}

// 供外部判断结构是否为命令方块，避免重复依赖 palette 结构
export function isCommandBlockName(name: string): boolean {
  return name.includes('command_block');
}

// 将 palette 项转换为 NBT 状态，便于后续扩展
function buildNbtCheck(): Uint8Array {
  const map: Record<string, import('./nbt').NbtTag> = { test: N.string('ok') };
  return NbtWriter.encode('', map);
}
