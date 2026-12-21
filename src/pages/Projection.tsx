import { useEffect, useMemo, useRef, useState } from 'react';
import {
  Box, Eye, Download, Save, RotateCcw, Layers, FlipHorizontal2, Move, Wrench,
  Upload, ShieldCheck, TriangleAlert, CircleAlert, Zap, Undo2, Redo2, Camera,
  History, Star, Lock, Gauge, Trash2,
} from 'lucide-react';
import { useApp } from '../components/AppContext';
import { VoxelViewer, type ViewerVoxel } from '../components/VoxelViewer';
import { downloadBytes, Modal } from '../components/Common';
import { litematicToVoxels, type LitematicData } from '../lib/litematic';
import { loadAiSettings, saveAiSettings } from '../lib/storage';
import { newId, saveProject } from '../lib/project-store';
import { askModel } from '../lib/ai-client';
import type { BuildingSpec } from '../types';
import {
  generateEnhancedBuilding, parseEnhancedSpec, buildingToBlocks, blocksToLitematicData,
  rotateBlocksBy, mirrorBlocks, stretchBlocks, translateBlocks,
  type EnhancedBuildingSpec, type BuildingFunction, type Block,
} from '../lib/enhanced-building';
import {
  replaceBlocksByNaturalLanguage, convertStyle, applyRegionOp, type RegionOp,
} from '../lib/batch-edit';
import {
  REDSTONE_TEMPLATES, matchRedstoneTemplates, buildRedstoneTemplate, validateRedstone,
  validateCommands, buildCompatReport, type RedstoneIssue,
} from '../lib/redstone';
import {
  importModBlocksFromJson, modsUsedByBlocks, BUILTIN_MOD_DEFS, resetCustomMods,
} from '../lib/mod-blocks';
import {
  UndoStack, buildExportReadme, type UndoState,
} from '../lib/export-undo';
import { zippedBlueprint } from '../lib/export-bundle';
import {
  MAX_SNAPSHOTS, listSnapshots, saveSnapshot, deleteSnapshot,
  checkStoragePressure, type ProjectSnapshot,
} from '../lib/snapshot-store';
import { loadFavorites, toggleFavorite, sortTemplatesByFavorites } from '../lib/redstone-favorites';

const STYLES: EnhancedBuildingSpec['style'][] = ['modern', 'chinese', 'medieval', 'scifi', 'japanese', 'pastoral', 'survival'];
const STYLE_LABEL: Record<string, string> = { modern: '现代', chinese: '古风', medieval: '中世纪', scifi: '科幻', japanese: '日式', pastoral: '田园', survival: '生存' };
const PALETTES: BuildingSpec['palette'][] = ['oak', 'stone', 'cherry'];
const PALETTE_LABEL: Record<BuildingSpec['palette'], string> = { oak: '橡木', stone: '石质', cherry: '樱花' };
const FUNCTIONS: BuildingFunction[] = ['house', 'survival_base', 'mob_farm', 'item_sorter', 'farm', 'warehouse', 'train_station', 'redstone_lab', 'mod_factory'];
const FUNCTION_LABEL: Record<string, string> = { house: '房屋', survival_base: '生存基地', mob_farm: '刷怪塔', item_sorter: '物品分类站', farm: '农场', warehouse: '仓库', train_station: '火车站', redstone_lab: '红石实验室', mod_factory: '模组工厂' };

const DEFAULT_SPEC: EnhancedBuildingSpec = {
  prompt: '', name: '我的小屋', width: 15, depth: 12, height: 10, floors: 2,
  style: 'modern', palette: 'oak', version: '1.21.1', includeInterior: true,
  buildingFunction: 'house', facing: 0, withStairs: true, survivalFriendly: false, useMods: false,
};

export function Projection() {
  const { toast, navigate, unlocked: gateUnlocked, gateLockedOut, requireUnlock, showError, clearError } = useApp();
  const [spec, setSpec] = useState<EnhancedBuildingSpec>(DEFAULT_SPEC);
  const [project, setProject] = useState<LitematicData | null>(null);
  const [busy, setBusy] = useState(false);
  const [layerMode, setLayerMode] = useState(false);
  const [layerIndex, setLayerIndex] = useState(0);
  const [showSignal, setShowSignal] = useState(false);
  const [perfMode, setPerfMode] = useState(false);
  const [replaceText, setReplaceText] = useState('');
  const [styleText, setStyleText] = useState('');
  const [issues, setIssues] = useState<RedstoneIssue[]>([]);
  const [compat, setCompat] = useState<ReturnType<typeof buildCompatReport> | null>(null);
  const [modSummary, setModSummary] = useState<ReturnType<typeof modsUsedByBlocks>>([]);
  const [modFile, setModFile] = useState<File | null>(null);
  const modInputRef = useRef<HTMLInputElement>(null);
  const [region, setRegion] = useState<RegionOp>({ x0: 0, y0: 0, z0: 0, x1: 3, y1: 3, z1: 3, action: 'delete' });
  const [favorites, setFavoritesState] = useState<string[]>(() => loadFavorites());
  const [snapshots, setSnapshots] = useState<ProjectSnapshot[]>([]);
  const [restoreConfirm, setRestoreConfirm] = useState<ProjectSnapshot | null>(null);

  const undoRef = useRef<UndoStack>(new UndoStack());
  const [, forceRender] = useState(0);
  const historyButtons = undoRef.current.size();
  void historyButtons;

  const isLocked = !gateUnlocked || gateLockedOut;
  const lockedTitle = gateLockedOut ? '连续输错 3 次，功能已锁定' : '输入密钥后解锁';
  const lockedHint = gateLockedOut ? '请到「我的」页面查看手动确认清空本地数据选项' : '点击「我的」输入密钥即可解锁生成、导出与编辑';

  const sortedTemplates = useMemo(() => sortTemplatesByFavorites(REDSTONE_TEMPLATES, favorites), [favorites]);

  const voxels: ViewerVoxel[] = useMemo(() => {
    if (!project) return [];
    const base = litematicToVoxels(project);
    if (!showSignal || !isRedstoneVisible(project)) return base;
    // 红石信号着色在展示层简化：对红石元件按是否有信号赋色
    const blocks = buildingToBlocks(project);
    const strength = new Map<string, number>();
    for (const b of blocks) {
      if (b.block.includes('redstone_torch')) strength.set(`${b.x},${b.y},${b.z}`, 15);
      else if (b.block === 'minecraft:redstone_wire') strength.set(`${b.x},${b.y},${b.z}`, 8);
      else if (b.block === 'minecraft:redstone_block') strength.set(`${b.x},${b.y},${b.z}`, 15);
    }
    return base.map((v) => ({ ...v, signal: strength.get(`${v.x},${v.y},${v.z}`) || 0 }));
  }, [project, showSignal]);

  const floorH = project ? Math.max(1, Math.floor(project.sizeY / Math.max(1, spec.floors))) : 1;
  const layerRange = project && layerMode ? { min: layerIndex * floorH, max: layerIndex === spec.floors - 1 ? project.sizeY : (layerIndex + 1) * floorH - 1 } : null;

  useEffect(() => {
    const onOpen = (e: Event) => {
      const detail = (e as CustomEvent<{ project: LitematicData; spec?: BuildingSpec }>).detail;
      if (!detail?.project) return;
      setProject(detail.project);
      if (detail.spec) setSpec({ ...DEFAULT_SPEC, ...detail.spec });
      undoRef.current.clear();
      forceRender((n) => n + 1);
      toast('已打开保存的投影工程', 'ok');
    };
    window.addEventListener('br-open-projection', onOpen);
    return () => window.removeEventListener('br-open-projection', onOpen);
  }, [toast]);

  useEffect(() => {
    if (!project) return;
    const blocks = buildingToBlocks(project);
    const cmds = litematicToVoxels(project)
      .filter((v) => v.block.includes('command_block'))
      .map((v, i) => ({ ...v, id: `c${i}`, command: v.properties?.command || 'say hi', commandKind: 'impulse' as const, conditional: false, auto: false, facing: 'east' as const }));
    setIssues(validateRedstone(blocks, cmds, spec.version));
    setCompat(buildCompatReport(blocks.map((b) => b.block), cmds.map((c) => ({ command: c.command })), spec.version));
    setModSummary(modsUsedByBlocks(blocks.map((b) => b.block)));
  }, [project, spec.version]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'z' && !e.shiftKey) {
        e.preventDefault(); doUndo();
      } else if ((e.ctrlKey || e.metaKey) && (e.key.toLowerCase() === 'y' || (e.shiftKey && e.key.toLowerCase() === 'z'))) {
        e.preventDefault(); doRedo();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [project, spec]);

  const patch = (p: Partial<EnhancedBuildingSpec>) => setSpec((prev) => ({ ...prev, ...p }));

  function currentState(): UndoState | null {
    if (!project) return null;
    return { blocks: buildingToBlocks(project), name: project.name };
  }

  function applyBlocks(blocks: Block[], message: string, push = true) {
    if (push) {
      const prev = currentState();
      if (prev) undoRef.current.push(prev);
    }
    setProject(blocksToLitematicData(blocks, spec.name, spec.prompt || '已编辑的投影'));
    forceRender((n) => n + 1);
    toast(message, 'ok');
  }

  function doUndo() {
    if (!requireUnlock()) return;
    const cur = currentState();
    if (!cur) return;
    const prev = undoRef.current.undo(cur);
    if (!prev) { toast('没有可撤销的操作', 'info'); return; }
    setProject(blocksToLitematicData(prev.blocks, prev.name, '撤销后的投影'));
    forceRender((n) => n + 1);
    toast('已撤销', 'ok');
  }

  function doRedo() {
    if (!requireUnlock()) return;
    const cur = currentState();
    if (!cur) return;
    const next = undoRef.current.redo(cur);
    if (!next) { toast('没有可重做的操作', 'info'); return; }
    setProject(blocksToLitematicData(next.blocks, next.name, '重做后的投影'));
    forceRender((n) => n + 1);
    toast('已重做', 'ok');
  }

  function generate() {
    if (!requireUnlock()) return;
    const prev = currentState();
    if (prev) undoRef.current.push(prev);
    const data = generateEnhancedBuilding(spec, spec.prompt);
    setProject(data);
    setLayerIndex(0);
    forceRender((n) => n + 1);
    toast(`已生成 ${data.blocks.length} 个方块`, 'ok');
  }

  async function aiEnhance() {
    if (!requireUnlock()) return;
    if (!spec.prompt.trim()) { toast('先写下你的建筑想法', 'err'); return; }
    const parsedLocal = parseEnhancedSpec(spec.prompt, spec);
    setSpec(parsedLocal);
    const settings = loadAiSettings();
    const provider = settings.baseUrl && settings.model
      ? { baseUrl: settings.baseUrl, model: settings.model, apiKey: settings.apiKey || '' }
      : null;
    if (!provider) {
      setProject(generateEnhancedBuilding(parsedLocal, spec.prompt));
      toast('未配置模型：已按关键词本地解析并生成', 'info');
      return;
    }
    setBusy(true);
    clearError();
    try {
      const reply = await askModel(
        `请根据描述提取 Minecraft 建筑参数，只输出 JSON：{"width":5-48,"depth":5-48,"height":4-64,"floors":1-8,"style":"modern|chinese|medieval|scifi|japanese|pastoral|survival","buildingFunction":"house|survival_base|mob_farm|item_sorter|farm|warehouse|train_station|redstone_lab|mod_factory"}。描述：${spec.prompt}`,
        { id: 'projection', label: '投影工坊', ...provider },
        '你是 Minecraft 建筑参数解析器，只输出合法 JSON。',
      );
      const match = reply.text.match(/\{[\s\S]*\}/);
      if (!match) throw new Error('模型返回内容不是合法 JSON');
      const parsed: Partial<EnhancedBuildingSpec> = JSON.parse(match[0]);
      const merged: EnhancedBuildingSpec = {
        ...parsedLocal,
        width: Number(parsed.width) || parsedLocal.width,
        depth: Number(parsed.depth) || parsedLocal.depth,
        height: Number(parsed.height) || parsedLocal.height,
        floors: Number(parsed.floors) || parsedLocal.floors,
        style: STYLES.includes(parsed.style as EnhancedBuildingSpec['style']) ? parsed.style! : parsedLocal.style,
        buildingFunction: FUNCTIONS.includes(parsed.buildingFunction as BuildingFunction) ? parsed.buildingFunction : parsedLocal.buildingFunction,
      };
      setSpec(merged);
      const prev = currentState();
      if (prev) undoRef.current.push(prev);
      setProject(generateEnhancedBuilding(merged, spec.prompt));
      toast('已结合模型解析并生成投影', 'ok');
    } catch (err) {
      const message = err instanceof Error ? err.message : '未知错误';
      showError({
        title: 'AI 解析失败，已切换本地生成',
        message,
        suggestion: '检查 AI 配置的 Base URL、模型名与 API Key；或直接使用本地关键词生成。',
      });
      setProject(generateEnhancedBuilding(parsedLocal, spec.prompt));
    } finally {
      setBusy(false);
    }
  }

  function transform(kind: 'rotate' | 'mirror' | 'stretchUp' | 'stretchDown' | 'move') {
    if (!requireUnlock()) return;
    if (!project) return;
    let blocks = buildingToBlocks(project);
    if (kind === 'rotate') blocks = rotateBlocksBy(blocks, 90);
    if (kind === 'mirror') blocks = mirrorBlocks(blocks, 'x');
    if (kind === 'stretchUp') blocks = stretchBlocks(blocks, 1.25, 1, 1.25);
    if (kind === 'stretchDown') blocks = stretchBlocks(blocks, 0.8, 1, 0.8);
    if (kind === 'move') blocks = translateBlocks(blocks, 2, 0, 2);
    applyBlocks(blocks, '已变换建筑');
  }

  function runReplace() {
    if (!requireUnlock()) return;
    if (!project) return;
    const res = replaceBlocksByNaturalLanguage(buildingToBlocks(project), replaceText);
    if (res.error) { toast(res.error, 'err'); return; }
    if (res.replaced === 0) { toast('没有方块被替换', 'info'); return; }
    applyBlocks(res.blocks, `已替换 ${res.replaced} 个方块`);
  }

  function runStyle() {
    if (!requireUnlock()) return;
    if (!project) return;
    const res = convertStyle(buildingToBlocks(project), styleText || '现代');
    if (res.error) { toast(res.error, 'err'); return; }
    applyBlocks(res.blocks, `风格已转换为 ${STYLE_LABEL[res.to] || res.to}（替换 ${res.replaced} 块）`);
  }

  function applyRegion() {
    if (!requireUnlock()) return;
    if (!project) return;
    const op = { ...region };
    if (op.action === 'replace' && (!op.from || !op.to)) { toast('替换需要填写源方块与目标方块 ID', 'err'); return; }
    const res = applyRegionOp(buildingToBlocks(project), op);
    if (res.error) { toast(res.error, 'err'); return; }
    applyBlocks(res.blocks, `区域操作完成（影响 ${res.replaced} 块）`);
  }

  function insertRedstone(id: string) {
    if (!requireUnlock()) return;
    if (!project) { toast('先生成一个建筑或投影，再插入机关', 'err'); return; }
    const tpl = REDSTONE_TEMPLATES.find((t) => t.id === id);
    if (!tpl) return;
    const built = buildRedstoneTemplate(tpl);
    const base = buildingToBlocks(project);
    undoRef.current.push({ blocks: base, name: project.name });
    const map = new Map<string, Block>();
    for (const b of base) map.set(`${b.x},${b.y},${b.z}`, b);
    for (const b of built.blocks) {
      map.set(`${b.x},${b.y},${b.z}`, {
        x: b.x, y: b.y, z: b.z, block: b.block,
        properties: b.meta ? Object.fromEntries(Object.entries(b.meta).map(([k, v]) => [k, String(v)])) : undefined,
      });
    }
    setProject(blocksToLitematicData([...map.values()], project.name, `已插入机关：${tpl.name}`));
    forceRender((n) => n + 1);
    toast(`已插入机关：${tpl.name}`, 'ok');
  }

  function generateRedstoneFromText() {
    if (!requireUnlock()) return;
    const text = replaceText || spec.prompt;
    const matched = matchRedstoneTemplates(text);
    if (!matched.length) { toast('没有匹配到机关模板，请试试“活塞自动门”“密码锁”“刷石机”等', 'err'); return; }
    if (!project) {
      const built = buildRedstoneTemplate(matched[0]);
      setProject(built.litematic);
    } else {
      insertRedstone(matched[0].id);
    }
  }

  async function onModFile(file: File) {
    if (!requireUnlock()) return;
    if (file.size > 2 * 1024 * 1024) {
      showError({ title: '模组定义表过大', message: '文件超过 2MB 上限。', suggestion: '请精简方块列表后重试，只保留本应用会用到的方块定义。' });
      return;
    }
    const text = await file.text();
    const res = importModBlocksFromJson(text);
    if (!res.ok) {
      showError({
        title: '模组 JSON 导入失败',
        message: res.errors.join('；') || '格式不符合要求',
        suggestion: '请使用 JSON 对象，包含 mod、label、blocks 数组，每个方块含 id、name、material、category，例如 {"mod":"mymod","blocks":[{"id":"mymod:magic_ore","name":"魔法矿石","material":"stone","category":"decor"}]}。',
      });
      toast('模组 JSON 格式错误，已显示解决建议', 'err');
      return;
    }
    setModFile(file);
    try {
      const existing = JSON.parse(localStorage.getItem('br_custom_mods_v1') || '[]') as { name: string; text: string }[];
      const next = [...existing.filter((x) => x.name !== file.name), { name: file.name, text }];
      localStorage.setItem('br_custom_mods_v1', JSON.stringify(next));
    } catch { /* 忽略存储失败 */ }
    toast(`已导入 ${res.imported} 个方块（${res.mods.join('、') || '自定义模组'}）`, 'ok');
  }

  function exportLitematic() {
    if (!requireUnlock()) return;
    if (!project) return;
    try {
      const bundle = zippedBlueprint({
        project, kind: 'litematic', mcVersion: spec.version,
        styleLabel: STYLE_LABEL[spec.style], styleKey: spec.style,
        functionLabel: FUNCTION_LABEL[spec.buildingFunction || 'house'], functionKey: spec.buildingFunction,
        modsSummary: modSummary, compat: compat?.issues || [],
        fallbackName: spec.name,
      });
      downloadBytes(bundle.zipBytes, bundle.fileName, 'application/zip');
      toast(`已导出 ${bundle.fileName}（含说明.txt）`, 'ok');
    } catch (err) {
      showError({ title: '导出失败', message: err instanceof Error ? err.message : '未知错误', suggestion: '请重新生成工程后再导出。' });
    }
  }

  function exportMcStructure() {
    if (!requireUnlock()) return;
    if (!project) return;
    try {
      const bundle = zippedBlueprint({
        project, kind: 'mcstructure', mcVersion: spec.version,
        styleLabel: STYLE_LABEL[spec.style], styleKey: spec.style,
        functionLabel: FUNCTION_LABEL[spec.buildingFunction || 'house'], functionKey: spec.buildingFunction,
        modsSummary: modSummary, compat: compat?.issues || [],
        fallbackName: spec.name,
      });
      downloadBytes(bundle.zipBytes, bundle.fileName, 'application/zip');
      toast(`已导出 ${bundle.fileName}（含说明.txt）`, 'ok');
    } catch (err) {
      showError({ title: '导出失败', message: err instanceof Error ? err.message : '未知错误', suggestion: '请确认工程大小，必要时先保存再重试。' });
    }
  }

  async function openSnapshots() {
    setSnapshots(await listSnapshots().catch(() => []));
  }

  async function createSnapshot() {
    if (!requireUnlock()) return;
    if (!project) { toast('先生成一个工程再创建快照', 'err'); return; }
    try {
      const snap = await saveSnapshot({
        projectId: 'current', name: `${spec.name} · 快照`, createdAt: Date.now(),
        blockCount: project.blocks.length, payload: { project, spec },
      });
      await openSnapshots();
      toast(`已创建快照（${new Date(snap.createdAt).toLocaleTimeString('zh-CN')}）`, 'ok');
    } catch (err) {
      showError({ title: '快照保存失败', message: err instanceof Error ? err.message : '未知错误', suggestion: '清理浏览器存储空间或先导出备份工程。' });
    }
  }

  async function restoreSnapshot(snap: ProjectSnapshot) {
    if (!requireUnlock()) return;
    const payload = snap.payload as { project?: LitematicData; spec?: EnhancedBuildingSpec } | undefined;
    if (!payload?.project) { toast('快照内容不可用', 'err'); setRestoreConfirm(null); return; }
    // 回退前把当前工程压入撤销栈，误回退可通过撤销恢复
    const prev = currentState();
    if (prev) undoRef.current.push(prev);
    setProject(payload.project);
    if (payload.spec) setSpec(payload.spec);
    setLayerIndex(0);
    setRestoreConfirm(null);
    forceRender((n) => n + 1);
    toast(`已回退到快照 ${new Date(snap.createdAt).toLocaleTimeString('zh-CN')}（可撤销）`, 'ok');
  }

  async function save() {
    if (!requireUnlock()) return;
    if (!project) return;
    try {
      const pressure = await checkStoragePressure();
      if (pressure.nearFull) {
        showError({
          title: '浏览器本地存储接近上限',
          message: `当前已使用约 ${Math.round(pressure.ratio * 100)}% 的可用配额。`,
          suggestion: '建议先把重要工程导出备份，再清理不需要的旧工程或快照。',
        });
      }
      const id = newId('proj');
      await saveProject({
        id, name: project.name, kind: 'projection', description: project.description,
        updatedAt: Date.now(), blockCount: project.blocks.length, version: spec.version,
        sizeBytes: project.blocks.length * 8, payload: { spec, project }, files: [],
      });
      toast('投影已保存到本地项目库', 'ok');
    } catch (err) {
      showError({ title: '保存失败', message: err instanceof Error ? err.message : '未知错误', suggestion: '请检查浏览器存储配额，或先导出工程备份。' });
    }
  }

  function onFavorite(id: string) {
    const next = toggleFavorite(id);
    setFavoritesState(next);
    toast(next.includes(id) ? '已收藏并置顶' : '已取消收藏', 'ok');
  }

  const errorCount = issues.filter((i) => i.severity === 'error').length;
  const warnCount = issues.filter((i) => i.severity === 'warning').length;
  const canUndo = undoRef.current.canUndo();
  const canRedo = undoRef.current.canRedo();

  return (
    <div className="workspace">
      <div className="panel">
        <h3>投影工坊 · 建筑参数</h3>
        {isLocked && (
          <div className="row" style={{ gap: 8, padding: '9px 11px', borderRadius: 10, marginBottom: 12, border: '1px solid color-mix(in srgb, var(--warning) 45%, transparent)', background: 'color-mix(in srgb, var(--warning) 10%, transparent)' }}>
            <Lock size={15} color="var(--warning)" />
            <div className="grow">
              <div style={{ fontWeight: 600, fontSize: 12.5 }}>{lockedTitle}</div>
              <div className="hint">{lockedHint}</div>
            </div>
            <button className="btn small" onClick={() => { navigate('settings'); requireUnlock(); }}>去我的</button>
          </div>
        )}
        <div className="field">
          <label>一句话描述</label>
          <textarea className="textarea" value={spec.prompt} placeholder="例如：两层古风庭院，樱花配色，带内饰和楼梯；或：生存基地 15x12x10" onChange={(e) => patch({ prompt: e.target.value })} />
        </div>
        <div className="field">
          <label>工程名</label>
          <input className="input" value={spec.name} onChange={(e) => patch({ name: e.target.value })} />
        </div>
        <div className="grid grid-3" style={{ gap: 10 }}>
          <div className="field">
            <label>宽 X</label>
            <input className="input" type="number" value={spec.width} min={5} max={48} onChange={(e) => patch({ width: Number(e.target.value) })} />
          </div>
          <div className="field">
            <label>深 Z</label>
            <input className="input" type="number" value={spec.depth} min={5} max={48} onChange={(e) => patch({ depth: Number(e.target.value) })} />
          </div>
          <div className="field">
            <label>高 Y</label>
            <input className="input" type="number" value={spec.height} min={4} max={64} onChange={(e) => patch({ height: Number(e.target.value) })} />
          </div>
        </div>
        <div className="field">
          <label>楼层数：{spec.floors}</label>
          <input type="range" min={1} max={8} value={spec.floors} onChange={(e) => patch({ floors: Number(e.target.value) })} style={{ width: '100%', accentColor: 'var(--accent)' }} />
        </div>
        <div className="field">
          <label>风格</label>
          <div className="row wrap" style={{ gap: 6 }}>
            {STYLES.map((s) => (
              <button key={s} className={`btn small ${spec.style === s ? 'primary' : 'ghost'}`} onClick={() => patch({ style: s })}>{STYLE_LABEL[s]}</button>
            ))}
          </div>
        </div>
        <div className="field">
          <label>建筑功能</label>
          <div className="row wrap" style={{ gap: 6 }}>
            {FUNCTIONS.map((f) => (
              <button key={f} className={`btn small ${spec.buildingFunction === f ? 'primary' : 'ghost'}`} onClick={() => patch({ buildingFunction: f })}>{FUNCTION_LABEL[f]}</button>
            ))}
          </div>
        </div>
        <div className="field">
          <label>配色</label>
          <div className="row wrap" style={{ gap: 6 }}>
            {PALETTES.map((p) => (
              <button key={p} className={`btn small ${spec.palette === p ? 'primary' : 'ghost'}`} onClick={() => patch({ palette: p })}>{PALETTE_LABEL[p]}</button>
            ))}
          </div>
        </div>
        <div className="field">
          <label>朝向</label>
          <div className="row wrap" style={{ gap: 6 }}>
            {([0, 90, 180, 270] as const).map((deg, i) => (
              <button key={deg} className={`btn small ${spec.facing === deg ? 'primary' : 'ghost'}`} onClick={() => patch({ facing: deg })}>{['东', '南', '西', '北'][i]}</button>
            ))}
          </div>
        </div>
        <div className="row wrap" style={{ gap: 6 }}>
          <button className={`btn small ${spec.includeInterior ? 'primary' : 'ghost'}`} onClick={() => patch({ includeInterior: !spec.includeInterior })}>
            <Eye size={13} /> 内饰/照明
          </button>
          <button className={`btn small ${spec.withStairs ? 'primary' : 'ghost'}`} onClick={() => patch({ withStairs: !spec.withStairs })}>
            <Layers size={13} /> 楼梯
          </button>
          <button className={`btn small ${spec.survivalFriendly ? 'primary' : 'ghost'}`} onClick={() => patch({ survivalFriendly: !spec.survivalFriendly })}>
            <ShieldCheck size={13} /> 生存友好
          </button>
          <button className={`btn small ${spec.useMods ? 'primary' : 'ghost'}`} onClick={() => patch({ useMods: !spec.useMods })}>
            <Wrench size={13} /> 模组方块
          </button>
        </div>
        <div className="row wrap mt-16">
          <button className="btn primary" onClick={generate} disabled={busy || isLocked} title={isLocked ? '需要先解锁' : undefined}><Box size={14} /> 生成投影</button>
          <button className="btn" onClick={aiEnhance} disabled={busy || isLocked} title={isLocked ? '需要先解锁' : undefined}>{busy ? '解析中…' : 'AI 解析描述'}</button>
        </div>
        <div className="hint mt-8">未配置模型时会本地解析关键词；生存友好会自动把创造专属方块替换为生存等价物。</div>
      </div>

      <div className="panel">
        <div className="row between mb-16">
          <h3 style={{ margin: 0 }}>3D 预览</h3>
          <div className="row wrap" style={{ gap: 6 }}>
            {project && <span className="badge ok">{project.blocks.length} 方块 · {project.sizeX}×{project.sizeY}×{project.sizeZ}</span>}
            <button className={`btn small ${layerMode ? 'primary' : 'ghost'}`} onClick={() => setLayerMode((v) => !v)}><Layers size={13} /> 分层</button>
            <button className={`btn small ${showSignal ? 'primary' : 'ghost'}`} onClick={() => setShowSignal((v) => !v)}><Zap size={13} /> 红石信号</button>
            <button className={`btn small ${perfMode || (project && project.blocks.length > 50000) ? 'primary' : 'ghost'}`} onClick={() => setPerfMode((v) => !v)} title="关闭抗锯齿与实时光影，超大蓝图自动启用">
              <Gauge size={13} /> 性能模式{project && project.blocks.length > 50000 ? '（自动）' : ''}
            </button>
          </div>
        </div>
        {layerMode && project && (
          <div className="row wrap mb-16">
            {Array.from({ length: spec.floors }, (_, i) => (
              <button key={i} className={`btn small ${layerIndex === i ? 'primary' : 'ghost'}`} onClick={() => setLayerIndex(i)}>第 {i + 1} 层</button>
            ))}
            <button className="btn ghost small" onClick={() => setLayerMode(false)}>显示全部</button>
          </div>
        )}
        <VoxelViewer voxels={voxels} layerRange={layerRange} showSignal={showSignal} performanceMode={perfMode} />

        <div className="row wrap mt-16">
          <button className="btn" onClick={exportLitematic} disabled={!project || isLocked} title={isLocked ? '需要先解锁' : undefined}><Download size={14} /> .litematic</button>
          <button className="btn" onClick={exportMcStructure} disabled={!project || isLocked} title={isLocked ? '需要先解锁' : undefined}><Download size={14} /> .mcstructure</button>
          <button className="btn" onClick={save} disabled={!project || isLocked}><Save size={14} /> 保存工程</button>
          <button className="btn ghost" onClick={() => { setSpec(DEFAULT_SPEC); setProject(null); undoRef.current.clear(); }} disabled={isLocked}><RotateCcw size={14} /> 重置</button>
          <button className="btn ghost" onClick={() => navigate('commands')}>去指令区工坊</button>
        </div>

        {project && (
          <>
            <div className="card-title mt-16">
              撤销 / 重做
              <span className="hint" style={{ marginLeft: 8, fontWeight: 400 }}>Ctrl+Z 撤销 · Ctrl+Y 重做 · 最多 20 步</span>
            </div>
            <div className="row wrap">
              <button className="btn small" onClick={doUndo} disabled={!canUndo || isLocked}><Undo2 size={13} /> 撤销</button>
              <button className="btn small" onClick={doRedo} disabled={!canRedo || isLocked}><Redo2 size={13} /> 重做</button>
            </div>
          </>
        )}
      </div>

      {project && (
        <div className="panel" style={{ gridColumn: '1 / -1' }}>
          <div className="row between wrap mb-16">
            <div>
              <div className="card-title">工程快照</div>
              <div className="card-desc" style={{ marginBottom: 0 }}>手动保存当前工程状态，最多保留 {MAX_SNAPSHOTS} 份；不做自动快照。</div>
            </div>
            <div className="row wrap">
              <button className="btn small" onClick={createSnapshot} disabled={isLocked}><Camera size={13} /> 创建快照</button>
              <button className="btn small ghost" onClick={openSnapshots}><History size={13} /> 刷新快照列表</button>
            </div>
          </div>
          {snapshots.length === 0 && <div className="hint">还没有快照。创建后可在列表中一键回退。</div>}
          {snapshots.map((s) => (
            <div key={s.id} className="row between" style={{ padding: '8px 0', borderBottom: '1px solid var(--border)' }}>
              <div className="grow">
                <div style={{ fontWeight: 600, fontSize: 13 }}>{s.name}</div>
                <div className="faint" style={{ fontSize: 11.5 }}>{new Date(s.createdAt).toLocaleString('zh-CN')} · {s.blockCount} 方块</div>
              </div>
              <div className="row" style={{ gap: 6 }}>
                <button className="btn small" onClick={() => setRestoreConfirm(s)} disabled={isLocked}>回退</button>
                <button className="btn danger small" onClick={async () => { await deleteSnapshot(s.id); await openSnapshots(); toast('已删除快照', 'ok'); }}><Trash2 size={13} /></button>
              </div>
            </div>
          ))}
        </div>
      )}

      {project && (
        <div className="panel" style={{ gridColumn: '1 / -1' }}>
          <div className="card-title">整体变换</div>
          <div className="row wrap">
            <button className="btn small" onClick={() => transform('rotate')} disabled={isLocked}><RotateCcw size={13} /> 旋转 90°</button>
            <button className="btn small" onClick={() => transform('mirror')} disabled={isLocked}><FlipHorizontal2 size={13} /> 左右镜像</button>
            <button className="btn small" onClick={() => transform('stretchUp')} disabled={isLocked}>拉伸 ×1.25</button>
            <button className="btn small" onClick={() => transform('stretchDown')} disabled={isLocked}>压缩 ×0.8</button>
            <button className="btn small" onClick={() => transform('move')} disabled={isLocked}><Move size={13} /> 平移 (+2,0,+2)</button>
          </div>

          <div className="card-title mt-16">批量替换 / 风格转换</div>
          <div className="row wrap">
            <input className="input grow" style={{ minWidth: 220 }} placeholder="把所有圆石换成深板岩圆石 / 把橡木木板换成石砖" value={replaceText} onChange={(e) => setReplaceText(e.target.value)} disabled={isLocked} />
            <button className="btn small" onClick={runReplace} disabled={isLocked}>执行替换</button>
          </div>
          <div className="row wrap mt-8">
            <input className="input grow" style={{ minWidth: 220 }} placeholder="把这个建筑换成现代风格" value={styleText} onChange={(e) => setStyleText(e.target.value)} disabled={isLocked} />
            <button className="btn small" onClick={runStyle} disabled={isLocked}>转换风格</button>
          </div>
          <div className="hint mt-8">支持正则：/cobblestone/gi 换成 deepslate_cobblestone；也可按材质（木、石）或功能（储物、机器）分类替换。</div>

          <div className="card-title mt-16">区域批量操作</div>
          <div className="row wrap" style={{ gap: 6 }}>
            {(['delete', 'fill', 'replace', 'move'] as const).map((a) => (
              <button key={a} className={`btn small ${region.action === a ? 'primary' : 'ghost'}`} onClick={() => setRegion((r) => ({ ...r, action: a }))} disabled={isLocked}>
                {a === 'delete' ? '删除' : a === 'fill' ? '填充' : a === 'replace' ? '替换' : '移动'}
              </button>
            ))}
          </div>
          <div className="row wrap mt-8" style={{ gap: 6 }}>
            {(['x0', 'y0', 'z0', 'x1', 'y1', 'z1'] as const).map((k) => (
              <input key={k} className="input" style={{ width: 64, padding: '6px 6px', fontSize: 12 }} type="number" title={k} value={region[k]} disabled={isLocked} onChange={(e) => setRegion((r) => ({ ...r, [k]: Number(e.target.value) || 0 }))} />
            ))}
            {region.action === 'fill' && <input className="input" style={{ width: 180 }} placeholder="填充方块 ID" value={region.block || ''} disabled={isLocked} onChange={(e) => setRegion((r) => ({ ...r, block: e.target.value }))} />}
            {region.action === 'replace' && (
              <>
                <input className="input" style={{ width: 150 }} placeholder="源方块 ID" value={region.from || ''} disabled={isLocked} onChange={(e) => setRegion((r) => ({ ...r, from: e.target.value }))} />
                <input className="input" style={{ width: 150 }} placeholder="目标方块 ID" value={region.to || ''} disabled={isLocked} onChange={(e) => setRegion((r) => ({ ...r, to: e.target.value }))} />
              </>
            )}
            {region.action === 'move' && (
              <>
                {(['dx', 'dy', 'dz'] as const).map((k) => (
                  <input key={k} className="input" style={{ width: 58, padding: '6px 6px', fontSize: 12 }} type="number" title={k} value={region[k] ?? 0} disabled={isLocked} onChange={(e) => setRegion((r) => ({ ...r, [k]: Number(e.target.value) || 0 }))} />
                ))}
              </>
            )}
            <button className="btn small" onClick={applyRegion} disabled={isLocked}>应用区域操作</button>
          </div>
          <div className="hint mt-8">坐标为方块包围盒（x0..x1, y0..y1, z0..z1），删除/替换只影响该区域内的方块。</div>
        </div>
      )}

      <div className="panel" style={{ gridColumn: '1 / -1' }}>
        <div className="row between wrap mb-16">
          <div>
            <div className="card-title">红石机关与模组方块</div>
            <div className="card-desc" style={{ marginBottom: 0 }}>机关模板可直接插入当前建筑；⭐ 收藏的模板自动置顶。</div>
          </div>
          <div className="row wrap">
            <button className="btn small" onClick={generateRedstoneFromText} disabled={isLocked}><Zap size={13} /> 按描述匹配机关</button>
            <button className="btn small" onClick={() => { setIssues(validateRedstone(project ? buildingToBlocks(project) : [], [])); toast('已重新校验', 'ok'); }}><ShieldCheck size={13} /> 本地校验</button>
            <button className="btn small" onClick={() => modInputRef.current?.click()} disabled={isLocked}><Upload size={13} /> 导入模组方块表</button>
            <input ref={modInputRef} type="file" accept=".json,application/json" hidden onChange={(e) => { const f = e.target.files?.[0]; if (f) onModFile(f); e.target.value = ''; }} />
            <button className="btn ghost small" onClick={() => { resetCustomMods(); setModFile(null); localStorage.removeItem('br_custom_mods_v1'); toast('已恢复内置模组库', 'ok'); }} disabled={isLocked}>恢复内置</button>
          </div>
        </div>
        <div className="row wrap" style={{ gap: 6 }}>
          {sortedTemplates.map((t) => (
            <div key={t.id} className="row" style={{ gap: 2, border: '1px solid var(--border)', borderRadius: 9, padding: '2px 4px' }}>
              <button className="btn small ghost" style={{ border: 0 }} onClick={() => onFavorite(t.id)} title={favorites.includes(t.id) ? '取消收藏' : '收藏并置顶'} aria-label="收藏模板">
                <Star size={13} fill={favorites.includes(t.id) ? 'var(--warning)' : 'none'} color={favorites.includes(t.id) ? 'var(--warning)' : 'var(--text-faint)'} />
              </button>
              <button className="btn small ghost" style={{ border: 0 }} title={t.description} onClick={() => insertRedstone(t.id)} disabled={isLocked}>{t.name}</button>
            </div>
          ))}
        </div>
        {modFile && <div className="hint mt-8">已导入：{modFile.name}</div>}
        <div className="row wrap mt-16" style={{ gap: 6 }}>
          {BUILTIN_MOD_DEFS.filter((m) => m.mod !== 'minecraft').map((m) => (
            <span key={m.mod} className="badge" title={`推荐版本：${m.recommendedVersion}`}>{m.label}</span>
          ))}
        </div>

        {project && (
          <>
            <div className="card-title mt-16">
              本地校验
              {issues.length === 0 && <span className="badge ok" style={{ marginLeft: 8 }}>结构未发现问题</span>}
              {errorCount > 0 && <span className="badge err" style={{ marginLeft: 8 }}>{errorCount} 个错误</span>}
              {warnCount > 0 && <span className="badge warn" style={{ marginLeft: 8 }}>{warnCount} 个提醒</span>}
            </div>
            {issues.length === 0 && <div className="hint">静态校验通过。仅覆盖结构连通、朝向、延迟与命令语法/版本，不模拟游戏内实时红石时序。</div>}
            {issues.map((i, idx) => (
              <div key={idx} className="row" style={{ gap: 7, padding: '5px 0', fontSize: 12.5 }}>
                {i.severity === 'error' ? <CircleAlert size={14} color="var(--danger)" /> : <TriangleAlert size={14} color="var(--warning)" />}
                <span>{i.message}{i.line ? `（第 ${i.line} 行）` : ''}</span>
              </div>
            ))}

            <div className="card-title mt-16">版本兼容报告</div>
            <div className="hint">目标版本 {spec.version}（Java / 基岩均按方块 ID 与命令语法检查；基岩版部分状态与 Java 不同，导入前请实机验证）。</div>
            {compat && compat.issues.length === 0 && <div className="hint mt-8">未发现与 {spec.version} 冲突的方块或命令。</div>}
            {compat && compat.issues.map((c, idx) => (
              <div key={idx} className="row" style={{ gap: 7, padding: '5px 0', fontSize: 12.5 }}>
                <TriangleAlert size={14} color="var(--warning)" />
                <span><strong className="mono">{c.block}</strong>：{c.reason}。建议：{c.suggestion}</span>
              </div>
            ))}

            <div className="card-title mt-16">用到的模组</div>
            {modSummary.length === 0 && <div className="hint">当前工程只使用原版方块。</div>}
            {modSummary.map((m) => (
              <div key={m.mod} className="row wrap" style={{ gap: 7, padding: '5px 0', fontSize: 12.5 }}>
                <span className="badge">{m.label}</span>
                <span className="faint">推荐版本：{m.recommendedVersion} · 方块：{m.blocks.map((b) => b.split(':')[1]).join('、')}</span>
              </div>
            ))}
            <div className="hint mt-8">模组提示仅列出依赖，不保证游戏内可运行；请安装对应模组与版本后使用。</div>
          </>
        )}
      </div>

      {restoreConfirm && (
        <Modal
          title="确认回退快照"
          onClose={() => setRestoreConfirm(null)}
          footer={(
            <>
              <button className="btn ghost" onClick={() => setRestoreConfirm(null)}>取消</button>
              <button className="btn primary" onClick={() => restoreSnapshot(restoreConfirm)}>确认回退</button>
            </>
          )}
        >
          <p className="card-desc">将回退到快照「{restoreConfirm.name}」（{new Date(restoreConfirm.createdAt).toLocaleString('zh-CN')} · {restoreConfirm.blockCount} 方块）。</p>
          <p className="hint">当前工程会先压入撤销栈，回退后仍可用 Ctrl+Z 撤销恢复，不会直接丢弃。</p>
        </Modal>
      )}
    </div>
  );
}

function isRedstoneVisible(project: LitematicData): boolean {
  const ids = project.palette.map((p) => p.name);
  return ids.some((id) => id.includes('redstone') || id.includes('repeater') || id.includes('comparator'));
}

void buildExportReadme;
void saveAiSettings;
void validateCommands;
void BUILTIN_MOD_DEFS;
void Trash2;
