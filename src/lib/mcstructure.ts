import { N, NbtReader, NbtWriter, getCompound, getCompoundList, getNumber, getString, tagToCompound } from './nbt';

export interface McStructureData {
  formatVersion: number;
  size: [number, number, number];
  structure: {
    blockIndices: number[];
    palette: { name: string; states?: Record<string, unknown>; version?: number }[];
    entities: unknown[];
  };
  origin: [number, number, number];
}

export function encodeMcStructure(data: McStructureData): Uint8Array {
  const paletteTags = data.structure.palette.map((entry) => {
    const map: Record<string, unknown> = { name: N.string(entry.name) };
    if (entry.states) {
      const states: Record<string, unknown> = {};
      for (const [k, v] of Object.entries(entry.states)) {
        if (typeof v === 'number') states[k] = Number.isInteger(v) ? N.int(v) : N.float(v);
        else if (typeof v === 'boolean') states[k] = N.byte(v ? 1 : 0);
        else states[k] = N.string(String(v));
      }
      map.states = N.compound(states as Record<string, ReturnType<typeof N.string>>);
    }
    if (entry.version !== undefined) map.version = N.int(entry.version);
    return map;
  });

  const root: Record<string, import('./nbt').NbtTag> = {
    format_version: N.int(data.formatVersion || 1),
    size: N.list('int', data.size),
    structure: N.compound({
      block_indices: N.list('list', [
        { elemType: 'int', items: data.structure.blockIndices },
        { elemType: 'int', items: data.structure.blockIndices.map(() => -1) },
      ]),
      entities: N.list('compound', data.structure.entities),
      palette: N.compound({
        default: N.compound({
          block_palette: N.list('compound', paletteTags),
          palette: N.list('int', []),
          entities: N.list('compound', []),
        }),
      }),
    }),
    origin: N.list('int', data.origin),
  };

  return NbtWriter.encode('', root);
}

export function decodeMcStructure(input: Uint8Array): McStructureData {
  const { root } = NbtReader.decode(input);
  const sizeTag = root.size;
  const size = sizeTag && sizeTag.type === 'list' ? (sizeTag.value as { items: number[] }).items : [0, 0, 0];
  const structureTag = tagToCompound(root.structure);
  const paletteRoot = structureTag.palette ? getCompound(structureTag, 'palette') : undefined;
  const def = paletteRoot ? getCompound(paletteRoot, 'default') : undefined;
  const paletteList = def ? getCompoundList(def, 'block_palette') : [];
  const palette = paletteList.map((entry) => ({
    name: getString(entry, 'name', 'minecraft:stone'),
    states: entry.states ? (tagToCompound(entry.states) as Record<string, unknown>) : undefined,
  }));

  const indicesTag = structureTag.block_indices;
  const indicesList = indicesTag && indicesTag.type === 'list'
    ? ((indicesTag.value as { items: unknown[] }).items)
    : [];
  const first = indicesList[0] as { items?: number[] } | undefined;
  const blockIndices = first?.items || [];

  return {
    formatVersion: getNumber(root, 'format_version', 1),
    size: [size[0] || 0, size[1] || 0, size[2] || 0],
    structure: { blockIndices, palette, entities: [] },
    origin: [0, 0, 0],
  };
}

export function voxelsToMcStructure(
  blocks: { x: number; y: number; z: number; block: string }[],
  sizeX: number, sizeY: number, sizeZ: number,
): McStructureData {
  const indices = new Array(sizeX * sizeY * sizeZ).fill(-1);
  const palette: { name: string }[] = [];
  const lookup = new Map<string, number>();
  for (const block of blocks) {
    if (block.x < 0 || block.y < 0 || block.z < 0 || block.x >= sizeX || block.y >= sizeY || block.z >= sizeZ) continue;
    let pi = lookup.get(block.block);
    if (pi === undefined) {
      pi = palette.length;
      palette.push({ name: block.block });
      lookup.set(block.block, pi);
    }
    indices[(block.y * sizeZ + block.z) * sizeX + block.x] = pi;
  }
  return {
    formatVersion: 1,
    size: [sizeX, sizeY, sizeZ],
    structure: { blockIndices: indices, palette, entities: [] },
    origin: [0, 0, 0],
  };
}

export function decodeMcStructureToVoxels(data: McStructureData): {
  blocks: { x: number; y: number; z: number; block: string }[];
  sizeX: number; sizeY: number; sizeZ: number;
} {
  const [sizeX, sizeY, sizeZ] = data.size;
  const blocks: { x: number; y: number; z: number; block: string }[] = [];
  for (let y = 0; y < sizeY; y++) {
    for (let z = 0; z < sizeZ; z++) {
      for (let x = 0; x < sizeX; x++) {
        const idx = (y * sizeZ + z) * sizeX + x;
        const p = data.structure.blockIndices[idx];
        if (p === undefined || p < 0) continue;
        const entry = data.structure.palette[p];
        if (!entry) continue;
        blocks.push({ x, y, z, block: entry.name });
      }
    }
  }
  return { blocks, sizeX, sizeY, sizeZ };
}
