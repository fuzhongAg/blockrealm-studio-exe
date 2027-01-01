import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { UnlistenFn } from '@tauri-apps/api/event';
import {
  launcherApi,
  normalizeError,
  onTaskCancelled,
  onTaskDone,
  onTaskError,
  onTaskProgress,
  formatBytes,
  formatDate,
  LOADER_LABEL,
  PHASE_LABEL,
  type InstanceOut,
  type PickFileOut,
  type ResourceDownloadResult,
  type ResourceItemOut,
  type ResourceSearchItem,
  type ResourceVersionOut,
} from '../lib/launcher-api';
import { CURATED_RESOURCES } from '../data/curated';

type Tab = 'search' | 'curated' | 'installed' | 'import';
type DetailTarget = {
  projectId: string;
  provider: string;
  title: string;
  kind: string;
  descZh?: string;
  license?: string;
};

const RESOURCE_TYPE_LABEL: Record<string, string> = {
  mod: '模组',
  resourcepack: '资源包',
  shader: '光影',
  plugin: '插件',
  save: '存档',
  modpack: '整合包',
};

const SEARCH_TYPES = [
  { value: 'mod', label: '模组' },
  { value: 'resourcepack', label: '资源包' },
  { value: 'shader', label: '光影' },
  { value: 'plugin', label: '插件' },
];

const IMPORT_TYPES = [
  { value: 'mod', label: '模组 (.jar)' },
  { value: 'resourcepack', label: '资源包 (.zip)' },
  { value: 'shader', label: '光影 (.zip)' },
  { value: 'save', label: '存档 (.zip)' },
  { value: 'plugin', label: '插件 (.jar)' },
];

function loaderOptions(kind: string): string[] {
  if (kind === 'mod') return ['fabric', 'forge', 'neoforge', 'quilt'];
  if (kind === 'plugin') return ['paper', 'spigot'];
  if (kind === 'shader') return ['iris', 'optifine'];
  return [];
}

export function ResourceStore() {
  const [instances, setInstances] = useState<InstanceOut[]>([]);
  const [instanceId, setInstanceId] = useState('');
  const [tab, setTab] = useState<Tab>('search');

  // 搜索
  const [keyword, setKeyword] = useState('');
  const [kind, setKind] = useState('mod');
  const [mcVersion, setMcVersion] = useState('');
  const [loader, setLoader] = useState('');
  const [provider, setProvider] = useState('modrinth');
  const [results, setResults] = useState<ResourceSearchItem[]>([]);
  const [nextCursor, setNextCursor] = useState('');
  const [searching, setSearching] = useState(false);
  const [searchError, setSearchError] = useState('');

  // 详情 / 依赖确认 / 任务
  const [detail, setDetail] = useState<DetailTarget | null>(null);
  const [versions, setVersions] = useState<ResourceVersionOut[]>([]);
  const [versionId, setVersionId] = useState('');
  const [loadingVersions, setLoadingVersions] = useState(false);
  const [detailError, setDetailError] = useState('');
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [activeTaskId, setActiveTaskId] = useState('');
  const [taskProgress, setTaskProgress] = useState<{ done: number; total: number; phase: string; speed: number } | null>(null);
  const [taskResult, setTaskResult] = useState<ResourceDownloadResult | null>(null);
  const [taskError, setTaskError] = useState('');
  const taskFilterRef = useRef<string | null>(null);

  // 已安装
  const [installed, setInstalled] = useState<ResourceItemOut[]>([]);
  const [installedFilter, setInstalledFilter] = useState('');
  const [installedError, setInstalledError] = useState('');

  // 导入 / CurseForge
  const [importType, setImportType] = useState('mod');
  const [conflictStrategy, setConflictStrategy] = useState('rename');
  const [importMessage, setImportMessage] = useState('');
  const [importError, setImportError] = useState('');
  const [cfUrl, setCfUrl] = useState('');
  const [cfType, setCfType] = useState('mod');
  const [cfMessage, setCfMessage] = useState('');
  const [cfError, setCfError] = useState('');
  const [scanMessage, setScanMessage] = useState('');

  useEffect(() => {
    let alive = true;
    launcherApi
      .instanceList()
      .then((list) => {
        if (!alive) return;
        setInstances(list);
        if (list.length > 0) setInstanceId(list[0].instanceId);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  const refreshInstalled = useCallback(
    (iid = instanceId, filter = installedFilter) => {
      if (!iid) return;
      launcherApi
        .resourceList(iid, filter || undefined)
        .then((out) => {
          setInstalled(out.items);
          setInstalledError('');
        })
        .catch((e) => setInstalledError(normalizeError(e).message));
    },
    [instanceId, installedFilter],
  );

  useEffect(() => {
    if (instanceId) refreshInstalled(instanceId, installedFilter);
  }, [instanceId, installedFilter, refreshInstalled]);

  useEffect(() => {
    let disposed = false;
    const unlistens: UnlistenFn[] = [];
    (async () => {
      const u1 = await onTaskProgress((p) => {
        if (taskFilterRef.current !== p.taskId) return;
        setTaskProgress({ done: p.done, total: p.total, phase: p.phase, speed: p.speed });
      });
      const u2 = await onTaskDone((d) => {
        if (taskFilterRef.current !== d.taskId) return;
        setTaskResult((d.result || {}) as unknown as ResourceDownloadResult);
        setTaskProgress(null);
        if (instanceId) refreshInstalled(instanceId, installedFilter);
      });
      const u3 = await onTaskError((e) => {
        if (taskFilterRef.current !== e.taskId) return;
        setTaskError(`${e.code}：${e.message}`);
        setTaskProgress(null);
      });
      const u4 = await onTaskCancelled(() => {
        if (!taskFilterRef.current) return;
        setTaskError('任务已取消');
        setTaskProgress(null);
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
  }, [instanceId, installedFilter, refreshInstalled]);

  const doSearch = async (reset: boolean) => {
    const kw = keyword.trim();
    if (!kw) {
      setSearchError('请输入关键词（全角空格会自动归一）');
      return;
    }
    setSearching(true);
    setSearchError('');
    try {
      const out = await launcherApi.resourceSearch({
        keyword: kw,
        type: kind,
        version: mcVersion.trim() || undefined,
        loader: loader || undefined,
        provider,
        cursor: reset ? undefined : nextCursor || undefined,
        pageSize: 20,
      });
      setResults(reset ? out.items : [...results, ...out.items]);
      setNextCursor(out.nextCursor);
    } catch (e) {
      setSearchError(normalizeError(e).message);
    } finally {
      setSearching(false);
    }
  };

  const openDetail = async (target: DetailTarget) => {
    setDetail(target);
    setVersions([]);
    setVersionId('');
    setDetailError('');
    setTaskResult(null);
    setTaskError('');
    setTaskProgress(null);
    setLoadingVersions(true);
    try {
      const out = await launcherApi.resourceGetVersions(target.projectId, target.provider);
      setVersions(out.versions);
      if (out.versions.length > 0) setVersionId(out.versions[0].versionId);
      else setDetailError('该项目没有可用版本');
    } catch (e) {
      setDetailError(normalizeError(e).message);
    } finally {
      setLoadingVersions(false);
    }
  };

  const beginInstall = async () => {
    if (!detail || !versionId || !instanceId) return;
    setConfirmOpen(false);
    setTaskResult(null);
    setTaskError('');
    setTaskProgress(null);
    try {
      const out = await launcherApi.resourceDownload({
        projectId: detail.projectId,
        versionId,
        provider: detail.provider,
        instanceId,
        type: detail.kind,
      });
      taskFilterRef.current = out.taskId;
      setActiveTaskId(out.taskId);
    } catch (e) {
      setTaskError(normalizeError(e).message);
    }
  };

  const startCurseForge = async () => {
    if (!cfUrl.trim() || !instanceId) return;
    setCfError('');
    setCfMessage('');
    setTaskResult(null);
    setTaskError('');
    setTaskProgress(null);
    try {
      const out = await launcherApi.curseforgeInstallLink({
        url: cfUrl.trim(),
        instanceId,
        type: cfType,
      });
      taskFilterRef.current = out.taskId;
      setActiveTaskId(out.taskId);
      setCfMessage('已开始解析 CurseForge 链接（若被 Cloudflare 拦截会给出明确提示）');
    } catch (e) {
      setCfError(normalizeError(e).message);
    }
  };

  const doImport = async () => {
    if (!instanceId) return;
    setImportError('');
    setImportMessage('');
    try {
      const picked = await launcherApi.pickFile('选择要导入的文件', 'import_resource', undefined, false);
      if (!('fileId' in picked)) return;
      const single = picked as PickFileOut;
      const out = await launcherApi.resourceImportLocal({
        fileId: single.fileId,
        instanceId,
        type: importType,
        conflictStrategy,
      });
      const conflictText = out.conflicts.length
        ? `；冲突：${out.conflicts.map((c) => `${c.fileName}→${c.resolved}${c.renamedTo ? `(${c.renamedTo})` : ''}`).join('、')}`
        : '';
      setImportMessage(`已导入 ${out.importedResourceIds.length} 项${conflictText}`);
      refreshInstalled(instanceId, installedFilter);
    } catch (e) {
      setImportError(normalizeError(e).message);
    }
  };

  const doScan = async () => {
    if (!instanceId) return;
    setScanMessage('');
    setInstalledError('');
    try {
      const out = await launcherApi.resourceScan(instanceId);
      setScanMessage(
        `扫描完成：新登记 ${out.registered.length} 项，跳过 ${out.skipped.length} 项${out.partial ? '（超过 15 秒，部分完成）' : ''}`,
      );
      refreshInstalled(instanceId, installedFilter);
    } catch (e) {
      setInstalledError(normalizeError(e).message);
    }
  };

  const doRemove = async (item: ResourceItemOut, deleteFile: boolean) => {
    if (!instanceId) return;
    const ok = window.confirm(
      deleteFile
        ? `确认删除文件并取消登记：${item.fileName}？`
        : `确认仅取消登记（保留磁盘文件）：${item.fileName}？`,
    );
    if (!ok) return;
    try {
      await launcherApi.resourceRemove(instanceId, item.resourceId, deleteFile);
      refreshInstalled(instanceId, installedFilter);
    } catch (e) {
      setInstalledError(normalizeError(e).message);
    }
  };

  const openCurseForgeSearch = async () => {
    const cfClass =
      cfType === 'resourcepack' ? 'texture-packs' : cfType === 'shader' ? 'shaders' : cfType === 'plugin' ? 'bukkit-plugins' : 'mc-mods';
    const url = `https://www.curseforge.com/minecraft/search?class=${cfClass}&search=${encodeURIComponent(keyword.trim())}`;
    try {
      await launcherApi.openExternal(url);
    } catch (e) {
      setCfError(normalizeError(e).message);
    }
  };

  const selectedInstance = useMemo(
    () => instances.find((i) => i.instanceId === instanceId) || null,
    [instances, instanceId],
  );
  const progressRatio =
    taskProgress && taskProgress.total > 0 ? Math.min(1, taskProgress.done / taskProgress.total) : 0;

  return (
    <div>
      <div className="card">
        <div className="row between wrap" style={{ gap: 12 }}>
          <div>
            <div className="card-title">目标实例</div>
            <div className="card-desc" style={{ marginBottom: 0 }}>
              {selectedInstance
                ? `${selectedInstance.name} · ${selectedInstance.instanceType} · ${selectedInstance.loaderType} · ${selectedInstance.versionId || '未设置版本'}`
                : '还没有实例，请先到「游戏实例」创建'}
            </div>
          </div>
          <div className="row" style={{ gap: 8 }}>
            <select className="select" value={instanceId} onChange={(e) => setInstanceId(e.target.value)}>
              {instances.length === 0 && <option value="">（无实例）</option>}
              {instances.map((i) => (
                <option key={i.instanceId} value={i.instanceId}>
                  {i.name}（{i.instanceType} / {i.loaderType}）
                </option>
              ))}
            </select>
            <button className="btn small" onClick={doScan} disabled={!instanceId}>扫描本地资源</button>
          </div>
        </div>
        {scanMessage && <div className="hint" style={{ marginTop: 8 }}>{scanMessage}</div>}
      </div>

      <div className="row" style={{ gap: 8, margin: '14px 0' }}>
        <button className={`btn small ${tab === 'search' ? 'primary' : 'ghost'}`} onClick={() => setTab('search')}>搜索商店</button>
        <button className={`btn small ${tab === 'curated' ? 'primary' : 'ghost'}`} onClick={() => setTab('curated')}>精选清单</button>
        <button className={`btn small ${tab === 'installed' ? 'primary' : 'ghost'}`} onClick={() => setTab('installed')}>已安装</button>
        <button className={`btn small ${tab === 'import' ? 'primary' : 'ghost'}`} onClick={() => setTab('import')}>导入与 CurseForge</button>
      </div>

      {tab === 'search' && (
        <div className="card">
          <div className="card-title">模组商店</div>
          <div className="card-desc">Modrinth（主）/ Hangar（插件）；关键词超过 64 字符会被拒绝，全角空格自动归一。</div>
          {kind === 'shader' && (
            <div className="hint" style={{ marginBottom: 10 }}>
              光影需实例已安装 Iris 或 OptiFine 才生效；本页只负责查找与下载，不判定渲染器是否可用（v11 1.3.4）。
            </div>
          )}
          <div className="row wrap" style={{ gap: 8, alignItems: 'flex-end' }}>
            <div className="field" style={{ flex: '1 1 220px', marginBottom: 0 }}>
              <label>关键词</label>
              <input className="input" value={keyword} onChange={(e) => setKeyword(e.target.value)} placeholder="如 sodium" onKeyDown={(e) => e.key === 'Enter' && doSearch(true)} />
            </div>
            <div className="field" style={{ marginBottom: 0 }}>
              <label>类型</label>
              <select className="select" value={kind} onChange={(e) => { setKind(e.target.value); setLoader(''); setProvider(e.target.value === 'plugin' ? provider : 'modrinth'); }}>
                {SEARCH_TYPES.map((t) => <option key={t.value} value={t.value}>{t.label}</option>)}
              </select>
            </div>
            <div className="field" style={{ marginBottom: 0 }}>
              <label>游戏版本</label>
              <input className="input" value={mcVersion} onChange={(e) => setMcVersion(e.target.value)} placeholder="1.21.4" style={{ width: 110 }} />
            </div>
            <div className="field" style={{ marginBottom: 0 }}>
              <label>加载器 / 渲染器</label>
              <select className="select" value={loader} onChange={(e) => setLoader(e.target.value)}>
                <option value="">不限</option>
                {loaderOptions(kind).map((l) => <option key={l} value={l}>{LOADER_LABEL[l] || l}</option>)}
              </select>
            </div>
            <div className="field" style={{ marginBottom: 0 }}>
              <label>来源</label>
              <select className="select" value={provider} onChange={(e) => setProvider(e.target.value)}>
                <option value="modrinth">Modrinth</option>
                {kind === 'plugin' && <option value="hangar">Hangar</option>}
              </select>
            </div>
            <button className="btn primary" onClick={() => doSearch(true)} disabled={searching}>{searching ? '搜索中…' : '搜索'}</button>
          </div>
          {searchError && <div className="hint" style={{ color: 'var(--danger)', marginTop: 10 }}>{searchError}</div>}
          <div style={{ marginTop: 14, display: 'grid', gridTemplateColumns: 'repeat(auto-fill, minmax(240px, 1fr))', gap: 10 }}>
            {results.map((r) => (
              <button
                key={`${r.provider}:${r.projectId}`}
                className="card"
                style={{ textAlign: 'left', cursor: 'pointer', padding: 14 }}
                onClick={() => openDetail({ projectId: r.projectId, provider: r.provider, title: r.title, kind })}
              >
                <div className="row" style={{ gap: 10 }}>
                  {r.iconUrl ? <img src={r.iconUrl} alt="" width={40} height={40} style={{ borderRadius: 8 }} /> : <div className="brand-mark" style={{ width: 40, height: 40, fontSize: 14 }}>{r.title.slice(0, 1)}</div>}
                  <div style={{ minWidth: 0 }}>
                    <div style={{ fontWeight: 650, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{r.title}</div>
                    <div className="muted" style={{ fontSize: 12 }}>{r.provider} · {r.projectId}</div>
                  </div>
                </div>
                <div className="muted" style={{ fontSize: 12, marginTop: 8 }}>下载量：{r.downloads.toLocaleString()}</div>
              </button>
            ))}
          </div>
          {results.length === 0 && !searching && !searchError && <div className="hint" style={{ marginTop: 12 }}>输入关键词后点「搜索」。</div>}
          {nextCursor && (
            <div style={{ marginTop: 12 }}>
              <button className="btn small" onClick={() => doSearch(false)} disabled={searching}>加载更多</button>
            </div>
          )}
        </div>
      )}

      {tab === 'curated' && (
        <div className="card">
          <div className="card-title">精选清单（中文条目）</div>
          <div className="card-desc">静态内置：只存 projectId 与中文元数据，不内嵌、不再分发任何第三方 jar；点「查看并安装」后由 Modrinth 版本列表选择版本。</div>
          <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fill, minmax(260px, 1fr))', gap: 10 }}>
            {CURATED_RESOURCES.map((c) => (
              <div className="card" key={c.projectId} style={{ padding: 14 }}>
                <div className="row between">
                  <strong>{c.titleZh}</strong>
                  <span className="badge">{c.tag}</span>
                </div>
                <div className="muted" style={{ fontSize: 12.5, margin: '8px 0' }}>{c.descZh}</div>
                <div className="muted" style={{ fontSize: 11.5 }}>许可证：{c.license} · {c.projectId}</div>
                <div style={{ marginTop: 10 }}>
                  <button
                    className="btn small primary"
                    onClick={() => openDetail({ projectId: c.projectId, provider: c.provider, title: c.titleZh, kind: c.type, descZh: c.descZh, license: c.license })}
                  >
                    查看并安装
                  </button>
                </div>
              </div>
            ))}
          </div>
        </div>
      )}

      {tab === 'installed' && (
        <div className="card">
          <div className="row between wrap" style={{ gap: 8 }}>
            <div>
              <div className="card-title">已安装资源</div>
              <div className="card-desc" style={{ marginBottom: 0 }}>列表来自后端 resource/list；共享模式下多个实例看到同一登记。</div>
            </div>
            <div className="row" style={{ gap: 8 }}>
              <select className="select" value={installedFilter} onChange={(e) => setInstalledFilter(e.target.value)}>
                <option value="">全部类型</option>
                {['mod', 'resourcepack', 'shader', 'plugin', 'save'].map((t) => <option key={t} value={t}>{RESOURCE_TYPE_LABEL[t]}</option>)}
              </select>
              <button className="btn small" onClick={() => refreshInstalled()}>刷新</button>
            </div>
          </div>
          {installedError && <div className="hint" style={{ color: 'var(--danger)', marginTop: 10 }}>{installedError}</div>}
          <div style={{ marginTop: 12 }}>
            {installed.length === 0 && <div className="hint">暂无登记资源；可点上方「扫描本地资源」或到导入页添加。</div>}
            {installed.map((it) => (
              <div className="card" key={it.resourceId} style={{ padding: 12, marginBottom: 8 }}>
                <div className="row between wrap" style={{ gap: 8 }}>
                  <div>
                    <div><strong>{it.fileName}</strong> <span className="badge">{RESOURCE_TYPE_LABEL[it.type] || it.type}</span></div>
                    <div className="muted" style={{ fontSize: 12, marginTop: 4 }}>
                      来源 {it.sourceProvider}{it.projectId ? ` · ${it.projectId}` : ''}{it.versionId ? ` @ ${it.versionId}` : ''}
                      {it.license ? ` · ${it.license}` : ''} · {formatDate(it.installedAt)}
                    </div>
                  </div>
                  <div className="row" style={{ gap: 6 }}>
                    <button className="btn small ghost" onClick={() => doRemove(it, false)}>取消登记</button>
                    <button className="btn small danger" onClick={() => doRemove(it, true)}>删除文件</button>
                  </div>
                </div>
              </div>
            ))}
          </div>
        </div>
      )}

      {tab === 'import' && (
        <>
          <div className="card">
            <div className="card-title">本地导入</div>
            <div className="card-desc">fs/pick_file（import_resource）→ resource/import_local；存档 zip 会校验路径穿越、符号链接、zip 炸弹与 level.dat。</div>
            <div className="row wrap" style={{ gap: 8, alignItems: 'flex-end' }}>
              <div className="field" style={{ marginBottom: 0 }}>
                <label>类型</label>
                <select className="select" value={importType} onChange={(e) => setImportType(e.target.value)}>
                  {IMPORT_TYPES.map((t) => <option key={t.value} value={t.value}>{t.label}</option>)}
                </select>
              </div>
              <div className="field" style={{ marginBottom: 0 }}>
                <label>重名策略</label>
                <select className="select" value={conflictStrategy} onChange={(e) => setConflictStrategy(e.target.value)}>
                  <option value="rename">改名</option>
                  <option value="skip">跳过</option>
                  <option value="overwrite">覆盖</option>
                </select>
              </div>
              <button className="btn primary" onClick={doImport} disabled={!instanceId}>选择文件并导入</button>
            </div>
            {importMessage && <div className="hint" style={{ marginTop: 10 }}>{importMessage}</div>}
            {importError && <div className="hint" style={{ color: 'var(--danger)', marginTop: 10 }}>{importError}</div>}
          </div>

          <div className="card">
            <div className="card-title">CurseForge 链接安装</div>
            <div className="card-desc">
              按文档 v11 4.3 免 Key：不内置 API Key、不调用搜索接口；搜索用系统浏览器跳转，安装只解析项目文件链接（.../files/&lt;id&gt;）。
              若 CurseForge 返回 Cloudflare/403，会给出明确提示，请下载后用上方本地导入。
            </div>
            <div className="row wrap" style={{ gap: 8, alignItems: 'flex-end' }}>
              <div className="field" style={{ flex: '1 1 320px', marginBottom: 0 }}>
                <label>CurseForge 链接（需包含文件 id）</label>
                <input className="input" value={cfUrl} onChange={(e) => setCfUrl(e.target.value)} placeholder="https://www.curseforge.com/minecraft/mc-mods/xxx/files/123456" />
              </div>
              <div className="field" style={{ marginBottom: 0 }}>
                <label>类型</label>
                <select className="select" value={cfType} onChange={(e) => setCfType(e.target.value)}>
                  <option value="mod">模组</option>
                  <option value="resourcepack">资源包</option>
                  <option value="shader">光影</option>
                  <option value="plugin">插件</option>
                </select>
              </div>
              <button className="btn primary" onClick={startCurseForge} disabled={!instanceId || !cfUrl.trim()}>从链接安装</button>
              <button className="btn ghost" onClick={openCurseForgeSearch}>在浏览器搜索 CurseForge</button>
            </div>
            {cfMessage && <div className="hint" style={{ marginTop: 10 }}>{cfMessage}</div>}
            {cfError && <div className="hint" style={{ color: 'var(--danger)', marginTop: 10 }}>{cfError}</div>}
          </div>
        </>
      )}

      {(taskProgress || activeTaskId || taskResult || taskError) && (
        <div className="card" style={{ marginTop: 14 }}>
          <div className="card-title">下载任务</div>
          {taskProgress && (
            <>
              <div className="muted" style={{ fontSize: 12.5 }}>
                {PHASE_LABEL[taskProgress.phase] || taskProgress.phase} · {formatBytes(taskProgress.done)} / {formatBytes(taskProgress.total)}
                {taskProgress.speed > 0 ? ` · ${formatBytes(taskProgress.speed)}/s` : ''}
              </div>
              <div style={{ height: 6, background: 'var(--border)', borderRadius: 4, marginTop: 8, overflow: 'hidden' }}>
                <div style={{ width: `${Math.round(progressRatio * 100)}%`, height: '100%', background: 'var(--accent)' }} />
              </div>
            </>
          )}
          {taskError && <div className="hint" style={{ color: 'var(--danger)', marginTop: 8 }}>{taskError}</div>}
          {taskResult && (
            <div style={{ fontSize: 12.5, marginTop: 6 }}>
              <div>已安装：{taskResult.installed.length} 项{taskResult.alreadyInstalled.length ? `（已装 ${taskResult.alreadyInstalled.length} 项）` : ''}</div>
              {taskResult.satisfied.length > 0 && <div className="muted">依赖已满足：{taskResult.satisfied.map((d) => d.title).join('、')}</div>}
              {taskResult.missing.length > 0 && (
                <div style={{ color: 'var(--danger)' }}>
                  缺件：{taskResult.missing.map((m) => `${m.fileName}（${m.code}：${m.message}）`).join('；')}
                </div>
              )}
              {taskResult.optional.length > 0 && <div className="muted">可选依赖（未自动安装）：{taskResult.optional.map((d) => d.title).join('、')}</div>}
              {taskResult.notAutoInstalled.length > 0 && <div className="muted">超过两层未自动安装：{taskResult.notAutoInstalled.map((d) => d.title).join('、')}</div>}
            </div>
          )}
        </div>
      )}

      {detail && (
        <div
          style={{ position: 'fixed', inset: 0, background: 'rgba(0,0,0,.45)', display: 'flex', alignItems: 'center', justifyContent: 'center', zIndex: 50, padding: 20 }}
          onClick={() => setDetail(null)}
        >
          <div className="card" style={{ width: 'min(720px, 100%)', maxHeight: '85vh', overflow: 'auto' }} onClick={(e) => e.stopPropagation()}>
            <div className="row between">
              <div>
                <div className="card-title">{detail.title}</div>
                <div className="card-desc" style={{ marginBottom: 6 }}>
                  {detail.provider} · {detail.projectId} · {RESOURCE_TYPE_LABEL[detail.kind] || detail.kind}
                  {detail.license ? ` · ${detail.license}` : ''}
                </div>
                {detail.descZh && <div className="muted" style={{ fontSize: 12.5 }}>{detail.descZh}</div>}
              </div>
              <button className="btn ghost small" onClick={() => setDetail(null)}>关闭</button>
            </div>
            <div style={{ marginTop: 12 }}>
              {loadingVersions && <div className="hint">正在读取版本列表…</div>}
              {detailError && <div className="hint" style={{ color: 'var(--danger)' }}>{detailError}</div>}
              {!loadingVersions && versions.length > 0 && (
                <>
                  <div className="muted" style={{ fontSize: 12, marginBottom: 6 }}>共 {versions.length} 个版本（最新在前）；选择版本后点「安装」。</div>
                  <div style={{ maxHeight: 260, overflow: 'auto', border: '1px solid var(--border)', borderRadius: 8 }}>
                    {versions.map((v) => (
                      <label
                        key={v.versionId}
                        className={`row between version-row ${versionId === v.versionId ? 'selected' : ''}`}
                        style={{ padding: '8px 10px', cursor: 'pointer', gap: 10 }}
                      >
                        <span className="row" style={{ gap: 8 }}>
                          <input type="radio" name="res-version" checked={versionId === v.versionId} onChange={() => setVersionId(v.versionId)} />
                          <span>
                            <strong>{v.fileName}</strong>
                            <span className="muted" style={{ fontSize: 11.5, marginLeft: 8 }}>
                              {v.gameVersions.join(' / ')} · {v.loaders.join(' / ')} · {formatBytes(v.fileSize)}
                            </span>
                          </span>
                        </span>
                        <span className="muted" style={{ fontSize: 11.5 }}>{v.versionId}</span>
                      </label>
                    ))}
                  </div>
                </>
              )}
            </div>
            <div className="row" style={{ gap: 8, marginTop: 14, justifyContent: 'flex-end' }}>
              <button className="btn ghost" onClick={() => setDetail(null)}>取消</button>
              <button className="btn primary" disabled={!versionId || !instanceId} onClick={() => setConfirmOpen(true)}>安装到所选实例</button>
            </div>
          </div>
        </div>
      )}

      {confirmOpen && detail && (
        <div
          style={{ position: 'fixed', inset: 0, background: 'rgba(0,0,0,.45)', display: 'flex', alignItems: 'center', justifyContent: 'center', zIndex: 60, padding: 20 }}
          onClick={() => setConfirmOpen(false)}
        >
          <div className="card" style={{ width: 'min(480px, 100%)' }} onClick={(e) => e.stopPropagation()}>
            <div className="card-title">确认安装与依赖处理</div>
            <div className="card-desc">
              将把 <strong>{detail.title}</strong>（版本 {versionId}）安装到所选实例。必需依赖会自动补齐（同游戏版本、同加载器，最多两层）；
              可选依赖只列出不自动安装；检测到不兼容依赖会拒绝安装并点名冲突项目。
            </div>
            <div className="row" style={{ gap: 8, justifyContent: 'flex-end' }}>
              <button className="btn ghost" onClick={() => setConfirmOpen(false)}>返回</button>
              <button className="btn primary" onClick={beginInstall}>确认安装</button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
