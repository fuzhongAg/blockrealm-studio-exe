import { useMemo, useRef, useState, useEffect } from 'react';
import { Upload, Play, Download, Save, FileJson, FolderOpen, Trash2, Languages } from 'lucide-react';
import { useApp } from '../components/AppContext';
import { downloadBytes, formatBytes, readFileBytes } from '../components/Common';
import {
  detectLangFiles, parseLanguageFile, isTranslatable, dumpLanguage,
  targetFileName, buildResourcePack, archiveSizeLimit, type LangEntry,
} from '../lib/localize-core';
import { FREE_ENGINE_IDS, translateText, listFreeEngines } from '../lib/ai-client';
import { listProjects, deleteProject, newId, saveProject } from '../lib/project-store';
import type { LocalizationResult, ProjectSummary } from '../types';

export function Localize() {
  const { settings, updateSettings, toast, requireUnlock, unlocked, gateLockedOut, showError } = useApp();
  const isLocked = !unlocked || gateLockedOut;
  const inputRef = useRef<HTMLInputElement>(null);
  const [file, setFile] = useState<File | null>(null);
  const [result, setResult] = useState<LocalizationResult | null>(null);
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState(0);
  const [packFormat, setPackFormat] = useState(15);
  const [engines, setEngines] = useState<string[]>(FREE_ENGINE_IDS);
  const [saved, setSaved] = useState<ProjectSummary[]>([]);

  const engineOptions = useMemo(() => listFreeEngines(), []);
  useEffect(() => {
    refreshSaved().catch(() => undefined);
  }, []);

  async function refreshSaved() {
    const all = await listProjects().catch(() => []);
    setSaved(all.filter((p) => p.kind === 'localization'));
  }

  async function onFile(f: File) {
    if (!/\.(jar|zip)$/i.test(f.name)) {
      toast('请选择 .jar 或 .zip 文件', 'err');
      return;
    }
    setFile(f);
    setResult(null);
    try {
      const bytes = await readFileBytes(f);
      const { readArchive } = await import('../lib/localize-core');
      const entries = readArchive(bytes);
      const langs = detectLangFiles(entries);
      if (!langs.length) {
        toast('压缩包里没有发现 en_us / en_gb 语言文件', 'err');
        return;
      }
      const parsed = langs.flatMap((l) => parseLanguageFile(l.format, l.raw));
      const rows: LangEntry[] = parsed.map((p) => ({ key: p.key, source: p.source, target: p.source, engine: '' }));
      setResult({
        file: f.name,
        entries: rows,
        targetFile: targetFileName(langs[0].path, settings.targetLang, langs[0].format),
        total: rows.length,
        translated: 0,
        failed: 0,
      });
      toast(`已识别 ${langs.length} 个语言文件，共 ${rows.length} 条文本`, 'ok');
    } catch (err) {
      toast(`读取失败：${err instanceof Error ? err.message : '未知错误'}`, 'err');
    }
  }

  async function translateAll() {
    if (!requireUnlock()) return;
    if (!file || !result) return;
    if (!engines.length) { toast('至少选择一条翻译线路', 'err'); return; }
    setBusy(true);
    setProgress(0);
    const results: LangEntry[] = [];
    let translated = 0, failed = 0;
    try {
      const bytes = await readFileBytes(file);
      const { readArchive } = await import('../lib/localize-core');
      const archive = readArchive(bytes);
      if (!archiveSizeLimit(archive)) throw new Error('压缩包过大（超过 128MB 或 20000 个条目）');
      const langs = detectLangFiles(archive);
      for (const lang of langs) {
        const lines = parseLanguageFile(lang.format, lang.raw);
        for (let i = 0; i < lines.length; i++) {
          const line = lines[i];
          const entry: LangEntry = { key: line.key, source: line.source, target: line.source, engine: '' };
          if (!isTranslatable(line.source)) {
            entry.engine = 'passthrough';
          } else {
            let doneOne = false;
            for (const engineId of engines) {
              try {
                const r = await translateText(line.source, settings.targetLang, { mode: settings.mode, extraProviders: settings.extraProviders }, {
                  engine: engineId,
                  extraProviders: settings.extraProviders,
                });
                if (r.translated && r.translated !== line.source) {
                  entry.target = r.translated;
                  entry.engine = r.engine;
                  translated++;
                  doneOne = true;
                  break;
                }
              } catch {
                // 当前线路失败，换下一条
              }
            }
            if (!doneOne) {
              entry.failed = true;
              entry.engine = 'failed';
              failed++;
            }
          }
          results.push(entry);
          const done = results.length;
          if (done % 2 === 0 || done === result.total) {
            setProgress(Math.min(100, Math.round((done / Math.max(1, result.total)) * 100)));
            setResult((prev) => prev ? {
              ...prev,
              entries: results.slice(),
              translated,
              failed,
            } : prev);
          }
        }
      }
      toast(`翻译完成：成功 ${translated} 条${failed ? `，失败 ${failed} 条` : ''}`, failed ? 'info' : 'ok');
    } catch (err) {
      toast(`翻译失败：${err instanceof Error ? err.message : '未知错误'}`, 'err');
    } finally {
      setBusy(false);
      setProgress(100);
    }
  }

  async function exportPack() {
    if (!requireUnlock()) return;
    if (!file || !result) return;
    try {
      const bytes = await readFileBytes(file);
      const { readArchive } = await import('../lib/localize-core');
      const archive = readArchive(bytes);
      const langs = detectLangFiles(archive);
      const entryMap = new Map(result.entries.map((e) => [`${e.key}`, e]));
      const files: { targetPath: string; content: string }[] = [];
      for (const lang of langs) {
        const lines = parseLanguageFile(lang.format, lang.raw);
        const out = lines.map((l) => ({ key: l.key, source: entryMap.get(l.key)?.target || l.source }));
        files.push({ targetPath: targetFileName(lang.path, settings.targetLang, lang.format), content: dumpLanguage(lang.format, out) });
      }
      const zip = buildResourcePack(files, { packFormat, description: `由方界 MC Studio 生成 · ${file.name}` });
      downloadBytes(zip, `${file.name.replace(/\.[^.]+$/, '')}-zh_${settings.targetLang === 'zh-TW' ? 'TW' : 'CN'}.zip`, 'application/zip');
      toast('资源包已导出', 'ok');
    } catch (err) {
      toast(`导出失败：${err instanceof Error ? err.message : '未知错误'}`, 'err');
    }
  }

  async function saveCurrent() {
    if (!file || !result) return;
    const id = newId('loc');
    const summary: ProjectSummary = {
      id, name: file.name, kind: 'localization', description: `${result.translated}/${result.total} 条已翻译`,
      updatedAt: Date.now(), blockCount: result.total, version: `${packFormat}`, sizeBytes: 0,
    };
    try {
      const bytes = await readFileBytes(file);
      let binary = '';
      for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
      await saveProject({ ...summary, payload: result, files: [{ name: file.name, base64: btoa(binary) }] });
      toast('已保存到本地项目库', 'ok');
      await refreshSaved();
    } catch {
      toast('保存失败：文件可能过大', 'err');
    }
  }

  return (
    <div className="grid" style={{ gridTemplateColumns: 'minmax(0,1fr) 320px', alignItems: 'start' }}>
      <div className="panel">
        <div className="row between mb-16">
          <h3 style={{ margin: 0 }}>MC 汉化工坊</h3>
          <button className="btn small" onClick={() => inputRef.current?.click()}><Upload size={14} /> 选择 jar / zip</button>
          <input ref={inputRef} type="file" accept=".jar,.zip" hidden onChange={(e) => { const f = e.target.files?.[0]; if (f) onFile(f); e.target.value = ''; }} />
        </div>
        <p className="card-desc">先选择模组或资源包，识别英文语言文件后点击翻译；原文件不会被修改，结果导出为资源包。</p>
        {!file && (
          <div className="empty" style={{ border: '1px dashed var(--border-strong)', borderRadius: 12 }}>
            <Languages size={30} color="var(--text-faint)" />
            <h3>还没有选择文件</h3>
            <div>支持包含 assets/*/lang/en_us.json 或 en_us.lang 的 jar / zip</div>
          </div>
        )}
        {file && result && (
          <>
            <div className="row wrap mb-16">
              <span className="badge">{file.name}</span>
              <span className="badge ok">{result.entries.length} 条</span>
              <span className="badge">已翻译 {result.translated}</span>
              {result.failed > 0 && <span className="badge warn">失败 {result.failed}</span>}
              <span className="badge">{settings.targetLang === 'zh-TW' ? '繁体中文' : '简体中文'}</span>
            </div>
            {busy && <div className="progress mb-16"><div style={{ width: `${progress}%` }} /></div>}
            <div className="row wrap mb-16">
              <button className="btn primary" onClick={translateAll} disabled={busy || isLocked}><Play size={14} /> {busy ? `翻译中 ${progress}%` : '开始翻译'}</button>
              <button className="btn" onClick={exportPack} disabled={busy || isLocked || result.translated === 0}><Download size={14} /> 导出资源包</button>
              <button className="btn" onClick={saveCurrent} disabled={busy || isLocked}><Save size={14} /> 保存工程</button>
            </div>
            <div style={{ maxHeight: 380, overflow: 'auto', border: '1px solid var(--border)', borderRadius: 10 }}>
              <table className="entry-table">
                <thead><tr><th>Key</th><th>原文</th><th>译文</th><th>引擎</th></tr></thead>
                <tbody>
                  {result.entries.slice(0, 200).map((e) => (
                    <tr key={e.key}>
                      <td className="entry-key">{e.key}</td>
                      <td>{e.source}</td>
                      <td style={{ color: e.failed ? 'var(--danger)' : 'var(--text)' }}>{e.target}</td>
                      <td className="faint" style={{ fontSize: 11 }}>{e.engine || '—'}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
            {result.entries.length > 200 && <div className="hint mt-8">仅显示前 200 条，导出时会包含全部 {result.entries.length} 条。</div>}
          </>
        )}
      </div>

      <div className="panel">
        <h3>翻译设置</h3>
        <div className="field">
          <label>目标语言</label>
          <div className="seg">
            <button className={settings.targetLang === 'zh-CN' ? 'on' : ''} onClick={() => updateSettings({ targetLang: 'zh-CN' })}>简体</button>
            <button className={settings.targetLang === 'zh-TW' ? 'on' : ''} onClick={() => updateSettings({ targetLang: 'zh-TW' })}>繁体</button>
          </div>
        </div>
        <div className="field">
          <label>资源包 pack_format</label>
          <input className="input" type="number" value={packFormat} min={1} onChange={(e) => setPackFormat(Number(e.target.value) || 15)} />
          <span className="hint">1.20.1: 15 · 1.21: 34+</span>
        </div>
        <div className="field">
          <label>翻译线路（按需勾选）</label>
          <div className="row wrap">
            {engineOptions.map((e) => {
              const on = engines.includes(e.id);
              return (
                <button key={e.id} className={`btn small ${on ? 'primary' : 'ghost'}`} onClick={() => setEngines((prev) => on ? prev.filter((x) => x !== e.id) : [...prev, e.id])}>
                  {e.label}
                </button>
              );
            })}
          </div>
          <span className="hint">这些是第三方公开线路，可能限流或不可用；可在“我的-AI 与翻译”测速。</span>
        </div>
        {saved.length > 0 && (
          <>
            <div className="card-title mt-16" style={{ fontSize: 13 }}>已保存的汉化工程</div>
            {saved.slice(0, 6).map((p) => (
              <div key={p.id} className="row between" style={{ padding: '8px 0', borderBottom: '1px solid var(--border)' }}>
                <div className="grow" style={{ minWidth: 0 }}>
                  <div style={{ fontSize: 13, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{p.name}</div>
                  <div className="faint" style={{ fontSize: 11 }}>{p.description}</div>
                </div>
                <button className="btn ghost small" onClick={async () => { await deleteProject(p.id); await refreshSaved(); toast('已删除', 'ok'); }}><Trash2 size={13} /></button>
              </div>
            ))}
          </>
        )}
        <SavedProjects kind="localization" saved={saved} refresh={refreshSaved} />
      </div>
    </div>
  );
}

function SavedProjects({ kind, saved, refresh }: { kind: string; saved: ProjectSummary[]; refresh: () => void }) {
  const { toast } = useApp();
  if (kind !== 'localization' || !saved.length) return null;
  return (
    <div className="mt-16">
      <div className="hint">共 {saved.length} 个本地工程，保存在当前浏览器 IndexedDB 中。</div>
      <button className="btn ghost small mt-8" onClick={async () => {
        if (!confirm('确定清空全部汉化工程记录吗？')) return;
        for (const p of saved) await deleteProject(p.id);
        await refresh();
        toast('已清空', 'ok');
      }}><Trash2 size={13} /> 清空记录</button>
    </div>
  );
}

void FileJson; void FolderOpen; void formatBytes;
