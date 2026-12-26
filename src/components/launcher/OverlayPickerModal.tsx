// 叠加层选择弹窗（OptiFine / LiteLoader）：清单来自 launcher/list_overlays；
// parseOk=false 时必须提示“版本列表可能不是最新”；安装走 install_overlay，进度跳到进度页。
import { useState } from 'react';
import { Modal } from '../Common';
import {
  launcherApi,
  normalizeError,
  OVERLAY_KIND_LABEL,
  OVERLAY_SOURCE_LABEL,
  type ErrorInfo,
  type InstanceOut,
  type ListOverlaysOut,
  type OverlayEntry,
} from '../../lib/launcher-api';
import { ErrorCard } from './ErrorCard';

export function OverlayPickerModal({
  instance,
  onClose,
  onStarted,
}: {
  instance: InstanceOut;
  onClose: () => void;
  onStarted: (taskId: string, title: string) => void;
}) {
  const [kind, setKind] = useState<'optifine' | 'liteloader'>('optifine');
  const [mcVersion, setMcVersion] = useState(
    /^\d+(\.\d+)*$/.test(instance.versionId) ? instance.versionId : '',
  );
  const [list, setList] = useState<ListOverlaysOut | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<ErrorInfo | null>(null);
  const [selected, setSelected] = useState<OverlayEntry | null>(null);
  const [installing, setInstalling] = useState(false);

  const load = async () => {
    if (!mcVersion.trim()) {
      setError({ code: 'INVALID_ARGUMENT', message: '请填写要叠加的 MC 版本号（如 1.21.4）' });
      return;
    }
    setLoading(true);
    setError(null);
    setSelected(null);
    try {
      const out = await launcherApi.listOverlays(kind, mcVersion.trim());
      setList(out);
    } catch (e) {
      setList(null);
      setError(normalizeError(e).toInfo());
    } finally {
      setLoading(false);
    }
  };

  const install = async () => {
    if (!selected) return;
    setInstalling(true);
    setError(null);
    try {
      const out = await launcherApi.installOverlay(instance.instanceId, kind, selected.overlayId);
      onStarted(out.taskId, `安装叠加层 ${out.versionId}`);
    } catch (e) {
      setError(normalizeError(e).toInfo());
      setInstalling(false);
    }
  };

  return (
    <Modal
      title={`为「${instance.name}」叠加 OptiFine / LiteLoader`}
      onClose={onClose}
      footer={
        <>
          <span className="hint">叠加层会生成新版本目录，原版本目录不动；安装后不自动切换版本</span>
          <div className="row" style={{ gap: 8 }}>
            <button className="btn ghost" onClick={onClose}>取消</button>
            <button className="btn primary" disabled={!selected || installing} onClick={() => void install()}>
              {installing ? '正在创建任务…' : '安装叠加层'}
            </button>
          </div>
        </>
      }
    >
      <div className="row wrap" style={{ gap: 10, marginBottom: 10, alignItems: 'center' }}>
        <label className="muted" style={{ fontSize: 12.5 }}>类型</label>
        <select
          className="input"
          style={{ width: 150 }}
          value={kind}
          onChange={(e) => {
            setKind(e.target.value as 'optifine' | 'liteloader');
            setList(null);
            setSelected(null);
          }}
        >
          <option value="optifine">OptiFine</option>
          <option value="liteloader">LiteLoader（≤1.12.2）</option>
        </select>
        <input
          className="input"
          style={{ width: 150 }}
          placeholder="MC 版本号，如 1.21.4"
          value={mcVersion}
          onChange={(e) => setMcVersion(e.target.value)}
        />
        <button className="btn small" onClick={() => void load()} disabled={loading}>
          {loading ? '读取中…' : '读取版本列表'}
        </button>
      </div>

      {error && (
        <div style={{ marginBottom: 12 }}>
          <ErrorCard error={error} onDismiss={() => setError(null)} />
        </div>
      )}

      {list && (
        <div className="row wrap" style={{ gap: 8, marginBottom: 10 }}>
          <span className="badge">{list.overlays.length} 个版本</span>
          {!list.parseOk && <span className="badge warn">版本列表可能不是最新（已降级）</span>}
          {list.parseOk && <span className="badge ok">官网实时解析</span>}
        </div>
      )}

      {list && list.overlays.length === 0 && (
        <div className="empty">该 MC 版本没有可用的 {OVERLAY_KIND_LABEL[kind]} 版本</div>
      )}

      {list && list.overlays.length > 0 && (
        <div className="version-list">
          <div className="version-row version-row-head">
            <span>版本</span>
            <span>渠道 / 配套 Forge</span>
            <span>来源</span>
          </div>
          {list.overlays.map((o) => (
            <button
              key={o.overlayId}
              className={`version-row ${selected?.overlayId === o.overlayId ? 'selected' : ''}`}
              onClick={() => setSelected(o)}
            >
              <span className="version-id">{o.version}</span>
              <span className="row" style={{ gap: 6 }}>
                <span className={`badge ${o.channel === 'release' ? 'ok' : 'warn'}`}>
                  {o.channel === 'release' ? '正式版' : '预览版'}
                </span>
                {o.forgeVersion && <span className="muted">Forge {o.forgeVersion}</span>}
              </span>
              <span className="muted">{OVERLAY_SOURCE_LABEL[o.source] || o.source}</span>
            </button>
          ))}
        </div>
      )}
    </Modal>
  );
}
