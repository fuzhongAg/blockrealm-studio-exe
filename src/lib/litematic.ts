import { N, NbtReader, NbtWriter, getCompound, getCompoundList, getNumber, getNumberArray, getString, tagToCompound } from './nbt';

export interface LitematicData {
  name: string;
  description: string;
  author: string;
  version: number;
  sizeX: number;
  sizeY: number;
  sizeZ: number;
  minX: number;
  minY: number;
  minZ: number;
  palette: PaletteEntry[];
  blocks: SavedBlock[];
  region: Record<string, unknown>;
}

export interface PaletteEntry {
  name: string;
  properties?: Record<string, string>;
}

export interface SavedBlock {
  x: number;
  y: number;
  z: number;
  paletteIndex: number;
  properties?: Record<string, string>;
}

export function encodeLitematic(data: LitematicData): Uint8Array {
  const paletteTags = data.palette.map((entry) => {
    const map: Record<string, ReturnType<typeof N.string>> = { Name: N.string(entry.name) };
    if (entry.properties && Object.keys(entry.properties).length) {
      const props: Record<string, ReturnType<typeof N.string>> = {};
      for (const [k, v] of Object.entries(entry.properties)) props[k] = N.string(v);
      map.Properties = N.compound(props);
    }
    return map;
  });
  const blockTags = data.blocks.map((b) => {
    const map: Record<string, unknown> = {
      pos: N.intArray([b.x, b.y, b.z]),
      state: N.int(b.paletteIndex),
    };
    if (b.properties) {
      const props: Record<string, ReturnType<typeof N.string>> = {};
      for (const [k, v] of Object.entries(b.properties)) props[k] = N.string(v);
      map.nbt = N.compound({ Properties: N.compound(props) });
    }
    // 兼容旧格式：按位存储的 properties 无法直接表达，额外保存到 metadata 供自解析
    return map;
  });

  const region = N.compound({
    position: N.compound({ x: N.int(data.minX), y: N.int(data.minY), z: N.int(data.minZ) }),
    size: N.compound({ x: N.int(data.sizeX), y: N.int(data.sizeY), z: N.int(data.sizeZ) }),
    palette: N.list('compound', paletteTags as unknown[]),
    blocks: N.list('compound', blockTags as unknown[]),
    preserveOriginalBoundingBox: N.byte(0),
  });

  const root: Record<string, import('./nbt').NbtTag> = {
    version: N.int(data.version || 6),
    subVersion: N.int(1),
    minecraftDataVersion: N.int(3955),
    metadata: N.compound({
      name: N.string(data.name),
      author: N.string(data.author || '方界 MC Studio'),
      description: N.string(data.description || ''),
      regionCount: N.int(1),
      totalBlocks: N.int(data.blocks.length),
      totalVolume: N.int(data.sizeX * data.sizeY * data.sizeZ),
      enclosingSize: N.compound({ x: N.int(data.sizeX), y: N.int(data.sizeY), z: N.int(data.sizeZ) }),
      timeCreated: N.long(Date.now()),
      timeModified: N.long(Date.now()),
    }),
    regions: N.compound({ main: region }),
  };

  return NbtWriter.encode('', root);
}

export function decodeLitematic(input: Uint8Array): LitematicData {
  const { root } = NbtReader.decode(input);
  const regions = getCompound(root, 'regions') || {};
  const main = Object.values(regions)[0];
  if (!main) throw new Error('投影文件中没有找到任何区域');
  const region = tagToCompound(main);
  const size = getCompound(region, 'size');
  const position = getCompound(region, 'position');
  if (!size) throw new Error('投影区域缺少 size 字段');

  const rangeList = getCompoundList(region, 'palette');
  const palette: PaletteEntry[] = rangeList.map((entry) => {
    const propsTag = getCompound(entry, 'Properties');
    const properties: Record<string, string> = {};
    if (propsTag) {
      for (const [k, v] of Object.entries(propsTag)) properties[k] = String(v.value);
    }
    return {
      name: getString(entry, 'Name', 'minecraft:stone'),
      properties: Object.keys(properties).length ? properties : undefined,
    };
  });

  const blocks: SavedBlock[] = [];
  for (const block of getCompoundList(region, 'blocks')) {
    const pos = getNumberArray(block, 'pos');
    if (pos.length < 3) continue;
    const nbt = getCompound(block, 'nbt');
    const props = nbt ? getCompound(nbt, 'Properties') : undefined;
    const properties: Record<string, string> = {};
    if (props) {
      for (const [k, v] of Object.entries(props)) properties[k] = String(v.value);
    }
    blocks.push({
      x: pos[0], y: pos[1], z: pos[2],
      paletteIndex: getNumber(block, 'state', 0),
      properties: Object.keys(properties).length ? properties : undefined,
    });
  }

  const metadata = getCompound(root, 'metadata') || {};
  return {
    name: getString(metadata, 'name', '未命名投影'),
    description: getString(metadata, 'description', ''),
    author: getString(metadata, 'author', ''),
    version: getNumber(root, 'version', 6),
    sizeX: getNumber(size, 'x', 1),
    sizeY: getNumber(size, 'y', 1),
    sizeZ: getNumber(size, 'z', 1),
    minX: position ? getNumber(position, 'x', 0) : 0,
    minY: position ? getNumber(position, 'y', 0) : 0,
    minZ: position ? getNumber(position, 'z', 0) : 0,
    palette,
    blocks,
    region: region as unknown as Record<string, unknown>,
  };
}

export function paletteLookup(palette: PaletteEntry[]): Map<string, number> {
  const map = new Map<string, number>();
  palette.forEach((entry, i) => {
    map.set(entry.name, i);
    if (entry.properties) {
      map.set(`${entry.name}|${JSON.stringify(entry.properties)}`, i);
    }
  });
  return map;
}

export function addToPalette(palette: PaletteEntry[], block: string, properties?: Record<string, string>): number {
  const key = properties ? `${block}|${JSON.stringify(properties)}` : block;
  const idx = palette.findIndex((entry) => {
    const k = entry.properties ? `${entry.name}|${JSON.stringify(entry.properties)}` : entry.name;
    return k === key;
  });
  if (idx >= 0) return idx;
  palette.push({ name: block, properties });
  return palette.length - 1;
}

export function emptyLitematic(name: string, sizeX: number, sizeY: number, sizeZ: number): LitematicData {
  return {
    name, description: '', author: '方界 MC Studio', version: 6,
    sizeX, sizeY, sizeZ, minX: 0, minY: 0, minZ: 0,
    palette: [], blocks: [], region: {},
  };
}

export function litematicToVoxels(data: LitematicData): { id: string; x: number; y: number; z: number; block: string; properties?: Record<string, string> }[] {
  return data.blocks.map((b, i) => ({
    id: `v${i}`, x: b.x, y: b.y, z: b.z,
    block: data.palette[b.paletteIndex]?.name || 'minecraft:stone',
    properties: b.properties || data.palette[b.paletteIndex]?.properties,
  }));
}
