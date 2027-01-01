import { useCallback, useEffect, useRef, useState } from 'react';
import type { UnlistenFn } from '@tauri-apps/api/event';
import {
  launcherApi,
  normalizeError,
  onTaskCancelled,
  onTaskDone,
  onTaskError,
  onTaskProgress,
  formatBytes,
  PHASE_LABEL,
  type InstanceOut,
  type ModpackInspectOut,
  type ModpackInstallResult,
  type PickDirOut,
  type PickFileOut,
} from '../lib/launcher-api';

type TargetMode = 'new' | 'existing';

export function Modpacks() {
  const [instances, setInstances] = useState<InstanceOut[]>([]);
  const [instanceId, setInstanceId] = useState('');
  const [targetMode, setTargetMode] = useState<TargetMode>('new');
  const [storageMode, setStorageMode] = useState<'shared' | 'isolated'>('isolated');
  const [pickedDir, setPickedDir] = useState<PickDirOut | null>(null);
  const [instanceName, setInstanceName] = useState('');
  const [pickingDir, setPickingDir] = useState(false);

  const [file, setFile] = useState<PickFileOut | null>(null);
  const [pickingFile, setPickingFile] = useState(false);
  const [inspecting, setInspecting] = useState(false);
  const [pack, setPack] = useState<ModpackInspectOut | null>(null);
  const [inspectError, setInspectError] = useState('');

  const [activeTaskId, setActiveTaskId] = useState('');
  const [starting, setStarting] = useState(false);
  const [progress, setProgress] = useState<{ done: number; total: number; phase: string; speed: number } | null>(null);
  const [result, setResult] = useState<ModpackInstallResult | null>(null);
  const [taskError, setTaskError] = useState('');

  const taskIdRef = useRef<string>('');
  const [, setRefreshTick] = useState(0);

  const loadInstances = useCallback(() => {
    launcherApi
      .instanceList()
      .then((list) => {
        setInstances(list);
        setInstanceId((prev) => {
          if (prev && list.some((i) => i.instanceId === prev)) return prev;
          const firstClient = list.find((i) => i.instanceType === 'client');
          return firstClient ? firstClient.instanceId : '';
        });
      })
      .catch(() => {});
  }, []);

  useEffect(() => {
    loadInstances();
  }, [loadInstances]);

  useEffect(() => {
    let disposed = false;
    const unlistens: UnlistenFn[] = [];
    (async () => {
      const u1 = await onTaskProgress((p) => {
        if (taskIdRef.current !== p.taskId) return;
        setProgress({ done: p.done, total: p.total, phase: p.phase, speed: p.speed });
      });
      const u2 = await onTaskDone((d) => {
        if (taskIdRef.current !== d.taskId) return;
        setResult((d.result || {}) as unknown as ModpackInstallResult);
        setProgress(null);
        taskIdRef.current = '';
        setActiveTaskId('');
        loadInstances();
        setRefreshTick((n) => n + 1);
      });
      const u3 = await onTaskError((e) => {
        if (taskIdRef.current !== e.taskId) return;
        setTaskError(`${e.code}：${e.message}`);
        setProgress(null);
        taskIdRef.current = '';
        setActiveTaskId('');
      });
      const u4 = await onTaskCancelled((c) => {
        if (!taskIdRef.current || c.taskId !== taskIdRef.current) return;
        setTaskError('任务已取消，已回滚本次写入');
        setProgress(null);
        taskIdRef.current = '';
        setActiveTaskId('');
      });
      if (disposed) {
        u1(); u2(); u3(); u4();
      } else {
        unlistens.push(u1, u2, u3, u4);
      }
    })();
    return () => {
      disposed = true;
      unlistens.forEach((u) => u());
    };
  }, [loadInstances]);

  const pickDirectory = async () => {
    setInspectError('');
    setPickingDir(true);
    try {
      const purpose = storageMode === 'shared' ? 'game_root' : 'instance_dir';
      const out = await launcherApi.pickDir('选择整合包安装目录', purpose, 'readwrite');
      setPickedDir(out);
    } catch (e) {
      setPickedDir(null);
      setInspectError(normalizeError(e).message);
    } finally {
      setPickingDir(false);
    }
  };

  const pickAndInspect = async (kind: 'mrpack' | 'zip') => {
    setInspectError('');
    setPack(null);
    setResult(null);
    setTaskError('');
    setPickingFile(true);
    try {
      const picked =
        kind === 'mrpack'
          ? await launcherApi.pickFile('选择 Modrinth 整合包 (.mrpack)', 'import_mrpack')
          : await launcherApi.pickFile('选择压缩包（检测 CurseForge 整合包）', 'import_resource', ['.zip']);
      const f = 'fileId' in picked ? picked : picked.files[0];
      if (!f) return;
      setFile(f);
      setInspecting(true);
      const out = await launcherApi.modpackInspect(f.fileId);
      setPack(out);
    } catch (e) {
      const info = normalizeError(e);
      setInspectError(`${info.code ? `${info.code}：` : ''}${info.message}`);
    } finally {
      setPickingFile(false);
      setInspecting(false);
    }
  };

  const startInstall = async () => {
    if (!file) return;
    setInspectError('');
    setTaskError('');
    setResult(null);
    setProgress(null);
    setStarting(true);
    try {
      const payload: {
        fileId: string;
        targetMode: TargetMode;
        instanceId?: string;
        dirId?: string;
        storageMode?: 'shared' | 'isolated';
        instanceName?: string;
      } = { fileId: file.fileId, targetMode };
      if (targetMode === 'existing') {
        if (!instanceId) {
          setInspectError('请选择一个现有实例');
          return;
        }
        payload.instanceId = instanceId;
      } else {
        if (!pickedDir) {
          setInspectError('请先选择安装目录');
          return;
        }
        payload.dirId = pickedDir.dirId;
        payload.storageMode = storageMode;
        if (instanceName.trim()) payload.instanceName = instanceName.trim();
      }
      const out = await launcherApi.modpackInstall(payload);
      taskIdRef.current = out.taskId;
      setActiveTaskId(out.taskId);
    } catch (e) {
      const info = normalizeError(e);
      setInspectError(`${info.code ? `${info.code}：` : ''}${info.message}`);
    } finally {
      setStarting(false);
    }
  };

  const cancelTask = async () => {
    if (!activeTaskId) return;
    try {
      await launcherApi.taskCancel(activeTaskId, true);
    } catch (e) {
      setTaskError(normalizeError(e).message);
    }
  };

  const ratio = progress && progress.total > 0 ? Math.min(1, progress.done / progress.total) : 0;
  const selectedInstance = instances.find((i) => i.instanceId === instanceId) || null;

  return (
    <div>
      <div className="card">
        <div className="card-title">整合包安装（Modrinth .mrpack）</div>
        <div className="card-desc">
          真下载、真解压、真落位；按 files[] 校验 sha1 + sha512，按 overrides → client-overrides 分层落位并剥掉目录前缀；
          客户端安装不应用 server-overrides。拖入 CurseForge 压缩包会明确提示暂不支持安装。
        </div>
        <div className="row wrap" style={{ gap: 8, marginTop: 10 }}>
          <button className="btn primary" disabled={pickingFile || inspecting} onClick={() => void pickAndInspect('mrpack')}>
            {pickingFile || inspecting ? '解析中…' : '选择 .mrpack 导入'}
          </button>
          <button className="btn small" disabled={pickingFile || inspecting} onClick={() => void pickAndInspect('zip')}>
            选择 .zip（检测 CurseForge）
          </button>
        </div>
        {file && <div className="hint" style={{ marginTop: 8 }}>已选文件：{file.fileName}（{formatBytes(file.sizeBytes)}）</div>}
        {inspectError && (
          <div className="hint" style={{ color: 'var(--danger)', marginTop: 10, whiteSpace: 'pre-wrap' }}>{inspectError}</div>
        )}
      </div>

      {pack && (
        <div className="card" style={{ marginTop: 14 }}>
          <div className="row between wrap" style={{ gap: 8 }}>
            <div>
              <div className="card-title" style={{ marginBottom: 2 }}>{pack.name}</div>
              <div className="muted" style={{ fontSize: 12.5 }}>
                versionId：{pack.versionId || '未声明'} · Minecraft {pack.minecraftVersion} · 加载器 {pack.loaderType}
                {pack.loaderVersion ? ` ${pack.loaderVersion}` : ''}
              </div>
            </div>
            <span className="badge">formatVersion {pack.formatVersion}</span>
          </div>
          {pack.summary && <div className="muted" style={{ marginTop: 8 }}>{pack.summary}</div>}
          <div className="row wrap" style={{ gap: 10, marginTop: 12 }}>
            <div className="card" style={{ flex: '1 1 150px', padding: 12 }}>
              <div className="muted" style={{ fontSize: 11.5 }}>files 条数</div>
              <strong>{pack.filesCount}</strong>
              <div className="hint">将安装 {pack.installFilesCount} 个</div>
            </div>
            <div className="card" style={{ flex: '1 1 150px', padding: 12 }}>
              <div className="muted" style={{ fontSize: 11.5 }}>下载体积</div>
              <strong>{formatBytes(pack.downloadBytes)}</strong>
              <div className="hint">按 files[].fileSize 估算</div>
            </div>
            <div className="card" style={{ flex: '1 1 150px', padding: 12 }}>
              <div className="muted" style={{ fontSize: 11.5 }}>overrides</div>
              <strong>{pack.overridesCount}</strong>
              <div className="hint">client-overrides {pack.clientOverridesCount}</div>
            </div>
          </div>
          {pack.unknownDependencies.length > 0 && (
            <div className="hint" style={{ marginTop: 10 }}>
              未识别的 dependencies key（已忽略并记录）：{pack.unknownDependencies.join('、')}
            </div>
          )}
          {pack.skippedFiles.length > 0 && (
            <div style={{ marginTop: 10 }}>
              <div className="hint">客户端跳过（env.client=unsupported）：{pack.skippedFiles.length} 个</div>
              <ul className="hint" style={{ margin: '4px 0 0 18px' }}>
                {pack.skippedFiles.slice(0, 12).map((s) => (
                  <li key={s.path}>{s.path} — {s.reason}</li>
                ))}
                {pack.skippedFiles.length > 12 && <li>… 其余 {pack.skippedFiles.length - 12} 个见安装结果</li>}
              </ul>
            </div>
          )}

          <div style={{ marginTop: 16 }}>
            <div className="row" style={{ gap: 8, marginBottom: 10 }}>
              <button
                className={`btn small ${targetMode === 'new' ? 'primary' : 'ghost'}`}
                onClick={() => setTargetMode('new')}
                disabled={!!activeTaskId}
              >
                装到新实例
              </button>
              <button
                className={`btn small ${targetMode === 'existing' ? 'primary' : 'ghost'}`}
                onClick={() => setTargetMode('existing')}
                disabled={!!activeTaskId}
              >
                装到现有实例
              </button>
            </div>

            {targetMode === 'new' ? (
              <div>
                <div className="row wrap" style={{ gap: 10, alignItems: 'flex-end' }}>
                  <div className="field" style={{ marginBottom: 0 }}>
                    <label>存储模式</label>
                    <select
                      className="select"
                      value={storageMode}
                      onChange={(e) => {
                        setStorageMode(e.target.value as 'shared' | 'isolated');
                        setPickedDir(null);
                      }}
                      disabled={!!activeTaskId}
                    >
                      <option value="isolated">独立目录（实例专用）</option>
                      <option value="shared">共享目录（游戏根）</option>
                    </select>
                  </div>
                  <button className="btn small" disabled={pickingDir || !!activeTaskId} onClick={() => void pickDirectory()}>
                    {pickingDir ? '正在打开选择器…' : '选择目录…'}
                  </button>
                  <div className="field" style={{ marginBottom: 0, flex: '1 1 200px' }}>
                    <label>实例名（留空取整合包 name）</label>
                    <input
                      className="input"
                      value={instanceName}
                      placeholder={pack.name}
                      onChange={(e) => setInstanceName(e.target.value)}
                      disabled={!!activeTaskId}
                    />
                  </div>
                </div>
                {pickedDir ? (
                  <div className="hint" style={{ marginTop: 8 }}>
                    已授权目录：{pickedDir.pathMasked}（{storageMode === 'shared' ? 'game_root' : 'instance_dir'} · 可读写）
                  </div>
                ) : (
                  <div className="hint" style={{ marginTop: 8 }}>请选择目录；同名实例会自动加后缀，不静默覆盖。</div>
                )}
              </div>
            ) : (
              <div>
                <div className="field" style={{ marginBottom: 0 }}>
                  <label>目标实例（仅客户端）</label>
                  <select
                    className="select"
                    value={instanceId}
                    onChange={(e) => setInstanceId(e.target.value)}
                    disabled={!!activeTaskId}
                  >
                    {instances.filter((i) => i.instanceType === 'client').length === 0 && <option value="">（无客户端实例）</option>}
                    {instances
                      .filter((i) => i.instanceType === 'client')
                      .map((i) => (
                        <option key={i.instanceId} value={i.instanceId}>
                          {i.name}（{i.versionId || '未设置版本'} / {i.loaderType}）
                        </option>
                      ))}
                  </select>
                </div>
                {selectedInstance && (
                  <div className="hint" style={{ marginTop: 8 }}>
                    当前实例版本：{selectedInstance.versionId || '未设置'}；若与整合包要求的 {pack.minecraftVersion} 不一致会被明确拒绝，不做跨版本合并。
                    已有 options.txt 与 saves/ 不会被覆盖。
                  </div>
                )}
              </div>
            )}

            <div className="row wrap" style={{ gap: 8, marginTop: 14 }}>
              <button className="btn primary" disabled={starting || !!activeTaskId} onClick={() => void startInstall()}>
                {starting ? '正在启动…' : '确认安装'}
              </button>
              {activeTaskId && <button className="btn small ghost" onClick={() => void cancelTask()}>取消安装</button>}
            </div>
          </div>
        </div>
      )}

      {(progress || activeTaskId) && (
        <div className="card" style={{ marginTop: 14 }}>
          <div className="row between wrap">
            <div className="card-title" style={{ marginBottom: 2 }}>安装进度</div>
            <span className="badge">{progress ? PHASE_LABEL[progress.phase] || progress.phase : '准备中'}</span>
          </div>
          <div className="progress launcher-progress-bar" style={{ marginTop: 10 }}>
            <div style={{ width: `${Math.round(ratio * 100)}%` }} />
          </div>
          <div className="row between wrap" style={{ marginTop: 8, fontSize: 12.5 }}>
            <span>{progress ? `${formatBytes(progress.done)} / ${formatBytes(progress.total)}` : '等待进度事件…'}</span>
            <span className="muted">速度：{progress ? `${formatBytes(progress.speed)}/s` : '—'}</span>
          </div>
        </div>
      )}

      {taskError && (
        <div className="card" style={{ marginTop: 14, borderColor: 'color-mix(in srgb, var(--danger) 45%, transparent)' }}>
          <div className="card-title">安装失败 / 已取消</div>
          <div style={{ color: 'var(--danger)', whiteSpace: 'pre-wrap' }}>{taskError}</div>
        </div>
      )}

      {result && (
        <div className="card" style={{ marginTop: 14 }}>
          <div className="card-title">安装完成</div>
          <div className="hint">
            实例：{result.instanceName}（{result.instanceId}）· Minecraft {result.minecraftVersion} · 加载器 {result.loaderType}
            {result.loaderVersion ? ` ${result.loaderVersion}` : ''}
          </div>
          <div className="hint" style={{ marginTop: 4 }}>
            files：已安装 {result.installedFilesCount} / {result.filesCount}，失败 {result.failedFiles.length}；
            overrides {result.overridesApplied}/{result.overridesCount}，client-overrides {result.clientOverridesApplied}/{result.clientOverridesCount}；
            元数据：{result.metadataFile}
          </div>
          {result.unknownDependencies.length > 0 && (
            <div className="hint" style={{ marginTop: 4 }}>未识别依赖 key：{result.unknownDependencies.join('、')}</div>
          )}
          {result.skippedFiles.length > 0 && (
            <div style={{ marginTop: 8 }}>
              <div className="hint">客户端跳过文件（{result.skippedFiles.length}）：</div>
              <ul className="hint" style={{ margin: '4px 0 0 18px' }}>
                {result.skippedFiles.map((s) => <li key={s.path}>{s.path} — {s.reason}</li>)}
              </ul>
            </div>
          )}
          {result.skippedExisting.length > 0 && (
            <div style={{ marginTop: 8 }}>
              <div className="hint">保留的既有用户文件（{result.skippedExisting.length}）：{result.skippedExisting.join('、')}</div>
            </div>
          )}
          {result.failedFiles.length > 0 && (
            <div style={{ marginTop: 10 }}>
              <div style={{ fontWeight: 650, color: 'var(--danger)' }}>失败文件清单（{result.failedFiles.length}）</div>
              {result.failedFiles.map((f) => (
                <div key={f.path} className="card" style={{ marginTop: 8, padding: 10 }}>
                  <div style={{ fontWeight: 600 }}>{f.path}</div>
                  {f.attempts.map((a, i) => (
                    <div key={`${f.path}-${i}`} className="hint" style={{ marginTop: 4, wordBreak: 'break-all' }}>
                      源 {a.host || a.url}：{a.code} — {a.message}
                      {a.detail ? `（${a.detail}）` : ''}
                    </div>
                  ))}
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
