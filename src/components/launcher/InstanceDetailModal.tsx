// 实例详情：先只显示“这个实例装了什么”（版本与加载器，数据来自 instance/list），
// 并提供启动入口（Java 运行时选择/安装走 list_java_runtimes / install_java / launch_game）。
import { useEffect, useMemo, useState } from 'react';
import { Modal } from '../Common';
import {
  formatDate,
  launcherApi,
  LOADER_LABEL,
  normalizeError,
  type AccountStatusOut,
  type ErrorInfo,
  type InstanceOut,
  type LaunchOut,
  type ListJavaRuntimesOut,
} from '../../lib/launcher-api';
import { ErrorCard } from './ErrorCard';
import { OverlayPickerModal } from './OverlayPickerModal';
import { ANDROID_LAUNCH_TIP, isAndroidPlatform, isTauriRuntime } from '../../lib/platform';

export function InstanceDetailModal({
  instance,
  account,
  onClose,
  onPickVersion,
  onStartJavaInstall,
  onStartInstall,
}: {
  instance: InstanceOut;
  account: AccountStatusOut;
  onClose: () => void;
  onPickVersion: () => void;
  onStartJavaInstall: (taskId: string, title: string) => void;
  onStartInstall: (taskId: string, title: string) => void;
}) {
  const [overlayOpen, setOverlayOpen] = useState(false);
  const [javaList, setJavaList] = useState<ListJavaRuntimesOut | null>(null);
  const [loadingJava, setLoadingJava] = useState(true);
  const [javaError, setJavaError] = useState<ErrorInfo | null>(null);
  const [selectedJavaId, setSelectedJavaId] = useState<string>('');
  const [installingJava, setInstallingJava] = useState<string | null>(null);

  const [memoryMB, setMemoryMB] = useState('2048');
  const [minMemoryMB, setMinMemoryMB] = useState('512');
  const [jvmPreset, setJvmPreset] = useState('balanced');
  const [fullscreen, setFullscreen] = useState(false);
  const [noVsync, setNoVsync] = useState(false);
  const [windowed, setWindowed] = useState(false);

  const [launching, setLaunching] = useState(false);
  const [launchOut, setLaunchOut] = useState<LaunchOut | null>(null);
  const [launchError, setLaunchError] = useState<ErrorInfo | null>(null);
  const [launchTip, setLaunchTip] = useState('');
  const android = isAndroidPlatform();
  const tauri = isTauriRuntime();

  const loadJava = async () => {
    setLoadingJava(true);
    setJavaError(null);
    try {
      const out = await launcherApi.listJavaRuntimes();
      setJavaList(out);
    } catch (e) {
      setJavaError(normalizeError(e).toInfo());
    } finally {
      setLoadingJava(false);
    }
  };

  useEffect(() => {
    if (!tauri) {
      setLoadingJava(false);
      return;
    }
    void loadJava();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const installed = useMemo(
    () => (javaList?.runtimes || []).filter((r) => r.isInstalled && r.javaId),
    [javaList],
  );

  useEffect(() => {
    if (installed.length > 0 && !installed.some((r) => r.javaId === selectedJavaId)) {
      setSelectedJavaId(installed[0].javaId || '');
    }
  }, [installed, selectedJavaId]);

  const installJava = async (runtimeId: string, major: number) => {
    setInstallingJava(runtimeId);
    setJavaError(null);
    try {
      const { taskId } = await launcherApi.installJava(runtimeId);
      onStartJavaInstall(taskId, `安装 Java ${major}（${runtimeId}）`);
    } catch (e) {
      setJavaError(normalizeError(e).toInfo());
    } finally {
      setInstallingJava(null);
    }
  };

  const launch = async () => {
    setLaunchError(null);
    setLaunchOut(null);
    if (android) {
      // M20/M17：Android 端不做 JVM/OpenGL 启动，只提示「下一期实现」。
      setLaunchTip(ANDROID_LAUNCH_TIP);
      return;
    }
    setLaunchTip('');
    setLaunching(true);
    try {
      const argPreset: string[] = [];
      if (noVsync) argPreset.push('noVsync');
      if (windowed) argPreset.push('windowed');
      const out = await launcherApi.launchGame(instance.instanceId, selectedJavaId, account.accountId, {
        memoryMB: Number(memoryMB) || 2048,
        minMemoryMB: Number(minMemoryMB) || 512,
        windowWidth: 854,
        windowHeight: 480,
        fullscreen,
        jvmPreset,
        argPreset,
      });
      setLaunchOut(out);
    } catch (e) {
      setLaunchError(normalizeError(e).toInfo());
    } finally {
      setLaunching(false);
    }
  };

  const hasVersion = Boolean(instance.versionId);

  return (
    <Modal title={`实例：${instance.name}`} onClose={onClose}>
      <div className="card" style={{ padding: 16 }}>
        <div className="card-title">这个实例装了什么</div>
        <table className="entry-table">
          <tbody>
            <tr>
              <td className="entry-key">版本</td>
              <td>
                {hasVersion ? instance.versionId : <span className="muted">尚未安装版本</span>}
                <button className="btn small" style={{ marginLeft: 10 }} onClick={onPickVersion}>
                  {hasVersion ? '更换/安装版本' : '安装版本'}
                </button>
                {hasVersion && (
                  <button className="btn small" style={{ marginLeft: 6 }} onClick={() => setOverlayOpen(true)}>
                    叠加层（OptiFine / LiteLoader）
                  </button>
                )}
              </td>
            </tr>
            <tr>
              <td className="entry-key">加载器</td>
              <td>{LOADER_LABEL[instance.loaderType] || instance.loaderType || '—'}</td>
            </tr>
            <tr>
              <td className="entry-key">实例类型</td>
              <td>{instance.instanceType === 'server' ? '服务端' : '客户端'}</td>
            </tr>
            <tr>
              <td className="entry-key">存储模式</td>
              <td>{instance.storageMode === 'shared' ? '共享目录' : '独立目录'}</td>
            </tr>
            <tr>
              <td className="entry-key">目录</td>
              <td className="muted">{instance.dirPathMasked}</td>
            </tr>
            <tr>
              <td className="entry-key">创建时间</td>
              <td className="muted">{formatDate(instance.createdAt)}</td>
            </tr>
          </tbody>
        </table>
        <div className="hint" style={{ marginTop: 8 }}>模组、资源包等清单将在后续里程碑接入。</div>
      </div>

      <div className="card" style={{ padding: 16 }}>
        <div className="card-title">启动游戏</div>

        <div className="field">
          <label>Java 运行时</label>
          {loadingJava && <div className="hint">正在读取 Java 运行时列表…</div>}
          {javaError && <ErrorCard error={javaError} onRetry={() => void loadJava()} onDismiss={() => setJavaError(null)} />}
          {!loadingJava && javaList && (
            <>
              {installed.length > 0 ? (
                <select className="select" value={selectedJavaId} onChange={(e) => setSelectedJavaId(e.target.value)}>
                  {installed.map((r) => (
                    <option key={r.javaId} value={r.javaId}>
                      Java {r.major} · {r.vendor} · {r.arch} · {r.version}
                    </option>
                  ))}
                </select>
              ) : (
                <div className="hint">尚未安装 Java 运行时，可从下方选择一档安装：</div>
              )}
              {javaList.source === 'local_cache' && (
                <div className="hint">Java 列表来自离线缓存（{formatDate(javaList.cachedAt)}）</div>
              )}
              <div className="row wrap" style={{ gap: 8, marginTop: 8 }}>
                {javaList.runtimes.map((r) => (
                  <button
                    key={r.runtimeId}
                    className="btn small"
                    disabled={r.isInstalled || installingJava === r.runtimeId}
                    onClick={() => void installJava(r.runtimeId, r.major)}
                  >
                    {r.isInstalled
                      ? `已装 Java ${r.major}`
                      : installingJava === r.runtimeId
                        ? `正在创建任务 Java ${r.major}…`
                        : `安装 Java ${r.major}`}
                  </button>
                ))}
              </div>
            </>
          )}
        </div>

        <div className="row wrap" style={{ gap: 12 }}>
          <div className="field" style={{ flex: 1, minWidth: 120 }}>
            <label>最大内存（MB）</label>
            <input className="input" value={memoryMB} onChange={(e) => setMemoryMB(e.target.value)} />
          </div>
          <div className="field" style={{ flex: 1, minWidth: 120 }}>
            <label>最小内存（MB）</label>
            <input className="input" value={minMemoryMB} onChange={(e) => setMinMemoryMB(e.target.value)} />
          </div>
          <div className="field" style={{ flex: 1, minWidth: 140 }}>
            <label>JVM 预设</label>
            <select className="select" value={jvmPreset} onChange={(e) => setJvmPreset(e.target.value)}>
              <option value="balanced">balanced（均衡）</option>
              <option value="lowLatency">lowLatency（低延迟）</option>
            </select>
          </div>
        </div>

        <div className="row wrap" style={{ gap: 14, marginBottom: 12 }}>
          <label className="row" style={{ gap: 6, fontSize: 12.5 }}>
            <input type="checkbox" checked={fullscreen} onChange={(e) => setFullscreen(e.target.checked)} /> 全屏
          </label>
          <label className="row" style={{ gap: 6, fontSize: 12.5 }}>
            <input type="checkbox" checked={noVsync} onChange={(e) => setNoVsync(e.target.checked)} /> 关闭垂直同步（noVsync）
          </label>
          <label className="row" style={{ gap: 6, fontSize: 12.5 }}>
            <input type="checkbox" checked={windowed} onChange={(e) => setWindowed(e.target.checked)} /> 窗口化（windowed）
          </label>
        </div>

        <div className="row" style={{ gap: 8 }}>
          <button
            className="btn primary"
            disabled={launching || (!android && (!selectedJavaId || !hasVersion || !account.accountId))}
            onClick={() => void launch()}
          >
            {launching ? '正在启动…' : '启动游戏'}
          </button>
          {!android && !account.accountId && <span className="hint">请先在实例页登录离线账户</span>}
          {!android && !hasVersion && <span className="hint">请先为该实例安装一个版本</span>}
          {!android && hasVersion && !selectedJavaId && !loadingJava && <span className="hint">请先安装并选择一个 Java 运行时</span>}
        </div>

        {launchTip && (
          <div className="hint" role="status" style={{ marginTop: 10 }} data-testid="android-launch-tip">
            {launchTip}
          </div>
        )}
        {launchOut && (
          <div className="hint" style={{ marginTop: 10 }}>
            已启动：pid={launchOut.pid}，logStreamId={launchOut.logStreamId}（日志写入 launch.log）
          </div>
        )}
        {launchError && (
          <div style={{ marginTop: 10 }}>
            <ErrorCard error={launchError} onDismiss={() => setLaunchError(null)} />
          </div>
        )}
      </div>
      {overlayOpen && (
        <OverlayPickerModal
          instance={instance}
          onClose={() => setOverlayOpen(false)}
          onStarted={(taskId, title) => {
            setOverlayOpen(false);
            onStartInstall(taskId, title);
          }}
        />
      )}
    </Modal>
  );
}
