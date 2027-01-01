import { useEffect, useState } from 'react';
import {
  Home as HomeIcon, Sparkles, UserRound, Languages, Boxes, Grid3x3, Clock3, Settings, Layers, Gamepad2, Store, Package,
} from 'lucide-react';
import { AppProvider, useApp } from './components/AppContext';
import { Home } from './pages/Home';
import { Launcher } from './pages/Launcher';
import { ResourceStore } from './pages/ResourceStore';
import { Modpacks } from './pages/Modpacks';
import { Localize } from './pages/Localize';
import { ModWorkshop } from './pages/ModWorkshop';
import { Projection } from './pages/Projection';
import { Commands } from './pages/Commands';
import { ComingSoon } from './pages/ComingSoon';
import { Templates } from './pages/Templates';
import { Mine } from './pages/Mine';
import { GateModal } from './components/Gate';
import type { FriendlyError } from './components/AppContext';

const VALID_VIEWS = ['home', 'launcher', 'store', 'modpacks', 'localize', 'mod', 'projection', 'commands', 'templates', 'apps', 'settings'] as const;
type View = (typeof VALID_VIEWS)[number];

function viewFromHash(): View {
  const raw = (window.location.hash || '').replace(/^#\/?/, '').split('?')[0];
  if ((VALID_VIEWS as readonly string[]).includes(raw)) return raw as View;
  return 'home';
}

function isGateUnlockedState(): boolean {
  try { return localStorage.getItem('br_gate_unlocked_v1') === '1'; } catch { return false; }
}

function AppBody() {
  const { navigate, view, settings, gateOpen, setGateOpen, refreshGate, lastError, clearError, toast } = useApp();

  useEffect(() => {
    if (!window.location.hash) window.location.replace('#/home');
  }, []);

  const openMine = () => {
    navigate('settings');
    if (!isGateUnlockedState()) setGateOpen(true);
    toast('请先输入密钥解锁创作功能', 'info');
  };
  const sidebarItems: { key: string; label: string; icon: typeof HomeIcon; active: boolean; go: () => void }[] = [
    { key: 'home', label: '首页', icon: HomeIcon, active: view === 'home', go: () => navigate('home') },
    { key: 'launcher', label: '游戏实例', icon: Gamepad2, active: view === 'launcher', go: () => navigate('launcher') },
    { key: 'store', label: '资源商店', icon: Store, active: view === 'store', go: () => navigate('store') },
    { key: 'modpacks', label: '整合包', icon: Package, active: view === 'modpacks', go: () => navigate('modpacks') },
    { key: 'localize', label: '汉化工坊', icon: Languages, active: view === 'localize', go: () => navigate('localize') },
    { key: 'mod', label: '模组工坊', icon: Boxes, active: view === 'mod', go: () => navigate('mod') },
    { key: 'templates', label: '投影导入', icon: Layers, active: view === 'templates', go: () => navigate('templates') },
    { key: 'apps', label: '敬请期待', icon: Clock3, active: view === 'apps', go: () => navigate('apps') },
    { key: 'settings', label: '我的', icon: UserRound, active: view === 'settings', go: openMine },
  ];

  const pageTitle =
    view === 'home' ? '首页' :
    view === 'launcher' ? '游戏实例' :
    view === 'store' ? '资源商店' :
    view === 'modpacks' ? '整合包' :
    view === 'localize' ? 'MC 汉化工坊' :
    view === 'mod' ? 'MC 模组工坊' :
    view === 'projection' ? 'AI 创作中心 · 投影工坊' :
    view === 'commands' ? 'AI 创作中心 · 指令区工坊' :
    view === 'templates' ? '投影导入与转换' :
    view === 'apps' ? '敬请期待' : '我的';

  return (
    <div className="app-shell" data-compact={settings.compact ? 'true' : undefined} data-theme-mode={settings.theme}>
      <aside className="sidebar">
        <div className="brand">
          <div className="brand-mark">界</div>
          <div>
            <div className="brand-name">方界 MC Studio</div>
            <div className="brand-sub">v0.1.0 · 本地优先</div>
          </div>
        </div>
        <div className="nav-group-label">主板块</div>
        {sidebarItems.map((it) => (
          <button key={it.key} className={`nav-item ${it.active ? 'active' : ''}`} onClick={it.go}>
            <it.icon size={17} /> {it.label}
          </button>
        ))}
        <div className="nav-spacer" />
        <div className="sidebar-foot">非官方 Minecraft 创作工具<br />数据保存在当前设备</div>
      </aside>

      <div className="mobile-topbar">
        <div className="brand-mark" style={{ width: 32, height: 32, fontSize: 13 }}>界</div>
        <strong>{pageTitle}</strong>
        <div className="grow" />
        <span className="badge">v0.1.0</span>
      </div>

      <main className="content">
        {lastError && (
          <div className="card" style={{ borderColor: 'color-mix(in srgb, var(--danger) 50%, transparent)', marginBottom: 16 }}>
            <div className="row between wrap" style={{ gap: 10 }}>
              <div>
                <div style={{ fontWeight: 700, color: 'var(--danger)' }}>{lastError.title}</div>
                <div className="muted" style={{ fontSize: 12.5, marginTop: 3 }}>{lastError.message}</div>
                {lastError.suggestion && <div className="hint" style={{ marginTop: 4 }}>建议：{lastError.suggestion}</div>}
              </div>
              <button className="btn ghost small" onClick={clearError}>知道了</button>
            </div>
          </div>
        )}
        {view === 'home' && (
          <>
            <div className="page-head">
              <div>
                <h1 className="page-title">首页</h1>
                <p className="page-sub">选择工具开始创作；下方为开发路线预览</p>
              </div>
            </div>
            <Home onOpen={(v) => navigate(v)} />
          </>
        )}
        {view === 'launcher' && <Launcher />}
        {view === 'store' && (
          <>
            <div className="page-head">
              <div>
                <h1 className="page-title">资源商店</h1>
                <p className="page-sub">Modrinth 搜索与安装 · 依赖自动补齐 · 资源包/光影/存档导入 · 精选清单</p>
              </div>
            </div>
            <ResourceStore />
          </>
        )}
        {view === 'modpacks' && (
          <>
            <div className="page-head">
              <div>
                <h1 className="page-title">整合包</h1>
                <p className="page-sub">导入 Modrinth .mrpack · 解析预览 · 安装确认 · 进度与失败清单</p>
              </div>
            </div>
            <Modpacks />
          </>
        )}
        {view === 'localize' && (
          <>
            <div className="page-head">
              <div>
                <h1 className="page-title">MC 汉化工坊</h1>
                <p className="page-sub">识别英文语言文件 · 批量翻译 · 导出资源包</p>
              </div>
            </div>
            <Localize />
          </>
        )}
        {view === 'mod' && (
          <>
            <div className="page-head">
              <div>
                <h1 className="page-title">MC 模组工坊</h1>
                <p className="page-sub">生成 Fabric / Forge 工程与源码，导出后在电脑端用 Gradle 构建</p>
              </div>
            </div>
            <ModWorkshop />
          </>
        )}
        {view === 'templates' && (
          <>
            <div className="page-head">
              <div>
                <h1 className="page-title">投影导入与转换</h1>
                <p className="page-sub">解析 .litematic / .mcstructure，查看、转换与提取指令区</p>
              </div>
            </div>
            <Templates />
          </>
        )}
        {(view === 'projection' || view === 'commands') && (
          <>
            <div className="page-head">
              <div>
                <h1 className="page-title">AI 创作中心</h1>
                <p className="page-sub">建筑投影与指令区工坊 · 参数化生成 · 3D 预览 · 导出工程</p>
              </div>
              <div className="row" style={{ gap: 6 }}>
                <button className={`btn small ${view === 'projection' ? 'primary' : 'ghost'}`} onClick={() => navigate('projection')}>投影工坊</button>
                <button className={`btn small ${view === 'commands' ? 'primary' : 'ghost'}`} onClick={() => navigate('commands')}>指令区工坊</button>
                <button className="btn ghost small" onClick={() => navigate('templates')}><Layers size={13} /> 导入</button>
              </div>
            </div>
            {view === 'projection' ? <Projection /> : <Commands />}
          </>
        )}
        {view === 'apps' && (
          <>
            <div className="page-head">
              <div>
                <h1 className="page-title">敬请期待</h1>
                <p className="page-sub">后续能力规划</p>
              </div>
            </div>
            <ComingSoon />
          </>
        )}
        {view === 'settings' && (
          <>
            <div className="page-head">
              <div>
                <h1 className="page-title">我的</h1>
                <p className="page-sub">个人资料、AI 线路、存储与法律条款</p>
              </div>
            </div>
            <Mine />
          </>
        )}
      </main>

      <nav className="mobile-tabbar">
        <button className={view === 'home' ? 'active' : ''} onClick={() => navigate('home')}><HomeIcon size={19} /> 首页</button>
        <button className={view === 'launcher' ? 'active' : ''} onClick={() => navigate('launcher')}><Gamepad2 size={19} /> 实例</button>
        <button className={view === 'localize' ? 'active' : ''} onClick={() => navigate('localize')}><Languages size={19} /> 汉化</button>
        <button className={view === 'mod' ? 'active' : ''} onClick={() => navigate('mod')}><Boxes size={19} /> 模组</button>
        <button className={view === 'projection' || view === 'commands' ? 'active' : ''} onClick={() => navigate('projection')}><Sparkles size={19} /> AI 创作</button>
        <button className={view === 'apps' ? 'active' : ''} onClick={() => navigate('apps')}><Grid3x3 size={19} /> 敬请期待</button>
        <button className={view === 'settings' ? 'active' : ''} onClick={() => { navigate('settings'); setGateOpen(true); }}><UserRound size={19} /> 我的</button>
      </nav>
      {gateOpen && (
        <GateModal
          onClose={() => setGateOpen(false)}
          onUnlocked={() => { refreshGate(); setGateOpen(false); }}
          onLockedOut={() => refreshGate()}
        />
      )}
    </div>
  );
}

export default function App() {
  const [view, setView] = useState<View>(() => viewFromHash());
  const navigate = (v: string) => {
    const target = (VALID_VIEWS as readonly string[]).includes(v) ? v : 'home';
    if (viewFromHash() !== target) {
      window.location.hash = `#/${target}`;
    }
  };
  useEffect(() => {
    const onHash = () => setView(viewFromHash());
    window.addEventListener('hashchange', onHash);
    return () => window.removeEventListener('hashchange', onHash);
  }, []);
  return (
    <AppProvider navigate={navigate} view={view}>
      <AppBody />
    </AppProvider>
  );
}

void Settings;
