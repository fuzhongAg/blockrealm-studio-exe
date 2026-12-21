import { unzipSync, strToU8, zipSync } from 'fflate';
import { encodeLitematic } from './litematic';
import { encodeMcStructure, voxelsToMcStructure } from './mcstructure';
import { buildingToVoxels } from './generators';
import { buildCompatReport } from './redstone';
import { buildExportReadme, type ExportReadmeOpts } from './export-undo';

export const LARGE_BLUEPRINT_THRESHOLD = 50000;

export function isLargeBlueprint(blockCount: number): boolean {
  return blockCount > LARGE_BLUEPRINT_THRESHOLD;
}

const STYLE_LABELS: Record<string, string> = {
  modern: '现代', chinese: '古风', medieval: '中世纪', scifi: '科幻',
  japanese: '日式', pastoral: '田园', survival: '生存',
};
const FUNCTION_LABELS: Record<string, string> = {
  house: '房屋', survival_base: '生存基地', mob_farm: '刷怪塔', item_sorter: '物品分类站',
  farm: '农场', warehouse: '仓库', train_station: '火车站', redstone_lab: '红石实验室', mod_factory: '模组工厂',
};

export function styleLabelOf(key?: string): string {
  return STYLE_LABELS[key || ''] || '';
}

export function functionLabelOf(key?: string): string {
  return FUNCTION_LABELS[key || ''] || '';
}

/** 自动导出文件名：中世纪_生存基地_32x24 */
export function suggestExportBaseName(input: {
  styleLabel?: string;
  styleKey?: string;
  functionLabel?: string;
  functionKey?: string;
  width: number;
  depth: number;
  fallback: string;
}): string {
  const style = input.styleLabel || styleLabelOf(input.styleKey);
  const fn = input.functionLabel || functionLabelOf(input.functionKey);
  const w = Math.max(1, Math.round(input.width));
  const d = Math.max(1, Math.round(input.depth));
  if (style || fn) {
    return `${style || '建筑'}_${fn || '结构'}_${w}x${d}`.replace(/[\\/:*?"<>|\s]+/g, '_');
  }
  return (input.fallback || 'blueprint').replace(/[\\/:*?"<>|\s]+/g, '_').slice(0, 48);
}

export interface ZippedExportInput {
  project: import('./litematic').LitematicData;
  kind: 'litematic' | 'mcstructure';
  mcVersion: string;
  styleLabel?: string;
  styleKey?: string;
  functionLabel?: string;
  functionKey?: string;
  modsSummary?: { mod: string; label: string; recommendedVersion: string; blocks: string[] }[];
  compat?: { block: string; reason: string; suggestion: string }[];
  fallbackName?: string;
}

export interface ZippedExportResult {
  /** 下载用 zip 文件名，例如 中世纪_生存基地_32x24.zip */
  fileName: string;
  /** zip 内 .litematic / .mcstructure 的文件名（含扩展名，不含 zip 后缀） */
  artifactName: string;
  /** zip 内的 说明.txt 内容 */
  readme: string;
  zipBytes: Uint8Array;
  artifactBytes: Uint8Array;
}

/** 打包 .litematic / .mcstructure + 说明.txt；不下载，由调用方决定何时触发下载。 */
export function zippedBlueprint(input: ZippedExportInput): ZippedExportResult {
  const { project, kind } = input;
  const blockIds = project.blocks.map((b) => project.palette[b.paletteIndex]?.name || 'minecraft:stone');
  const redstoneCount = blockIds.filter((id) =>
    /redstone|repeater|comparator|piston|observer|lever|button|pressure_plate|target|daylight_detector|dispenser|dropper|hopper|tripwire/i.test(id)).length;
  const commandBlockCount = blockIds.filter((id) => id.includes('command_block')).length;
  const commandCount = project.blocks.filter((b, i) => blockIds[i].includes('command_block')).length;

  const mods = input.modsSummary?.length
    ? input.modsSummary
    : deriveMods(blockIds);
  const compat = input.compat ?? buildCompatReport(blockIds, [], input.mcVersion).issues;

  const baseName = suggestExportBaseName({
    styleLabel: input.styleLabel, styleKey: input.styleKey,
    functionLabel: input.functionLabel, functionKey: input.functionKey,
    width: project.sizeX, depth: project.sizeZ,
    fallback: input.fallbackName || project.name || 'blueprint',
  });
  const ext = kind === 'litematic' ? '.litematic' : '.mcstructure';
  const artifactName = `${baseName}${ext}`;

  const readme = buildExportReadme({
    name: project.name || baseName, kind, mcVersion: input.mcVersion,
    styleLabel: input.styleLabel, functionLabel: input.functionLabel,
    width: project.sizeX, height: project.sizeY, depth: project.sizeZ,
    blockCount: project.blocks.length,
    mods: mods.map((m) => ({ mod: m.mod, label: m.label, recommendedVersion: m.recommendedVersion, blocks: m.blocks })),
    redstoneBlockCount: redstoneCount,
    commandBlockCount,
    commandCount,
    compatIssues: compat,
  });

  const artifactBytes = kind === 'litematic'
    ? encodeLitematic(project)
    : encodeMcStructure(voxelsToMcStructure(buildingToVoxels(project), project.sizeX, project.sizeY, project.sizeZ));

  const zipBytes = zipSync({
    [artifactName]: artifactBytes,
    '说明.txt': strToU8(readme),
  }, { level: 6 });

  return {
    fileName: `${baseName}${kind === 'litematic' ? '' : '_基岩'}导出包.zip`,
    artifactName,
    readme,
    zipBytes,
    artifactBytes,
  };
}

function deriveMods(blockIds: string[]): { mod: string; label: string; recommendedVersion: string; blocks: string[] }[] {
  const map = new Map<string, { mod: string; label: string; recommendedVersion: string; blocks: string[] }>();
  const labels: Record<string, string> = {
    create: 'Create 机械动力', farmersdelight: 'Farmer’s Delight 农夫乐事',
    storagedrawers: 'Storage Drawers 储物抽屉', chipped: 'Chipped 更多装饰',
  };
  for (const id of new Set(blockIds)) {
    if (!id.includes(':') || id.startsWith('minecraft:')) continue;
    const mod = id.split(':')[0];
    const cur = map.get(mod);
    if (cur) { if (!cur.blocks.includes(id)) cur.blocks.push(id); }
    else map.set(mod, { mod, label: labels[mod] || mod, recommendedVersion: '请查看模组页面', blocks: [id] });
  }
  return [...map.values()];
}

export function unzipReadmeFromBundle(zipBytes: Uint8Array): string | null {
  try {
    const files = unzipSync(zipBytes);
    const entry = Object.keys(files).find((k) => k === '说明.txt');
    if (!entry) return null;
    return new TextDecoder().decode(files[entry]);
  } catch {
    return null;
  }
}

export type { ExportReadmeOpts };
