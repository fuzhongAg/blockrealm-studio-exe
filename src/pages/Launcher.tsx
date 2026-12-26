// 实例列表页（启动器）：卡片显示实例名、版本、加载器、创建时间；支持新建、切换、删除（二次确认）。
// 所有数据来自后端命令（instance/list 等），前端不判断“已装/可更新”，不拼文件路径。
import { useCallback, useEffect, useState } from 'react';
import { Plus, RefreshCw, Trash2, Play, CheckCircle2 } from 'lucide-react';
import { Modal } from '../components/Common';
import { CreateInstanceModal } from '../components/launcher/CreateInstanceModal';
import { InstanceDetailModal } from '../components/launcher/InstanceDetailModal';
import { VersionPickerModal } from '../components/launcher/VersionPickerModal';
import { DownloadProgress } from '../components/launcher/DownloadProgress';
import { ErrorCard } from '../components/launcher/ErrorCard';
import {
  formatDate,
  launcherApi,
  LOADER_LABEL,
  normalizeError,
  type AccountStatusOut,
  type ErrorInfo,
  type InstanceOut,
} from '../lib/launcher-api';

interface ProgressTask {
  taskId: string;
  title: string;
}

export function Launcher() {
  const [instances, setInstances] = useState<InstanceOut[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ErrorInfo | null>(null);
  const [currentId, setCurrentId] = useState<string | null>(null);
  const [showCreate, setShowCreate] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<InstanceOut | null>(null);
  const [pickerInstance, setPickerInstance] = useState<InstanceOut | null>(null);
  const [detailInstanceId, setDetailInstanceId] = useState<string | null>(null);
  const [progress, setProgress] = useState<ProgressTask | null>(null);
  const [deleting, setDeleting] = useState(false);
  const [switching, setSwitching] = useState<string | null>(null);
  const [account, setAccount] = useState<AccountStatusOut | null>(null);
  const [accountName, setAccountName] = useState('');
  const [accountBusy, setAccountBusy] = useState(false);
  const [accountError, setAccountError] = useState<ErrorInfo | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const list = await launcherApi.instanceList();
      setInstances(list);
    } catch (e) {
      setError(normalizeError(e).toInfo());
    } finally {
      setLoading(false);
    }
  }, []);

  const loadAccount = useCallback(async () => {
    try {
      const st = await launcherApi.accountGetStatus();
      setAccount(st);
    } catch (e) {
      setAccountError(normalizeError(e).toInfo());
    }
  }, []);

  useEffect(() => {
    void load();
    void loadAccount();
  }, [load, loadAccount]);

  const loginOffline = async () => {
    setAccountError(null);
    setAccountBusy(true);
    try {
      await launcherApi.accountLoginOffline(accountName.trim());
      setAccountName('');
      await loadAccount();
    } catch (e) {
      setAccountError(normalizeError(e).toInfo());
    } finally {
      setAccountBusy(false);
    }
  };

  const logout = async () => {
    setAccountError(null);
    setAccountBusy(true);
    try {
      await launcherApi.accountLogout();
      await loadAccount();
    } catch (e) {
      setAccountError(normalizeError(e).toInfo());
    } finally {
      setAccountBusy(false);
    }
  };

  const detailInstance = detailInstanceId
    ? instances.find((i) => i.instanceId === detailInstanceId) || null
    : null;

  const switchInstance = async (inst: InstanceOut) => {
    setSwitching(inst.instanceId);
    setError(null);
    try {
      await launcherApi.instanceSwitch(inst.instanceId);
      setCurrentId(inst.instanceId);
    } catch (e) {
      setError(normalizeError(e).toInfo());
    } finally {
      setSwitching(null);
    }
  };

  const confirmDelete = async () => {
    if (!deleteTarget) return;
    setDeleting(true);
    setError(null);
    try {
      await launcherApi.instanceDelete(deleteTarget.instanceId);
      if (currentId === deleteTarget.instanceId) setCurrentId(null);
      setDeleteTarget(null);
      await load();
    } catch (e) {
      setError(normalizeError(e).toInfo());
      setDeleteTarget(null);
    } finally {
      setDeleting(false);
    }
  };

  return (
    <>
      <div className="page-head">
        <div>
          <h1 className="page-title">游戏实例</h1>
          <p className="page-sub">管理实例、安装版本与启动游戏；当前实例以本次会话内的切换结果标记</p>
        </div>
        <div className="row" style={{ gap: 8 }}>
          <button className="btn ghost small" onClick={() => void load()} disabled={loading}>
            <RefreshCw size={14} /> 刷新
          </button>
          <button className="btn primary" onClick={() => setShowCreate(true)}>
            <Plus size={15} /> 新建实例
          </button>
        </div>
      </div>

      {progress && (
        <DownloadProgress
          taskId={progress.taskId}
          title={progress.title}
          sourceName="官方源"
          onBack={() => {
            setProgress(null);
            void load();
          }}
          onFinished={() => {
            void load();
          }}
        />
      )}

      {!progress && (
        <>
          <div className="card" style={{ padding: 14, marginBottom: 14 }}>
            {account && account.accountId ? (
              <div className="row between wrap" style={{ gap: 8 }}>
                <div className="row wrap" style={{ gap: 8 }}>
                  <span className="badge ok">离线账户</span>
                  <strong>{account.playerName}</strong>
                  <span className="hint">accountId：{account.accountId}</span>
                </div>
                <button className="btn small ghost" disabled={accountBusy} onClick={() => void logout()}>
                  登出
                </button>
              </div>
            ) : (
              <div className="row wrap" style={{ gap: 8 }}>
                <span className="badge">未登录</span>
                <input
                  className="input"
                  style={{ maxWidth: 220 }}
                  value={accountName}
                  onChange={(e) => setAccountName(e.target.value)}
                  placeholder="离线玩家名（3~16 位字母/数字/下划线，字母开头）"
                />
                <button className="btn small primary" disabled={accountBusy || !accountName.trim()} onClick={() => void loginOffline()}>
                  {accountBusy ? '正在登录…' : '登录离线账户'}
                </button>
                <span className="hint">启动游戏需要离线账户（accountId 来自 account/login_offline）</span>
              </div>
            )}
            {accountError && (
              <div style={{ marginTop: 10 }}>
                <ErrorCard error={accountError} onDismiss={() => setAccountError(null)} />
              </div>
            )}
          </div>

          {error && (
            <div style={{ marginBottom: 14 }}>
              <ErrorCard error={error} onRetry={() => void load()} onDismiss={() => setError(null)} />
            </div>
          )}

          {loading && instances.length === 0 && <div className="empty">正在读取实例列表…</div>}

          {!loading && instances.length === 0 && (
            <div className="card empty">
              <h3>还没有实例</h3>
              <p className="muted">点击右上角“新建实例”，授权一个游戏目录后即可开始。</p>
              <button className="btn primary" onClick={() => setShowCreate(true)}>
                <Plus size={15} /> 新建实例
              </button>
            </div>
          )}

          {instances.length > 0 && (
            <div className="grid grid-2">
              {instances.map((inst) => {
                const isCurrent = currentId === inst.instanceId;
                return (
                  <div key={inst.instanceId} className={`card instance-card ${isCurrent ? 'is-current' : ''}`}>
                    <div className="row between wrap" style={{ gap: 8 }}>
                      <div className="row" style={{ gap: 8 }}>
                        <strong className="instance-name">{inst.name}</strong>
                        {isCurrent && (
                          <span className="badge ok"><CheckCircle2 size={12} /> 当前实例</span>
                        )}
                        <span className="badge">{inst.instanceType === 'server' ? '服务端' : '客户端'}</span>
                        <span className="badge">{inst.storageMode === 'shared' ? '共享目录' : '独立目录'}</span>
                      </div>
                    </div>

                    <table className="entry-table" style={{ marginTop: 10 }}>
                      <tbody>
                        <tr>
                          <td className="entry-key">版本</td>
                          <td>
                            {inst.versionId
                              ? <span>{inst.versionId}</span>
                              : <span className="muted">未安装版本</span>}
                          </td>
                        </tr>
                        <tr>
                          <td className="entry-key">加载器</td>
                          <td>{LOADER_LABEL[inst.loaderType] || inst.loaderType || '—'}</td>
                        </tr>
                        <tr>
                          <td className="entry-key">创建时间</td>
                          <td className="muted">{formatDate(inst.createdAt)}</td>
                        </tr>
                        <tr>
                          <td className="entry-key">目录</td>
                          <td className="muted">{inst.dirPathMasked}</td>
                        </tr>
                      </tbody>
                    </table>

                    <div className="row wrap" style={{ gap: 8, marginTop: 14 }}>
                      {!isCurrent && (
                        <button
                          className="btn small"
                          disabled={switching === inst.instanceId}
                          onClick={() => void switchInstance(inst)}
                        >
                          {switching === inst.instanceId ? '切换中…' : '设为当前'}
                        </button>
                      )}
                      <button className="btn small primary" onClick={() => setDetailInstanceId(inst.instanceId)}>
                        <Play size={13} /> 已装内容 / 启动
                      </button>
                      <button className="btn small" onClick={() => setPickerInstance(inst)}>
                        安装版本
                      </button>
                      <button className="btn small danger" onClick={() => setDeleteTarget(inst)}>
                        <Trash2 size={13} /> 删除
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </>
      )}

      {showCreate && (
        <CreateInstanceModal
          onClose={() => setShowCreate(false)}
          onCreated={async () => {
            setShowCreate(false);
            await load();
          }}
        />
      )}

      {deleteTarget && (
        <Modal
          title="删除实例"
          onClose={() => setDeleteTarget(null)}
          footer={
            <>
              <button className="btn ghost" onClick={() => setDeleteTarget(null)}>取消</button>
              <button className="btn danger" disabled={deleting} onClick={() => void confirmDelete()}>
                {deleting ? '正在删除…' : '确认删除'}
              </button>
            </>
          }
        >
          <p style={{ marginTop: 0 }}>
            确认删除实例「{deleteTarget.name}」？此操作不可恢复。
          </p>
          <div className="hint">删除只移除实例登记，不会删除磁盘上的游戏文件。</div>
        </Modal>
      )}

      {pickerInstance && (
        <VersionPickerModal
          instance={pickerInstance}
          onClose={() => setPickerInstance(null)}
          onStarted={(taskId, title) => {
            setPickerInstance(null);
            setProgress({ taskId, title });
          }}
        />
      )}

      {detailInstance && (
        <InstanceDetailModal
          instance={detailInstance}
          account={account || { mode: 'offline', playerName: '', accountId: '' }}
          onClose={() => setDetailInstanceId(null)}
          onPickVersion={() => {
            setPickerInstance(detailInstance);
            setDetailInstanceId(null);
          }}
          onStartJavaInstall={(taskId, title) => {
            setDetailInstanceId(null);
            setProgress({ taskId, title });
          }}
          onStartInstall={(taskId, title) => {
            setDetailInstanceId(null);
            setProgress({ taskId, title });
          }}
        />
      )}
    </>
  );
}
