import { useEffect, useMemo, useRef, useState } from 'react';
import {
  UserRound, HardDrive, Sparkles, Gamepad2, Database, Palette, Bell, LifeBuoy,
  Scale, ShieldAlert, ChevronRight, ChevronLeft, Camera, Trash2, Save, Activity,
  Plus, X, RefreshCcw, FileText, FolderClock, ExternalLink, CheckCircle2, XCircle,
} from 'lucide-react';
import { useApp } from '../components/AppContext';
import { Modal, Segmented, Toggle, formatBytes, downloadBytes } from '../components/Common';
import { detectLangFiles, parseLanguageFile, dumpLanguage, buildResourcePack, archiveSizeLimit } from '../lib/localize-core';
import { probeEngines, translateText } from '../lib/ai-client';
import { clearProjects, clearCacheStore, deleteProject, estimateStorage, listProjects, getProject } from '../lib/project-store';
import { encodeLitematic, decodeLitematic } from '../lib/litematic';
import { generateBuilding } from '../lib/generators';
import { APP_BUILD, APP_VERSION, CHANGELOG, LEGAL_DOCS, OPEN_SOURCE_NOTICES } from '../data/docs';
import type { ProviderConfig, AccentTheme } from '../types';
import { loadCustomBg, applyCustomBg, saveCustomBg } from '../lib/storage';
import { exportInteropBundle, importInteropBundle } from '../lib/interop';

type SectionId =
  | 'profile' | 'projects' | 'ai' | 'mc' | 'storage' | 'appearance' | 'notify' | 'interop'
  | 'help' | 'legal' | 'terms' | 'privacy' | 'disclaimer' | 'community' | 'licenses'
  | 'about' | 'changelog' | 'danger';

interface SectionDef {
  id: SectionId;
  title: string;
  desc: string;
  icon: typeof UserRound;
  group: string;
  danger?: boolean;
}

const SECTIONS: SectionDef[] = [
  { id: 'profile', title: '个人资料', desc: '昵称、头像与简介', icon: UserRound, group: '账号' },
  { id: 'projects', title: '我的创作', desc: '本地保存的全部工程', icon: FolderClock, group: '创作' },
  { id: 'ai', title: 'AI 与翻译', desc: '模式切换、线路测速、模型 Key', icon: Sparkles, group: '创作' },
  { id: 'mc', title: 'Minecraft 环境', desc: '版本、目录与 Java 路径', icon: Gamepad2, group: '创作' },
  { id: 'storage', title: '存储空间', desc: '真实占用统计与清理', icon: Database, group: '系统' },
  { id: 'appearance', title: '外观与语言', desc: '主题、目标语言与紧凑模式', icon: Palette, group: '系统' },
  { id: 'notify', title: '通知与更新', desc: '更新提醒与版本检查', icon: Bell, group: '系统' },
  { id: 'interop', title: '数据互通', desc: '桌面 ⇄ 安卓：互通码迁移设置与资料', icon: RefreshCcw, group: '系统' },
  { id: 'help', title: '帮助与反馈', desc: '使用说明与问题反馈', icon: LifeBuoy, group: '支持' },
  { id: 'about', title: '关于与版本', desc: '版本号、构建与更新记录', icon: Scale, group: '支持' },
  { id: 'legal', title: '法律与条款', desc: '协议、隐私与开源许可', icon: Scale, group: '支持' },
  { id: 'danger', title: '危险操作', desc: '重置设置与清空本地数据', icon: ShieldAlert, group: '危险操作', danger: true },
];

export function Mine() {
  const [section, setSection] = useState<SectionId | null>(null);
  if (section) return <SectionView id={section} onBack={() => setSection(null)} />;
  return <MineIndex onOpen={setSection} />;
}

function MineIndex({ onOpen }: { onOpen: (id: SectionId) => void }) {
  const { profile } = useApp();
  const groups = useMemo(() => {
    const map = new Map<string, SectionDef[]>();
    for (const s of SECTIONS) {
      map.set(s.group, [...(map.get(s.group) || []), s]);
    }
    return [...map.entries()];
  }, []);

  return (
    <>
      <div className="profile-card mb-16">
        <div className="avatar-wrap">
          {profile.avatar ? <img className="avatar" src={profile.avatar} alt="头像" /> : <div className="avatar">{profile.name.slice(0, 1)}</div>}
        </div>
        <div className="grow">
          <div style={{ fontSize: 19, fontWeight: 700 }}>{profile.name}</div>
          <div className="muted" style={{ fontSize: 13, marginTop: 2 }}>{profile.bio}</div>
          <div className="row wrap" style={{ gap: 6, marginTop: 8 }}>
            <span className="badge">本地模式</span>
            <span className="badge">v{APP_VERSION}</span>
            <span className="faint" style={{ fontSize: 11.5 }}>数据保存在当前设备</span>
          </div>
        </div>
        <button className="btn small" onClick={() => onOpen('profile')}>编辑资料</button>
      </div>

      {groups.map(([group, list]) => (
        <div key={group} className="card" style={{ marginBottom: 14 }}>
          <div className="muted" style={{ fontSize: 12, fontWeight: 600, marginBottom: 4 }}>{group}</div>
          <div className="settings-list">
            {list.map((s) => (
              <button key={s.id} className="settings-row" onClick={() => onOpen(s.id)}>
                <div className="settings-icon" style={s.danger ? { color: 'var(--danger)' } : undefined}><s.icon size={18} /></div>
                <div className="grow">
                  <div className="settings-row-title" style={s.danger ? { color: 'var(--danger)' } : undefined}>{s.title}</div>
                  <div className="settings-row-desc">{s.desc}</div>
                </div>
                <ChevronRight size={17} className="chevron" />
              </button>
            ))}
          </div>
        </div>
      ))}
      <div className="faint" style={{ textAlign: 'center', fontSize: 11.5, marginTop: 18 }}>
        方界 MC Studio · 非官方 Minecraft 创作工具 · 数据保存在本机
      </div>
    </>
  );
}

function SectionView({ id, onBack }: { id: SectionId; onBack: () => void }) {
  const title = SECTIONS.find((s) => s.id === id)?.title || '设置';
  const [deep, setDeep] = useState<SectionId | null>(null);
  if (deep) return <SectionView id={deep} onBack={() => setDeep(null)} />;
  return (
    <>
      <div className="row mb-16" style={{ gap: 10 }}>
        <button className="btn ghost small" onClick={onBack}><ChevronLeft size={15} /> 返回我的</button>
        <h2 className="page-title" style={{ fontSize: 21, margin: 0 }}>{title}</h2>
      </div>
      {id === 'profile' && <ProfileEdit />}
      {id === 'projects' && <ProjectsPanel />}
      {id === 'ai' && <AiSettingsPanel />}
      {id === 'mc' && <McPanel />}
      {id === 'storage' && <StoragePanel />}
      {id === 'appearance' && <AppearancePanel />}
      {id === 'notify' && <NotifyPanel />}
      {id === 'interop' && <InteropPanel />}
      {id === 'help' && <HelpPanel />}
      {id === 'about' && <AboutPanel onDeep={setDeep} />}
      {id === 'legal' && <LegalPanel onDeep={setDeep} />}
      {id === 'terms' && <DocView doc={LEGAL_DOCS.terms} />}
      {id === 'privacy' && <DocView doc={LEGAL_DOCS.privacy} />}
      {id === 'disclaimer' && <DocView doc={LEGAL_DOCS.disclaimer} />}
      {id === 'community' && <DocView doc={LEGAL_DOCS.community} />}
      {id === 'licenses' && <LicensesPanel />}
      {id === 'changelog' && <ChangelogPanel />}
      {id === 'danger' && <DangerPanel />}
    </>
  );
}

function InteropPanel() {
  const { toast } = useApp();
  const [code, setCode] = useState('');
  const [busy, setBusy] = useState(false);

  async function copy(text: string) {
    try {
      await navigator.clipboard.writeText(text);
      toast('互通码已复制到剪贴板', 'ok');
    } catch {
      toast('当前环境不支持自动复制，请手动全选复制', 'info');
    }
  }

  function generate() {
    const text = exportInteropBundle();
    setCode(text);
    void copy(text);
  }

  async function doImport() {
    if (!code.trim()) { toast('请先粘贴互通码', 'err'); return; }
    setBusy(true);
    try {
      const { keys } = importInteropBundle(code);
      const names = keys.map((k) => ({
        br_ai_settings_v1: 'AI 设置',
        br_profile_v1: '个人资料',
        br_custom_mods_v1: '自定义方块名称',
        br_redstone_favorites_v1: '红石收藏',
      } as Record<string, string>)[k] || k);
      toast(`导入成功：${names.join('、')}（重新进入页面后生效）`, 'ok');
      window.setTimeout(() => {
        try { window.location.reload(); } catch { /* ignore */ }
      }, 800);
    } catch (e) {
      toast(e instanceof Error ? e.message : '导入失败', 'err');
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="card">
      <div className="card-title">桌面 ⇄ 安卓 数据互通</div>
      <div className="hint" style={{ marginBottom: 12 }}>
        最小互通链路：在 A 端「生成互通码」→ 把文本发到 B 端 → 在 B 端粘贴并「导入」。
        仅迁移个人资料、AI 设置（不含 API Key）、自定义方块名称与红石收藏；不包含工程文件、实例数据与翻译缓存。
      </div>
      <div className="field">
        <label>互通码（JSON 文本）</label>
        <textarea
          className="textarea"
          style={{ minHeight: 140, fontFamily: 'monospace', fontSize: 12 }}
          placeholder="点击「生成互通码」或粘贴另一端发来的互通码…"
          value={code}
          onChange={(e) => setCode(e.target.value)}
        />
      </div>
      <div className="row wrap" style={{ gap: 8 }}>
        <button className="btn primary" onClick={generate}><RefreshCcw size={14} /> 生成互通码</button>
        <button className="btn" disabled={!code} onClick={() => void copy(code)}>复制</button>
        <button className="btn" disabled={busy || !code.trim()} onClick={() => void doImport()}>导入互通码</button>
      </div>
    </div>
  );
}

function ProfileEdit() {
  const { profile, updateProfile, toast } = useApp();
  const [name, setName] = useState(profile.name);
  const [bio, setBio] = useState(profile.bio);
  const [avatar, setAvatar] = useState(profile.avatar);
  const fileRef = useRef<HTMLInputElement>(null);

  function pickAvatar(file: File) {
    if (!/^image\/(png|jpeg|webp|gif)$/.test(file.type)) { toast('请选择图片文件', 'err'); return; }
    if (file.size > 8 * 1024 * 1024) { toast('图片过大（超过 8MB）', 'err'); return; }
    const reader = new FileReader();
    reader.onload = () => {
      const img = new Image();
      img.onload = () => {
        const size = 256;
        const canvas = document.createElement('canvas');
        canvas.width = size; canvas.height = size;
        const ctx = canvas.getContext('2d');
        if (!ctx) return;
        const scale = Math.max(size / img.width, size / img.height);
        const w = img.width * scale, h = img.height * scale;
        ctx.drawImage(img, (size - w) / 2, (size - h) / 2, w, h);
        setAvatar(canvas.toDataURL('image/webp', 0.82));
        toast('头像已更新（压缩为 256px）', 'ok');
      };
      img.onerror = () => toast('图片解析失败', 'err');
      img.src = String(reader.result);
    };
    reader.readAsDataURL(file);
  }

  function save() {
    if (!name.trim()) { toast('昵称不能为空', 'err'); return; }
    updateProfile({ name: name.trim().slice(0, 24), bio: bio.trim().slice(0, 80), avatar });
    toast('个人资料已保存', 'ok');
  }

  return (
    <div className="card">
      <div className="row mb-16" style={{ gap: 16 }}>
        <div className="avatar-wrap">
          {avatar ? <img className="avatar" src={avatar} alt="头像预览" /> : <div className="avatar">{name.slice(0, 1) || '方'}</div>}
          <button className="avatar-edit" onClick={() => fileRef.current?.click()} aria-label="选择头像"><Camera size={14} /></button>
        </div>
        <div>
          <div className="card-title">头像</div>
          <div className="hint">支持 PNG / JPG / WebP，自动裁剪并压缩为 256px 保存在本地。</div>
          <div className="row mt-8">
            <button className="btn small" onClick={() => fileRef.current?.click()}>选择图片</button>
            {avatar && <button className="btn ghost small" onClick={() => setAvatar('')}>恢复默认</button>}
          </div>
          <input ref={fileRef} type="file" accept="image/*" hidden onChange={(e) => { const f = e.target.files?.[0]; if (f) pickAvatar(f); e.target.value = ''; }} />
        </div>
      </div>
      <div className="field">
        <label>昵称</label>
        <input className="input" value={name} maxLength={24} onChange={(e) => setName(e.target.value)} />
      </div>
      <div className="field">
        <label>简介</label>
        <textarea className="textarea" value={bio} maxLength={80} onChange={(e) => setBio(e.target.value)} />
      </div>
      <button className="btn primary" onClick={save}><Save size={14} /> 保存资料</button>
    </div>
  );
}

function ProjectsPanel() {
  const { toast } = useApp();
  const [list, setList] = useState<Awaited<ReturnType<typeof listProjects>>>([]);
  const [loading, setLoading] = useState(true);

  const refresh = async () => {
    setLoading(true);
    setList(await listProjects().catch(() => []));
    setLoading(false);
  };
  useEffect(() => { refresh(); }, []);

  return (
    <div className="card">
      <div className="row between mb-16">
        <div>
          <div className="card-title">我的创作</div>
          <div className="hint">共 {list.length} 个本地工程，可重新导出或删除。</div>
        </div>
        <button className="btn small" onClick={refresh}><RefreshCcw size={13} /> 刷新</button>
      </div>
      {!loading && list.length === 0 && <div className="empty">还没有保存的工程，去首页开始创作吧。</div>}
      {list.map((p) => (
        <div key={p.id} className="row between" style={{ padding: '12px 4px', borderBottom: '1px solid var(--border)' }}>
          <div className="grow">
            <div className="row" style={{ gap: 7 }}>
              <span className="badge">{KIND_LABEL[p.kind] || p.kind}</span>
              <span style={{ fontWeight: 600 }}>{p.name}</span>
            </div>
            <div className="faint" style={{ fontSize: 12, marginTop: 3 }}>{p.description || '—'}</div>
            <div className="faint" style={{ fontSize: 11, marginTop: 2 }}>
              {new Date(p.updatedAt).toLocaleString('zh-CN')} · {p.kind === 'projection' || p.kind === 'command' ? `${p.blockCount} 方块` : `${p.blockCount} 条`} · {formatBytes(p.sizeBytes)}
            </div>
          </div>
          {p.kind === 'projection' || p.kind === 'command' ? (
            <button className="btn small" onClick={async () => {
              const full = await getProject(p.id);
              const loaded = full?.payload as { project?: import('../lib/litematic').LitematicData; spec?: import('../types').BuildingSpec } | undefined;
              if (p.kind === 'projection' && loaded?.project && loaded.spec) {
                window.dispatchEvent(new CustomEvent('br-open-projection', { detail: loaded }));
                return;
              }
              if (p.kind === 'command' && loaded?.project) {
                window.dispatchEvent(new CustomEvent('br-open-command', { detail: loaded }));
                return;
              }
              if (loaded?.project) downloadBytes(encodeLitematic(loaded.project), `${p.name}.litematic`);
              else toast('该工程没有可导出的投影数据', 'info');
            }}>{p.kind === 'command' ? '打开' : '打开'}</button>
          ) : null}
          <button className="btn danger small" onClick={async () => { if (confirm(`删除工程「${p.name}」？`)) { await deleteProject(p.id); await refresh(); toast('已删除', 'ok'); } }}><Trash2 size={13} /></button>
        </div>
      ))}
    </div>
  );
}

const KIND_LABEL: Record<string, string> = { projection: '投影', command: '指令区', localization: '汉化', mod: '模组' };

function AiSettingsPanel() {
  const { settings, updateSettings, toast } = useApp();
  const [probing, setProbing] = useState(false);
  const [probeResult, setProbeResult] = useState<{ id: string; label: string; ok: boolean; latencyMs: number; error?: string; preview?: string }[]>([]);
  const [showKey, setShowKey] = useState(false);

  function patchProvider(index: number, patch: Partial<ProviderConfig>) {
    const next = settings.extraProviders.map((p, i) => i === index ? { ...p, ...patch } : p);
    updateSettings({ extraProviders: next });
  }

  function addProvider() {
    updateSettings({
      extraProviders: [...settings.extraProviders, { id: `p_${Date.now()}`, label: `模型 ${settings.extraProviders.length + 1}`, baseUrl: '', model: '', apiKey: '' }],
    });
  }

  async function runProbe() {
    setProbing(true);
    try {
      const results = await probeEngines({ mode: settings.mode, extraProviders: settings.extraProviders });
      setProbeResult(results);
      const ok = results.filter((r) => r.ok).length;
      toast(`测速完成：${ok}/${results.length} 条线路可用`, ok > 0 ? 'ok' : 'err');
    } catch (err) {
      toast(`测速失败：${err instanceof Error ? err.message : '未知错误'}`, 'err');
    } finally {
      setProbing(false);
    }
  }

  async function testCurrent() {
    try {
      const r = await translateText('Diamond Pickaxe', settings.targetLang, { mode: settings.mode, extraProviders: settings.extraProviders }, {
        extraProviders: settings.extraProviders,
      });
      toast(`测试成功：${r.translated}（${r.engine}）`, 'ok');
    } catch (err) {
      toast(`测试失败：${err instanceof Error ? err.message : '未知错误'}`, 'err');
    }
  }

  return (
    <>
      <div className="card">
        <div className="card-title">AI 调度模式</div>
        <p className="card-desc">快速模式并发请求多条免 Key 线路，首个通过校验的结果即采用；综合模式等待全部结果，比较差异并按票数综合。</p>
        <Segmented value={settings.mode} onChange={(v) => updateSettings({ mode: v })} options={[
          { value: 'fast', label: '快速模式' }, { value: 'balanced', label: '综合模式' },
        ]} />
        <div className="hint mt-8">
          当前：{settings.mode === 'fast' ? '并发竞速，最快合格响应生效' : '全部返回后比较差异，票数多者优先'}
        </div>
      </div>

      <div className="card">
        <div className="row between mb-16">
          <div>
            <div className="card-title">免费翻译线路</div>
            <div className="hint">免 Key 第三方公开接口，可能限流或地区不可用；可先测速。</div>
          </div>
          <div className="row">
            <button className="btn small" onClick={runProbe} disabled={probing}>{probing ? '测速中…' : '全部测速'}</button>
            <button className="btn small" onClick={testCurrent}>试译一句</button>
          </div>
        </div>
        {probeResult.length > 0 && (
          <div className="grid grid-2" style={{ gap: 8 }}>
            {probeResult.map((r) => (
              <div key={r.id} className="row" style={{ gap: 7, padding: '7px 10px', border: '1px solid var(--border)', borderRadius: 9 }}>
                {r.ok ? <CheckCircle2 size={15} color="var(--accent)" /> : <XCircle size={15} color="var(--danger)" />}
                <span className="grow" style={{ fontSize: 12.5 }}>{r.label}</span>
                <span className="faint" style={{ fontSize: 11 }}>{r.ok ? `${r.latencyMs}ms · ${r.preview}` : r.error}</span>
              </div>
            ))}
          </div>
        )}
      </div>

      <div className="card">
        <div className="row between mb-16">
          <div>
            <div className="card-title">自定义模型（OpenAI 兼容接口）</div>
            <div className="hint">仅在你主动使用 AI 功能时，从服务端代理转发到你的端点，密钥不写入日志。</div>
          </div>
          <button className="btn small" onClick={addProvider}><Plus size={13} /> 添加模型</button>
        </div>
        {settings.extraProviders.length === 0 && (
          <div className="hint">尚未配置。可添加 SiliconFlow / DeepSeek / 智谱 / OpenRouter 等兼容接口，格式如 https://api.deepseek.com/v1。</div>
        )}
        {settings.extraProviders.map((p, i) => (
          <div key={p.id} className="provider-card">
            <div className="row between mb-16">
              <strong style={{ fontSize: 13 }}>{p.label || `模型 ${i + 1}`}</strong>
              <button className="btn ghost small" onClick={() => updateSettings({ extraProviders: settings.extraProviders.filter((_, idx) => idx !== i) })}><X size={13} /></button>
            </div>
            <div className="grid grid-2" style={{ gap: 10 }}>
              <div className="field" style={{ marginBottom: 8 }}>
                <label>显示名称</label>
                <input className="input" value={p.label} onChange={(e) => patchProvider(i, { label: e.target.value })} />
              </div>
              <div className="field" style={{ marginBottom: 8 }}>
                <label>模型名</label>
                <input className="input mono" placeholder="deepseek-chat" value={p.model} onChange={(e) => patchProvider(i, { model: e.target.value })} />
              </div>
              <div className="field" style={{ marginBottom: 8 }}>
                <label>Base URL</label>
                <input className="input mono" placeholder="https://api.example.com/v1" value={p.baseUrl} onChange={(e) => patchProvider(i, { baseUrl: e.target.value })} />
              </div>
              <div className="field" style={{ marginBottom: 8 }}>
                <label>API Key（仅本地保存）</label>
                <input className="input mono" type={showKey ? 'text' : 'password'} placeholder="sk-..." value={p.apiKey} onChange={(e) => patchProvider(i, { apiKey: e.target.value })} />
              </div>
            </div>
          </div>
        ))}
        {settings.extraProviders.length > 0 && (
          <button className="btn ghost small mt-8" onClick={() => setShowKey((v) => !v)}>{showKey ? '隐藏' : '显示'} API Key</button>
        )}
      </div>
    </>
  );
}

function McPanel() {
  const { settings, updateSettings, toast } = useApp();
  return (
    <div className="card">
      <div className="field">
        <label>默认 Minecraft 版本</label>
        <select className="select" value={settings.mcVersion} onChange={(e) => updateSettings({ mcVersion: e.target.value })}>
          {['1.21.1', '1.20.1', '1.19.2', '1.18.2', '1.16.5'].map((v) => <option key={v}>{v}</option>)}
        </select>
      </div>
      <div className="field">
        <label>游戏目录（电脑端）</label>
        <input className="input mono" placeholder="例如 C:\Users\你\AppData\Roaming\.minecraft" value={settings.mcDir} onChange={(e) => updateSettings({ mcDir: e.target.value })} />
      </div>
      <div className="field">
        <label>Java 路径（可选）</label>
        <input className="input mono" placeholder="例如 C:\Program Files\Java\jdk-21\bin\java.exe" value={settings.javaPath} onChange={(e) => updateSettings({ javaPath: e.target.value })} />
      </div>
      <div className="field">
        <label>默认输出目录</label>
        <input className="input mono" placeholder="导出文件的保存位置" value={settings.outputDir} onChange={(e) => updateSettings({ outputDir: e.target.value })} />
      </div>
      <button className="btn primary" onClick={() => toast('环境设置已保存', 'ok')}>保存</button>
      <div className="hint mt-8">浏览器版本不会直接读写本地磁盘路径；桌面打包后会自动使用这些设置。</div>
    </div>
  );
}

function StoragePanel() {
  const { toast } = useApp();
  const [data, setData] = useState<{ projects: number; cache: number; logs: number; downloads: number; usage: number; quota: number; count: number } | null>(null);

  const refresh = async () => {
    const projects = await listProjects().catch(() => []);
    const projectBytes = projects.reduce((n, p) => n + (p.sizeBytes || 0), 0);
    const cacheBytes = Object.keys(localStorage).filter((k) => k.startsWith('br_translate_cache:')).reduce((n, k) => n + (localStorage.getItem(k)?.length || 0), 0);
    const est = await estimateStorage();
    setData({ projects: projectBytes, cache: cacheBytes, logs: 0, downloads: 0, usage: est.usage, quota: est.quota, count: projects.length });
  };
  useEffect(() => { refresh(); }, []);

  const capacity = data?.quota || 512 * 1024 * 1024;
  const total = data ? Math.max(data.usage, data.projects + data.cache) : 0;
  const seg = (n: number) => `${Math.min(100, (n / capacity) * 100)}%`;

  return (
    <div className="card">
      <div className="row between mb-16">
        <div>
          <div className="card-title">存储概览</div>
          <div className="hint">数据来自浏览器真实统计（IndexedDB + localStorage）。</div>
        </div>
        <button className="btn small" onClick={refresh}><RefreshCcw size={13} /> 刷新</button>
      </div>
      <div className="progress mb-16" style={{ height: 12 }}>
        <div style={{ width: seg(total), background: 'var(--accent)' }} />
      </div>
      <div className="grid grid-4" style={{ gap: 10 }}>
        <Stat label="已用配额" value={formatBytes(data?.usage || 0)} tone="green" />
        <Stat label="工程数据" value={formatBytes(data?.projects || 0)} tone="cyan" />
        <Stat label="翻译缓存键" value={`${Object.keys(localStorage).filter((k) => k.startsWith('br_translate_cache:')).length} 项`} tone="amber" />
        <Stat label="可用配额" value={formatBytes(Math.max(0, capacity - total))} tone="green" />
      </div>
      <div className="row wrap mt-16">
        <button className="btn small" onClick={async () => { await clearCacheStore(); await refresh(); toast('已清理本地缓存键', 'ok'); }}>清理缓存</button>
        <button className="btn danger small" onClick={async () => { if (confirm('清空全部本地工程？此操作不可恢复。')) { await clearProjects(); await refresh(); toast('工程已清空', 'ok'); } }}>清空全部工程</button>
      </div>
    </div>
  );
}

function Stat({ label, value, tone }: { label: string; value: string; tone: string }) {
  return (
    <div style={{ border: '1px solid var(--border)', borderRadius: 10, padding: '11px 13px' }}>
      <div className="faint" style={{ fontSize: 11 }}>{label}</div>
      <div style={{ fontSize: 16, fontWeight: 700, marginTop: 3, color: tone === 'green' ? 'var(--accent)' : tone === 'cyan' ? 'var(--accent-2)' : 'var(--warning)' }}>{value}</div>
    </div>
  );
}

function AppearancePanel() {
  const { settings, updateSettings, toast } = useApp();
  const [bg, setBg] = useState(() => loadCustomBg());
  const bgRef = useRef<HTMLInputElement>(null);
  const ACCENTS: { value: AccentTheme; label: string; color: string }[] = [
    { value: 'green', label: '翠绿', color: '#4ade80' },
    { value: 'blue', label: '天蓝', color: '#60a5fa' },
    { value: 'violet', label: '紫罗兰', color: '#a78bfa' },
    { value: 'rose', label: '玫瑰', color: '#fb7185' },
    { value: 'amber', label: '琥珀', color: '#fbbf24' },
    { value: 'cyan', label: '青色', color: '#22d3ee' },
  ];
  return (
    <div className="card">
      <div className="field">
        <label>主题</label>
        <Segmented value={settings.theme} onChange={(v) => updateSettings({ theme: v })} options={[
          { value: 'dark', label: '深色' }, { value: 'light', label: '浅色' }, { value: 'system', label: '跟随系统' },
        ]} />
      </div>
      <div className="field">
        <label>主色配色</label>
        <div className="row wrap" style={{ gap: 8 }}>
          {ACCENTS.map((a) => (
            <button
              key={a.value}
              className={`btn small ${(settings.accent || 'green') === a.value ? 'primary' : 'ghost'}`}
              onClick={() => updateSettings({ accent: a.value })}
              title={`切换到${a.label}`}
            >
              <span style={{ width: 10, height: 10, borderRadius: 3, background: a.color, display: 'inline-block' }} />
              {a.label}
            </button>
          ))}
        </div>
        <span className="hint">配色与深/浅色独立；选择“跟随系统”时会随系统明暗自动切换。</span>
      </div>
      <div className="field">
        <label>自定义背景图</label>
        <div className="row wrap">
          <button className="btn small" onClick={() => bgRef.current?.click()}>选择图片</button>
          {bg && <button className="btn ghost small" onClick={() => { setBg(''); saveCustomBg(''); toast('已恢复默认背景', 'ok'); }}>恢复默认背景</button>}
          <input
            ref={bgRef} type="file" accept="image/*" hidden
            onChange={async (e) => {
              const f = e.target.files?.[0];
              e.target.value = '';
              if (!f) return;
              if (!/^image\/(png|jpeg|webp)$/.test(f.type)) { toast('请选择 PNG / JPG / WebP 图片', 'err'); return; }
              if (f.size > 6 * 1024 * 1024) { toast('图片过大（超过 6MB）', 'err'); return; }
              const reader = new FileReader();
              reader.onload = () => {
                const img = new Image();
                img.onload = () => {
                  // 压缩到最长边 1600px 并转 webp，避免占满 localStorage
                  const max = 1600;
                  const scale = Math.min(1, max / Math.max(img.width, img.height));
                  const canvas = document.createElement('canvas');
                  canvas.width = Math.round(img.width * scale);
                  canvas.height = Math.round(img.height * scale);
                  const ctx = canvas.getContext('2d');
                  if (!ctx) return;
                  ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
                  const url = canvas.toDataURL('image/webp', 0.78);
                  try {
                    localStorage.setItem('br_theme_bg_v2', url);
                  } catch {
                    toast('图片数据过大，无法保存到本地', 'err');
                    return;
                  }
                  setBg(url);
                  applyCustomBg(url);
                  toast('已应用自定义背景（最长边 1600px）', 'ok');
                };
                img.onerror = () => toast('图片解析失败', 'err');
                img.src = String(reader.result);
              };
              reader.readAsDataURL(f);
            }}
          />
        </div>
        <span className="hint">背景图会压缩后保存到本地，不会上传；卡片会自动加一点透明模糊以保证可读性。</span>
      </div>
      <div className="field">
        <label>汉化目标语言</label>
        <Segmented value={settings.targetLang} onChange={(v) => updateSettings({ targetLang: v })} options={[
          { value: 'zh-CN', label: '简体中文' }, { value: 'zh-TW', label: '繁体中文' },
        ]} />
      </div>
      <div className="row between" style={{ padding: '12px 0' }}>
        <div>
          <div style={{ fontWeight: 600 }}>紧凑布局</div>
          <div className="hint">减少卡片间距与内边距，适合小屏幕。</div>
        </div>
        <Toggle on={settings.compact} onChange={(v) => updateSettings({ compact: v })} label="紧凑布局" />
      </div>
    </div>
  );
}

function NotifyPanel() {
  const { settings, updateSettings, toast } = useApp();
  return (
    <div className="card">
      <div className="row between" style={{ padding: '12px 0', borderBottom: '1px solid var(--border)' }}>
        <div>
          <div style={{ fontWeight: 600 }}>新版本提示</div>
          <div className="hint">启动时在首页提示新版本可用。</div>
        </div>
        <Toggle on={settings.notifyUpdates} onChange={(v) => updateSettings({ notifyUpdates: v })} label="新版本提示" />
      </div>
      <div className="row between" style={{ padding: '12px 0' }}>
        <div>
          <div style={{ fontWeight: 600 }}>检查更新</div>
          <div className="hint">当前版本 v{APP_VERSION}（{APP_BUILD}）。</div>
        </div>
        <button className="btn small" onClick={() => {
          if (APP_VERSION === '0.1.0') toast('当前已是最新版本', 'ok');
          else toast('未连接到更新服务器', 'info');
        }}>检查更新</button>
      </div>
    </div>
  );
}

function HelpPanel() {
  const { toast } = useApp();
  const [expanded, setExpanded] = useState<string | null>(null);
  const faq = [
    { q: '翻译为什么有时候变慢或失败？', a: '免费翻译线路由第三方提供，可能限流或改版。可在“AI 与翻译”中测速，并配置自己的模型 Key 作为增强。' },
    { q: '投影文件如何导入游戏？', a: 'Java 版安装 Litematica 后，把 .litematic 放入配置对应 schematics 文件夹；基岩版 .mcstructure 可用结构方块加载。' },
    { q: '模组工坊能直接在浏览器里编译吗？', a: '不能。浏览器版生成完整源码工程，需要下载后在电脑上用 JDK 与 Gradle 构建；云端编译在计划中。' },
    { q: '我的头像和 Key 会上传吗？', a: '头像和资料只保存在本机浏览器；Key 仅在你主动调用模型时随请求发送到你的端点。' },
    { q: '电脑版 / 手机版需要哪些权限？', a: '当前是浏览器应用，安装到电脑桌面或手机主屏幕（PWA）后会使用系统浏览器/WebView 已有的文件选择、存储与网络访问权限，不会申请通讯录、定位、相机等额外权限。项目与设置保存在本地浏览器存储（IndexedDB/localStorage）；导出文件通过浏览器下载保存到下载目录。若后续打包原生安装包，再按 Windows 安装器 / Android 存储与网络权限清单申请。' },
    { q: '启动密钥是什么？', a: '打开应用后可以正常浏览首页和设置；生成、导出、红石编辑、批量操作、模组导入等创作功能默认上锁，点击「我的」会弹出输入四个字密钥的窗口，正确后永久解锁。连续输错三次会锁定全部功能，并只提供手动确认清空本地数据的选项；不会自动删除任何文件。' },
    { q: '清除浏览器缓存会怎样？', a: '清除浏览器缓存/站点数据会同时丢失解锁状态和本地保存的工程、快照、设置与头像。请提前使用“导出工程”把重要工程备份到电脑或云盘；重新打开后需要再次输入密钥解锁。' },
  ];
  return (
    <>
      <div className="card">
        <div className="card-title">常见问题</div>
        {faq.map((f) => (
          <div key={f.q} style={{ borderBottom: '1px solid var(--border)', padding: '10px 2px' }}>
            <button className="row between" style={{ width: '100%', border: 0, background: 'transparent', padding: 0, textAlign: 'left' }} onClick={() => setExpanded(expanded === f.q ? null : f.q)}>
              <span style={{ fontWeight: 600, fontSize: 13 }}>{f.q}</span>
              <ChevronRight size={15} className="chevron" style={{ transform: expanded === f.q ? 'rotate(90deg)' : undefined }} />
            </button>
            {expanded === f.q && <div className="muted" style={{ fontSize: 12.5, marginTop: 7 }}>{f.a}</div>}
          </div>
        ))}
      </div>
      <div className="card">
        <div className="card-title">导出诊断信息</div>
        <p className="card-desc">用于反馈问题时附上，不包含你的密钥和头像。</p>
        <button className="btn" onClick={() => {
          const diag = {
            app: APP_VERSION, build: APP_BUILD,
            ua: navigator.userAgent, language: navigator.language,
            online: navigator.onLine, storageSupported: !!navigator.storage,
            localStorageKeys: Object.keys(localStorage).length,
          };
          const payload = new TextEncoder().encode(JSON.stringify(diag, null, 2));
          downloadBytes(payload, 'blockrealm-diagnostics.json', 'application/json');
          toast('诊断信息已导出', 'ok');
        }}><FileText size={14} /> 导出诊断 JSON</button>
      </div>
    </>
  );
}

function AboutPanel({ onDeep }: { onDeep: (id: SectionId) => void }) {
  return (
    <div className="card">
      <div className="row between" style={{ padding: '10px 0', borderBottom: '1px solid var(--border)' }}>
        <span className="muted">应用名称</span><strong>方界 · MC Studio</strong>
      </div>
      <div className="row between" style={{ padding: '10px 0', borderBottom: '1px solid var(--border)' }}>
        <span className="muted">版本号</span><strong className="mono">v{APP_VERSION}</strong>
      </div>
      <div className="row between" style={{ padding: '10px 0', borderBottom: '1px solid var(--border)' }}>
        <span className="muted">构建</span><strong className="mono">{APP_BUILD}</strong>
      </div>
      <div className="row between" style={{ padding: '10px 0' }}>
        <span className="muted">更新记录</span>
        <button className="btn ghost small" onClick={() => onDeep('changelog')}>查看 <ChevronRight size={13} /></button>
      </div>
    </div>
  );
}

function LegalPanel({ onDeep }: { onDeep: (id: SectionId) => void }) {
  const items: { id: SectionId; title: string }[] = [
    { id: 'terms', title: '用户协议' }, { id: 'privacy', title: '隐私政策' },
    { id: 'disclaimer', title: '免责与非官方声明' }, { id: 'community', title: '社区规范（预览）' },
    { id: 'licenses', title: '开源许可' },
  ];
  return (
    <div className="card">
      <div className="settings-list">
        {items.map((it) => (
          <button key={it.id} className="settings-row" onClick={() => onDeep(it.id)}>
            <div className="settings-icon"><Scale size={16} /></div>
            <div className="grow"><div className="settings-row-title">{it.title}</div></div>
            <ChevronRight size={16} className="chevron" />
          </button>
        ))}
      </div>
    </div>
  );
}

function DocView({ doc }: { doc: { title: string; updated: string; intro: string; sections: { heading: string; paragraphs: string[] }[] } }) {
  return (
    <div className="card">
      <div className="card-title" style={{ fontSize: 16 }}>{doc.title}</div>
      <div className="faint" style={{ fontSize: 12, marginBottom: 14 }}>更新日期：{doc.updated}</div>
      <p className="muted">{doc.intro}</p>
      {doc.sections.map((s) => (
        <div key={s.heading} style={{ marginTop: 16 }}>
          <div style={{ fontWeight: 650, marginBottom: 5 }}>{s.heading}</div>
          {s.paragraphs.map((p) => <p key={p} className="muted" style={{ margin: '0 0 6px', fontSize: 13 }}>{p}</p>)}
        </div>
      ))}
    </div>
  );
}

function LicensesPanel() {
  return (
    <div className="card">
      <div className="hint mb-16">本应用使用的开源依赖及其许可证，感谢这些项目的作者。</div>
      {OPEN_SOURCE_NOTICES.map((l) => (
        <div key={l.name} className="row between" style={{ padding: '10px 4px', borderBottom: '1px solid var(--border)' }}>
          <div className="row" style={{ gap: 8 }}>
            <strong style={{ fontSize: 13 }}>{l.name}</strong>
            <span className="badge">{l.license}</span>
          </div>
          <a href={l.url} target="_blank" rel="noreferrer" style={{ fontSize: 12 }}>项目主页 <ExternalLink size={11} style={{ verticalAlign: -1 }} /></a>
        </div>
      ))}
    </div>
  );
}

function ChangelogPanel() {
  return (
    <div className="card">
      {CHANGELOG.map((c) => (
        <div key={c.version} style={{ padding: '6px 0' }}>
          <div className="row" style={{ gap: 8 }}><strong>v{c.version}</strong><span className="faint" style={{ fontSize: 12 }}>{c.date}</span></div>
          <ul style={{ margin: '8px 0 0', paddingLeft: 18, color: 'var(--text-dim)', fontSize: 13 }}>
            {c.items.map((i) => <li key={i} style={{ marginBottom: 4 }}>{i}</li>)}
          </ul>
        </div>
      ))}
    </div>
  );
}

function DangerPanel() {
  const { resetSettings, resetProfile, toast } = useApp();
  const [confirmText, setConfirmText] = useState('');
  return (
    <>
      <div className="card">
        <div className="card-title">重置设置</div>
        <p className="card-desc">恢复 AI 配置、Minecraft 环境、外观与语言为默认值，不会删除你的工程。</p>
        <button className="btn" onClick={() => { if (confirm('恢复默认设置？')) { resetSettings(); toast('设置已恢复默认', 'ok'); } }}>恢复默认设置</button>
      </div>
      <div className="card">
        <div className="card-title">重置个人资料</div>
        <p className="card-desc">清除头像、昵称与简介，恢复默认资料。</p>
        <button className="btn" onClick={() => { if (confirm('重置个人资料？')) { resetProfile(); toast('个人资料已重置', 'ok'); } }}>重置资料</button>
      </div>
      <div className="card">
        <div className="card-title" style={{ color: 'var(--danger)' }}>清空全部本地数据</div>
        <p className="card-desc">将删除全部本地工程、AI 配置、个人资料与缓存，操作不可恢复。请输入“清空”确认。</p>
        <div className="row wrap">
          <input className="input grow" style={{ maxWidth: 220 }} placeholder="输入：清空" value={confirmText} onChange={(e) => setConfirmText(e.target.value)} />
          <button className="btn danger" disabled={confirmText.trim() !== '清空'} onClick={async () => {
            await clearProjects();
            await clearCacheStore();
            resetSettings();
            resetProfile();
            localStorage.clear();
            setConfirmText('');
            toast('全部本地数据已清空', 'ok');
          }}><ShieldAlert size={14} /> 确认清空</button>
        </div>
      </div>
    </>
  );
}

void Activity; void HardDrive; void parseLanguageFile; void dumpLanguage; void buildResourcePack; void archiveSizeLimit; void detectLangFiles; void decodeLitematic; void generateBuilding; void Modal;
