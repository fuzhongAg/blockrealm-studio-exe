// 版本选择弹窗：默认只显示 release；开关打开后显示 snapshot / old_beta / old_alpha；
// 清单来自缓存（source=local_cache）时显示“离线缓存”标记；选中后“安装”跳到进度页。
import { useEffect, useMemo, useState } from 'react';
import { Modal, Toggle } from '../Common';
import {
  formatDate,
  formatDay,
  launcherApi,
  normalizeError,
  VERSION_TYPE_LABEL,
  type ErrorInfo,
  type InstanceOut,
  type VersionEntry,
  type VersionListOut,
} from '../../lib/launcher-api';
import { ErrorCard } from './ErrorCard';

export function VersionPickerModal({
  instance,
  onClose,
  onStarted,
}: {
  instance: InstanceOut;
  onClose: () => void;
  onStarted: (taskId: string, title: string) => void;
}) {
  const [list, setList] = useState<VersionListOut | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ErrorInfo | null>(null);
  const [showAll, setShowAll] = useState(false);
  const [selected, setSelected] = useState<string | null>(null);
  const [installing, setInstalling] = useState(false);
  const [loaderType, setLoaderType] = useState(
    ['fabric', 'quilt', 'forge', 'neoforge'].includes(instance.loaderType)
      ? instance.loaderType
      : 'vanilla',
  );
  const [loaderVersion, setLoaderVersion] = useState('');
  const [conflict, setConflict] = useState<ErrorInfo | null>(null);

  const load = async () => {
    setLoading(true);
    setError(null);
    try {
      const out = await launcherApi.listAvailableVersions();
      setList(out);
    } catch (e) {
      setError(normalizeError(e).toInfo());
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void load();
  }, []);

  const rows: VersionEntry[] = useMemo(() => {
    if (!list) return [];
    return showAll ? list.versions : list.versions.filter((v) => v.type === 'release');
  }, [list, showAll]);

  const install = async () => {
    if (!selected) return;
    setInstalling(true);
    setError(null);
    try {
      const { taskId } = await launcherApi.installVersion(instance.instanceId, {
        versionId: selected,
        loaderType,
        loaderVersion: loaderType === 'vanilla' ? '' : loaderVersion.trim(),
      });
      onStarted(taskId, `安装 ${loaderType === 'vanilla' ? '版本' : `${loaderType} `}${selected}`);
    } catch (e) {
      const info = normalizeError(e).toInfo();
      if (info.code === 'IMPORT_CONFLICT') {
        setConflict(info);
      } else {
        setError(info);
      }
      setInstalling(false);
    }
  };

  return (
    <Modal
      title={`为「${instance.name}」选择版本`}
      onClose={onClose}
      footer={
        <>
          <div className="row wrap" style={{ gap: 8 }}>
            <Toggle on={showAll} onChange={setShowAll} label="显示快照与愚人节版" />
            <span className="muted" style={{ fontSize: 12.5 }}>显示快照与愚人节版</span>
          </div>
          <div className="row" style={{ gap: 8 }}>
            <button className="btn ghost" onClick={onClose}>取消</button>
            <button className="btn primary" disabled={!selected || installing} onClick={() => void install()}>
              {installing ? '正在创建任务…' : '安装'}
            </button>
          </div>
        </>
      }
    >
      {list && (
        <div className="row wrap" style={{ gap: 8, marginBottom: 10 }}>
          <span className="badge">{rows.length} 个版本</span>
          {list.source === 'local_cache' && (
            <span className="badge warn">离线缓存</span>
          )}
          {list.source === 'local_cache' && list.cachedAt > 0 && (
            <span className="hint">缓存于 {formatDate(list.cachedAt)}</span>
          )}
          {list.source !== 'local_cache' && (
            <span className="badge ok">实时清单</span>
          )}
        </div>
      )}

      <div className="row wrap" style={{ gap: 10, marginBottom: 10, alignItems: 'center' }}>
        <label className="muted" style={{ fontSize: 12.5 }}>加载器</label>
        <select
          className="input"
          style={{ width: 140 }}
          value={loaderType}
          onChange={(e) => setLoaderType(e.target.value)}
        >
          <option value="vanilla">原版（Vanilla）</option>
          <option value="fabric">Fabric</option>
          <option value="quilt">Quilt</option>
          <option value="forge">Forge（1.13+）</option>
          <option value="neoforge">NeoForge（1.20.1+）</option>
        </select>
        {loaderType !== 'vanilla' && (
          <input
            className="input"
            style={{ width: 220 }}
            placeholder="加载器版本（留空自动选最新稳定版）"
            value={loaderVersion}
            onChange={(e) => setLoaderVersion(e.target.value)}
          />
        )}
        {loaderType === 'forge' && (
          <span className="hint">Forge 1.13+ 需要本机有对应大版本 Java，否则安装会拒绝并提示</span>
        )}
      </div>

      {error && (
        <div style={{ marginBottom: 12 }}>
          <ErrorCard error={error} onRetry={() => void load()} onDismiss={() => setError(null)} />
        </div>
      )}

      {conflict && (
        <Modal
          title="安装冲突"
          onClose={() => setConflict(null)}
          footer={
            <>
              <span className="hint">版本目录已存在但校验不通过（缺 jar、哈希不符或父链断裂）</span>
              <div className="row" style={{ gap: 8 }}>
                <button className="btn ghost" onClick={() => setConflict(null)}>换一个版本</button>
                <button
                  className="btn primary"
                  onClick={() => {
                    setConflict(null);
                    void install();
                  }}
                >
                  重新下载覆盖
                </button>
              </div>
            </>
          }
        >
          <div>{conflict.message}</div>
          <div className="muted" style={{ marginTop: 6, fontSize: 12.5 }}>错误码：{conflict.code}</div>
        </Modal>
      )}

      {loading && <div className="empty">正在读取版本清单…</div>}

      {!loading && list && rows.length === 0 && (
        <div className="empty">当前筛选条件下没有可用版本</div>
      )}

      {!loading && rows.length > 0 && (
        <div className="version-list">
          <div className="version-row version-row-head">
            <span>版本号</span>
            <span>类型</span>
            <span>发布日期</span>
          </div>
          {rows.map((v) => (
            <button
              key={v.versionId}
              className={`version-row ${selected === v.versionId ? 'selected' : ''}`}
              onClick={() => setSelected(v.versionId)}
            >
              <span className="version-id">{v.versionId}</span>
              <span>
                <span className={`badge ${v.type === 'release' ? 'ok' : 'warn'}`}>
                  {VERSION_TYPE_LABEL[v.type] || v.type}
                </span>
              </span>
              <span className="muted">{formatDay(v.releaseTime)}</span>
            </button>
          ))}
        </div>
      )}
    </Modal>
  );
}
