import { useState } from 'react';
import { Gamepad2, ChevronLeft, Upload, Download, Trash2, Save, FolderOpen, Layers } from 'lucide-react';
import { useApp } from '../components/AppContext';
import { VoxelViewer, type ViewerVoxel } from '../components/VoxelViewer';
import { downloadBytes } from '../components/Common';
import { encodeLitematic, emptyLitematic, type LitematicData } from '../lib/litematic';
import { commandsToLitematicVoxels } from '../lib/generators';
import { newId, saveProject } from '../lib/project-store';
import { zippedBlueprint } from '../lib/export-bundle';
import { modsUsedByBlocks } from '../lib/mod-blocks';
import { readFileBytes } from '../components/Common';
import { decodeLitematic, litematicToVoxels } from '../lib/litematic';
import { decodeMcStructure, decodeMcStructureToVoxels } from '../lib/mcstructure';
import type { DecodeRequest, DecodeResponse } from '../lib/decode.worker';
import type { CommandVoxel } from '../types';

let decodeWorker: Worker | null = null;
let decodeSeq = 0;

/** 在 Web Worker 中解码投影/结构，保持 UI 线程可响应（进度条不会卡在 35%） */
function decodeInWorker(bytes: Uint8Array, kind: DecodeRequest['kind'], name: string): Promise<DecodeResponse> {
  if (typeof Worker === 'undefined') {
    // 极老环境无 Worker 时降级为同步解码
    return Promise.resolve().then(() => {
      if (kind === 'litematic') {
        const data = decodeLitematic(bytes);
        const voxels = litematicToVoxels(data);
        return { id: 0, ok: true as const, kind: 'litematic' as const, data, voxels };
      }
      const mc = decodeMcStructure(bytes);
      const { blocks, sizeX, sizeY, sizeZ } = decodeMcStructureToVoxels(mc);
      return { id: 0, ok: true as const, kind: 'mcstructure' as const, blocks, sizeX, sizeY, sizeZ };
    }).catch((err) => ({ id: 0, ok: false as const, error: err instanceof Error ? err.message : '未知错误' }));
  }
  if (!decodeWorker) decodeWorker = new Worker(new URL('../lib/decode.worker.ts', import.meta.url), { type: 'module' });
  const worker = decodeWorker;
  const id = ++decodeSeq;
  return new Promise((resolve, reject) => {
    const onMessage = (e: MessageEvent<DecodeResponse>) => {
      if (e.data.id !== id) return;
      worker.removeEventListener('message', onMessage);
      worker.removeEventListener('error', onError);
      resolve(e.data);
    };
    const onError = () => {
      worker.removeEventListener('message', onMessage);
      worker.removeEventListener('error', onError);
      decodeWorker?.terminate();
      decodeWorker = null;
      reject(new Error('解码线程异常，请重试或缩小蓝图尺寸'));
    };
    worker.addEventListener('message', onMessage);
    worker.addEventListener('error', onError);
    worker.postMessage({ id, kind, name, bytes } satisfies DecodeRequest);
  });
}

export function Templates() {
  const { toast, requireUnlock, unlocked, gateLockedOut } = useApp();
  const isLocked = !unlocked || gateLockedOut;
  const [project, setProject] = useState<LitematicData | null>(null);
  const [voxels, setVoxels] = useState<ViewerVoxel[]>([]);
  const [name, setName] = useState('导入的工程');
  const [format, setFormat] = useState<'litematic' | 'mcstructure'>('litematic');
  const [importing, setImporting] = useState(false);
  const [progress, setProgress] = useState(0);
  const [errorInfo, setErrorInfo] = useState<{ title: string; message: string; suggestion: string } | null>(null);

  async function onFile(file: File) {
    setErrorInfo(null);
    if (/\.schematic$/i.test(file.name)) {
      const msg = { title: '暂不支持 .schematic 旧格式', message: '检测到旧版 .schematic 文件，当前仅支持 .litematic 与 .mcstructure。', suggestion: '请先用 WorldEdit / 转换工具转换为 .litematic 后再导入。' };
      setErrorInfo(msg);
      toast(msg.title, 'err');
      return;
    }
    if (file.size > 64 * 1024 * 1024) {
      toast('文件过大（超过 64MB）', 'err');
      return;
    }
    setImporting(true);
    setProgress(8);
    try {
      const bytes = await readFileBytes(file);
      setProgress(35);
      if (/\.litematic$/i.test(file.name)) {
        const res = await decodeInWorker(bytes, 'litematic', file.name);
        if (!res.ok) throw new Error(res.error);
        if (res.kind !== 'litematic') throw new Error('解码结果类型不匹配');
        setProgress(75);
        setProject(res.data);
        setVoxels(res.voxels);
        setName(res.data.name || file.name.replace(/\.[^.]+$/, ''));
        setFormat('litematic');
        toast(`已导入投影：${res.data.blocks.length} 个方块`, 'ok');
      } else if (/\.mcstructure$/i.test(file.name)) {
        const res = await decodeInWorker(bytes, 'mcstructure', file.name);
        if (!res.ok) throw new Error(res.error);
        if (res.kind !== 'mcstructure') throw new Error('解码结果类型不匹配');
        setProgress(75);
        const lite = emptyLitematic(file.name.replace(/\.[^.]+$/, ''), res.sizeX, res.sizeY, res.sizeZ);
        lite.palette = [...new Set(res.blocks.map((b) => b.block))].map((n) => ({ name: n }));
        lite.blocks = res.blocks.map((b) => ({ x: b.x, y: b.y, z: b.z, paletteIndex: lite.palette.findIndex((p) => p.name === b.block) }));
        setProject(lite);
        setVoxels(res.blocks.map((b, i) => ({ ...b, id: `v${i}` })));
        setName(lite.name);
        setFormat('mcstructure');
        toast(`已导入结构：${res.blocks.length} 个方块`, 'ok');
      } else {
        toast('请选择 .litematic 或 .mcstructure 文件（.schematic 需先转换）', 'err');
      }
      setProgress(100);
    } catch (err) {
      const raw = err instanceof Error ? err.message : '未知错误';
      const msg = /NBT|复合根|区域|size|palette|压缩|invalid|unexpected|offset|not.*zip|format/i.test(raw)
        ? { title: '蓝图文件可能已损坏', message: `解析失败：${raw}`, suggestion: '请确认文件是完整的 .litematic / .mcstructure，尝试重新导出后再导入。' }
        : { title: '文件解析失败', message: raw, suggestion: '请检查文件格式，或改用 .litematic / .mcstructure。' };
      setErrorInfo(msg);
      toast(msg.title, 'err');
    } finally {
      setImporting(false);
    }
  }

  function exportLite() {
    if (!requireUnlock()) return;
    if (!project) return;
    try {
      const bundle = zippedBlueprint({
        project, kind: 'litematic', mcVersion: '1.21.1', fallbackName: name,
        modsSummary: modsUsedByBlocks(project.palette.map((p) => p.name)),
      });
      downloadBytes(bundle.zipBytes, bundle.fileName, 'application/zip');
      toast(`已导出 ${bundle.fileName}（含说明.txt）`, 'ok');
    } catch (err) {
      toast(`导出失败：${err instanceof Error ? err.message : '未知错误'}`, 'err');
    }
  }

  function exportMc() {
    if (!requireUnlock()) return;
    if (!project) return;
    try {
      const bundle = zippedBlueprint({
        project, kind: 'mcstructure', mcVersion: '1.21.1', fallbackName: name,
        modsSummary: modsUsedByBlocks(project.palette.map((p) => p.name)),
      });
      downloadBytes(bundle.zipBytes, bundle.fileName, 'application/zip');
      toast(`已导出 ${bundle.fileName}（含说明.txt）`, 'ok');
    } catch (err) {
      toast(`导出失败：${err instanceof Error ? err.message : '未知错误'}`, 'err');
    }
  }

  async function save() {
    if (!requireUnlock()) return;
    if (!project) return;
    await saveProject({
      id: newId('tpl'), name, kind: 'projection', description: project.description || '导入的工程',
      updatedAt: Date.now(), blockCount: project.blocks.length, version: `v${project.version}`,
      sizeBytes: encodeLitematic(project).byteLength,
      payload: { project, spec: { prompt: project.description, name, width: project.sizeX, depth: project.sizeZ, height: project.sizeY, floors: 1, style: 'modern', palette: 'oak', version: '1.21.1', includeInterior: false } },
      files: [],
    });
    toast('已保存到项目库', 'ok');
  }

  // 将现有投影里的命令方块提取出来
  function extractCommands() {
    if (!requireUnlock()) return;
    if (!project) return;
    const cmds: CommandVoxel[] = commandsToLitematicVoxels(project);
    if (!cmds.length) { toast('这个工程里没有命令方块', 'info'); return; }
    saveProject({
      id: newId('cmd'), name: `${name} · 指令`, kind: 'command', description: `从工程提取 ${cmds.length} 个命令方块`,
      updatedAt: Date.now(), blockCount: cmds.length, version: '1.21.1', sizeBytes: 0,
      payload: { spec: { prompt: '', name: `${name} · 指令`, width: project.sizeX, height: project.sizeY, depth: project.sizeZ, reasoning: 'low', protection: 'none', direction: 'horizontal', version: '1.21.1' }, project, commands: cmds },
      files: [],
    });
    toast(`已提取 ${cmds.length} 个命令方块并保存`, 'ok');
  }

  return (
    <div className="workspace">
      <div className="panel">
        <h3>导入已有工程</h3>
        <p className="card-desc">解析 .litematic 投影或基岩 .mcstructure 结构，支持查看、转换、提取指令区并重新导出。</p>
        <label className={`btn primary ${isLocked ? 'disabled' : ''}`} style={{ width: '100%', opacity: isLocked ? 0.5 : 1, pointerEvents: isLocked ? 'none' : 'auto' }}>
          <Upload size={14} /> {importing ? '导入中…' : '选择文件'}
          <input type="file" accept=".litematic,.mcstructure,.schematic" hidden onChange={(e) => { const f = e.target.files?.[0]; if (f) onFile(f); e.target.value = ''; }} />
        </label>
        {importing && (
          <div className="mt-16">
            <div className="hint mb-8">正在读取并解析蓝图 {progress}%</div>
            <div className="progress"><div style={{ width: `${progress}%` }} /></div>
          </div>
        )}
        {errorInfo && (
          <div className="mt-16" style={{ border: '1px solid color-mix(in srgb, var(--danger) 45%, transparent)', borderRadius: 10, padding: 12 }}>
            <div style={{ fontWeight: 650, color: 'var(--danger)', fontSize: 13 }}>{errorInfo.title}</div>
            <div className="muted" style={{ fontSize: 12.5, marginTop: 4 }}>{errorInfo.message}</div>
            <div className="hint" style={{ marginTop: 6 }}>建议：{errorInfo.suggestion}</div>
          </div>
        )}
        <div className="field mt-16">
          <label>工程名称</label>
          <input className="input" value={name} onChange={(e) => setName(e.target.value)} />
        </div>
        <div className="grid grid-3" style={{ gap: 8 }}>
          <div className="field"><label>X</label><input className="input" value={project?.sizeX ?? '-'} readOnly /></div>
          <div className="field"><label>Y</label><input className="input" value={project?.sizeY ?? '-'} readOnly /></div>
          <div className="field"><label>Z</label><input className="input" value={project?.sizeZ ?? '-'} readOnly /></div>
        </div>
        <div className="hint">当前格式：{format === 'litematic' ? 'Java Litematic' : '基岩 McStructure'}</div>
        <div className="row wrap mt-16">
          <button className="btn" onClick={exportLite} disabled={!project || isLocked}><Download size={14} /> 导出 .litematic</button>
          <button className="btn" onClick={exportMc} disabled={!project || isLocked}><Download size={14} /> 导出 .mcstructure</button>
        </div>
        <div className="row wrap mt-8">
          <button className="btn" onClick={save} disabled={!project}><Save size={14} /> 保存工程</button>
          <button className="btn" onClick={extractCommands} disabled={!project}><Layers size={14} /> 提取命令方块</button>
        </div>
      </div>
      <div className="panel">
        <div className="row between mb-16">
          <h3 style={{ margin: 0 }}>预览</h3>
          {project && <span className="badge ok">{voxels.length} 方块 · {project.palette.length} 种方块状态</span>}
        </div>
        <VoxelViewer voxels={voxels} />
        {!project && (
          <div className="hint mt-16">支持标准 Litematic v6（regions/palette/blocks）与 McStructure format_version 1。</div>
        )}
        {project && (
          <div className="mt-16">
            <div className="card-title">方块调色板</div>
            <div className="row wrap" style={{ gap: 6 }}>
              {project.palette.slice(0, 24).map((p, i) => <span key={`${p.name}-${i}`} className="badge mono">{p.name.replace('minecraft:', '')}</span>)}
              {project.palette.length > 24 && <span className="badge">+{project.palette.length - 24}</span>}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

function safeName(name: string): string {
  return (name || 'project').replace(/[\\/:*?"<>|]+/g, '_').slice(0, 60);
}

void Gamepad2; void ChevronLeft; void Trash2; void FolderOpen;
