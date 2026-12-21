import { useEffect, useMemo, useState } from 'react';
import { Terminal, Download, Save, RotateCcw, Plus, Trash2, ShieldCheck, AlertTriangle, XCircle } from 'lucide-react';
import { validateCommands } from '../lib/redstone';
import { zippedBlueprint } from '../lib/export-bundle';
import { useApp } from '../components/AppContext';
import { VoxelViewer, type ViewerVoxel } from '../components/VoxelViewer';
import { downloadBytes } from '../components/Common';
import { generateCommandArea, commandsToProjectionLitematic, commandsToLitematicVoxels } from '../lib/generators';
import { encodeLitematic, type LitematicData } from '../lib/litematic';
import { encodeMcStructure, voxelsToMcStructure } from '../lib/mcstructure';
import { newId, saveProject } from '../lib/project-store';
import type { CommandSpec, CommandVoxel } from '../types';

export function Commands() {
  const { toast, navigate, requireUnlock, unlocked, gateLockedOut, showError } = useApp();
  const isLocked = !unlocked || gateLockedOut;
  const [spec, setSpec] = useState<CommandSpec>({
    prompt: '', name: '指令区工程', width: 9, height: 4, depth: 9,
    reasoning: 'low', protection: 'none', direction: 'horizontal', version: '1.21.1',
  });
  const [project, setProject] = useState<LitematicData | null>(null);
  const [commands, setCommands] = useState<CommandVoxel[]>([]);
  const [selected, setSelected] = useState<number | null>(null);

  const patch = (p: Partial<CommandSpec>) => setSpec((prev) => ({ ...prev, ...p }));

  useEffect(() => {
    const onOpen = (e: Event) => {
      const detail = (e as CustomEvent<{ project: LitematicData; spec?: CommandSpec; commands: CommandVoxel[] }>).detail;
      if (!detail?.project) return;
      setProject(detail.project);
      setCommands(detail.commands || []);
      if (detail.spec) setSpec(detail.spec);
      setSelected(null);
      toast('已打开保存的指令区工程', 'ok');
    };
    window.addEventListener('br-open-command', onOpen);
    return () => window.removeEventListener('br-open-command', onOpen);
  }, [toast]);

  // 若手动改过命令，优先展示手动版本
  const voxels: ViewerVoxel[] = useMemo(() => {
    if (project && commands.length) return commandsToLitematicVoxels(project).length ? commands : commandsToLitematicVoxels(project);
    return [];
  }, [project, commands]);

  function generate() {
    if (!requireUnlock()) return;
    const { litematic, commands: cmds } = generateCommandArea(spec);
    setProject(litematic);
    setCommands(cmds);
    setSelected(null);
    toast(`已生成 ${cmds.length} 个命令方块`, 'ok');
  }

  function updateCommand(index: number, command: string) {
    setCommands((prev) => {
      const next = prev.map((c, i) => i === index ? { ...c, command } : c);
      if (project) {
        // 同步回投影数据
        const rebuilt = commandsToProjectionLitematic(next, { x: project.sizeX, y: project.sizeY, z: project.sizeZ }, project.name);
        setProject({ ...project, palette: rebuilt.palette, blocks: rebuilt.blocks });
      }
      return next;
    });
  }

  function removeCommand(index: number) {
    const next = commands.filter((_, i) => i !== index);
    setCommands(next);
    if (project) {
      const rebuilt = commandsToProjectionLitematic(next, { x: project.sizeX, y: project.sizeY, z: project.sizeZ }, project.name);
      setProject({ ...project, palette: rebuilt.palette, blocks: rebuilt.blocks });
    }
    setSelected(null);
  }

  function exportLitematic() {
    if (!requireUnlock()) return;
    if (!project) return;
    try {
      const bundle = zippedBlueprint({
        project, kind: 'litematic', mcVersion: spec.version,
        functionLabel: '指令区', fallbackName: spec.name,
      });
      downloadBytes(bundle.zipBytes, bundle.fileName, 'application/zip');
      toast(`已导出 ${bundle.fileName}（含说明.txt）`, 'ok');
    } catch (err) {
      showError({ title: '导出失败', message: err instanceof Error ? err.message : '未知错误', suggestion: '请重新生成指令区工程后再导出。' });
    }
  }

  function exportMcStructure() {
    if (!requireUnlock()) return;
    if (!project) return;
    try {
      const bundle = zippedBlueprint({
        project, kind: 'mcstructure', mcVersion: spec.version,
        functionLabel: '指令区', fallbackName: spec.name,
      });
      downloadBytes(bundle.zipBytes, bundle.fileName, 'application/zip');
      toast(`已导出 ${bundle.fileName}（含说明.txt）`, 'ok');
    } catch (err) {
      showError({ title: '导出失败', message: err instanceof Error ? err.message : '未知错误', suggestion: '请确认工程大小后重试。' });
    }
  }

  async function save() {
    if (!requireUnlock()) return;
    if (!project) return;
    try {
      const id = newId('cmd');
      await saveProject({
        id, name: project.name, kind: 'command', description: project.description,
        updatedAt: Date.now(), blockCount: commands.length, version: spec.version,
        sizeBytes: encodeLitematic(project).byteLength,
        payload: { spec, project, commands }, files: [],
      });
      toast('指令区工程已保存', 'ok');
    } catch (err) {
      showError({ title: '保存失败', message: err instanceof Error ? err.message : '未知错误', suggestion: '请检查浏览器存储空间或先导出备份。' });
    }
  }

  const current = selected !== null ? commands[selected] : null;
  const [checkIssues, setCheckIssues] = useState<{ severity: 'error' | 'warning'; message: string; line?: number }[]>([]);
  const [checked, setChecked] = useState(false);

  function runCheck() {
    const issues = validateCommands(commands, spec.version);
    setCheckIssues(issues);
    setChecked(true);
    const errors = issues.filter((i) => i.severity === 'error').length;
    toast(errors ? `检测完成：${errors} 个错误，${issues.length - errors} 个提醒` : `检测完成：${issues.length} 个提醒，无错误`, errors ? 'err' : 'ok');
  }

  return (
    <div className="workspace">
      <div className="panel">
        <h3>指令区工坊 · 参数</h3>
        <div className="field">
          <label>需求描述（决定生成哪些指令）</label>
          <textarea className="textarea" value={spec.prompt} placeholder="例如：回城传送、发装备礼包、清理掉落物" onChange={(e) => patch({ prompt: e.target.value })} />
        </div>
        <div className="field">
          <label>工程名</label>
          <input className="input" value={spec.name} onChange={(e) => patch({ name: e.target.value })} />
        </div>
        <div className="grid grid-3" style={{ gap: 10 }}>
          <div className="field">
            <label>宽 X</label><input className="input" type="number" value={spec.width} min={3} max={64} onChange={(e) => patch({ width: Number(e.target.value) })} />
          </div>
          <div className="field">
            <label>高 Y</label><input className="input" type="number" value={spec.height} min={3} max={24} onChange={(e) => patch({ height: Number(e.target.value) })} />
          </div>
          <div className="field">
            <label>深 Z</label><input className="input" type="number" value={spec.depth} min={3} max={64} onChange={(e) => patch({ depth: Number(e.target.value) })} />
          </div>
        </div>
        <div className="field">
          <label>排布方向</label>
          <div className="row" style={{ gap: 6 }}>
            <button className={`btn small ${spec.direction === 'horizontal' ? 'primary' : 'ghost'}`} onClick={() => patch({ direction: 'horizontal' })}>水平</button>
            <button className={`btn small ${spec.direction === 'vertical' ? 'primary' : 'ghost'}`} onClick={() => patch({ direction: 'vertical' })}>垂直循环</button>
          </div>
        </div>
        <div className="field">
          <label>防误触保护</label>
          <div className="row wrap" style={{ gap: 6 }}>
            {(['none', 'bedrock', 'barrier'] as const).map((p) => (
              <button key={p} className={`btn small ${spec.protection === p ? 'primary' : 'ghost'}`} onClick={() => patch({ protection: p })}>
                {p === 'none' ? '关闭' : p === 'bedrock' ? '基岩' : '屏障'}
              </button>
            ))}
          </div>
        </div>
        <button className="btn primary" style={{ width: '100%' }} onClick={generate} disabled={isLocked}><Terminal size={14} /> 生成指令区</button>
        <button className="btn mt-8" style={{ width: '100%' }} onClick={runCheck}><ShieldCheck size={14} /> 语法与版本检测</button>
        <div className="hint mt-8">指令基于模板规则生成；本地检测命令 ID、参数、选择器、坐标与版本差异，不模拟游戏内执行。</div>
      </div>

      <div className="panel">
        <div className="row between mb-16">
          <h3 style={{ margin: 0 }}>命令方块列表</h3>
          {project && <span className="badge ok">{commands.length} 个命令方块</span>}
        </div>
        <VoxelViewer voxels={voxels} />

        {!project && (
          <div className="empty">
            <Terminal size={28} color="var(--text-faint)" />
            <div>生成后可直接编辑每条指令</div>
          </div>
        )}

        {project && (
          <>
            <div className="grid" style={{ gap: 8, marginTop: 16 }}>
              {commands.map((cmd, i) => (
                <div key={cmd.id} className={`row between`} style={{
                  padding: '9px 11px', borderRadius: 10,
                  border: `1px solid ${selected === i ? 'var(--accent)' : 'var(--border)'}`,
                  background: 'var(--bg-elev)',
                }}>
                  <div className="grow" style={{ minWidth: 0 }}>
                    <div className="row" style={{ gap: 6 }}>
                      <span className="badge">{cmd.commandKind === 'impulse' ? '脉冲' : cmd.commandKind === 'chain' ? '连锁' : '循环'}</span>
                      <span className="faint mono" style={{ fontSize: 11 }}>{cmd.x},{cmd.y},{cmd.z}</span>
                      {cmd.conditional && <span className="badge">条件</span>}
                    </div>
                    <input
                      className="input mono" value={cmd.command}
                      style={{ marginTop: 6, fontSize: 12, padding: '6px 8px' }}
                      onChange={(e) => updateCommand(i, e.target.value)}
                      onFocus={() => setSelected(i)}
                    />
                  </div>
                  <button className="btn ghost small" onClick={() => removeCommand(i)}><Trash2 size={13} /></button>
                </div>
              ))}
            </div>
            <div className="row wrap mt-16">
              <button className="btn" onClick={exportLitematic} disabled={isLocked}><Download size={14} /> .litematic</button>
              <button className="btn" onClick={exportMcStructure} disabled={isLocked}><Download size={14} /> .mcstructure</button>
              <button className="btn" onClick={save} disabled={isLocked}><Save size={14} /> 保存工程</button>
              <button className="btn ghost" onClick={() => { setProject(null); setCommands([]); setSelected(null); }} disabled={isLocked}><RotateCcw size={14} /> 重置</button>
              <button className="btn ghost" onClick={() => navigate('projection')}>去投影工坊</button>
            </div>
            {checked && (
              <div className="mt-16">
                <div className="card-title" style={{ fontSize: 13 }}>
                  检测结果
                  {checkIssues.length === 0 && <span className="badge ok" style={{ marginLeft: 8 }}>全部通过</span>}
                </div>
                {checkIssues.map((issue, idx) => (
                  <div key={idx} className="row" style={{ gap: 7, padding: '5px 0', fontSize: 12.5 }}>
                    {issue.severity === 'error'
                      ? <XCircle size={14} color="var(--danger)" />
                      : <AlertTriangle size={14} color="var(--warning)" />}
                    <span>{issue.message}{issue.line ? `（第 ${issue.line} 行）` : ''}</span>
                  </div>
                ))}
              </div>
            )}
            {current && (
              <div className="mt-16">
                <div className="card-title" style={{ fontSize: 13 }}>当前选中方块</div>
                <div className="row wrap">
                  <span className="badge">类型：{current.commandKind}</span>
                  <span className="badge">朝向：{current.facing}</span>
                  <span className="badge">自动：{current.auto ? '是' : '否'}</span>
                </div>
              </div>
            )}
          </>
        )}
      </div>
    </div>
  );
}

function safeName(name: string): string {
  return (name || 'command-area').replace(/[\\/:*?"<>|]+/g, '_').slice(0, 60);
}
