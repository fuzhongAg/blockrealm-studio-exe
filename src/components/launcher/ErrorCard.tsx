// 统一错误组件：显示错误码、可读文案、尝试过的源列表与每个源的失败原因。
// 只读错误信封的 error.detail（单数），不读 details；detail 为空时如实提示未返回诊断信息。
import type { ErrorInfo } from '../../lib/launcher-api';

export function ErrorCard({ error, onRetry, onDismiss }: {
  error: ErrorInfo;
  onRetry?: () => void;
  onDismiss?: () => void;
}) {
  const detailLines = (error.detail || '')
    .split('\n')
    .map((s) => s.trim())
    .filter(Boolean);
  return (
    <div className="error-card" role="alert">
      <div className="row between wrap" style={{ gap: 8 }}>
        <div className="row" style={{ gap: 8 }}>
          <span className="badge err">错误码</span>
          <code className="error-code">{error.code}</code>
        </div>
        <div className="row" style={{ gap: 6 }}>
          {onRetry && <button className="btn small ghost" onClick={onRetry}>重试</button>}
          {onDismiss && <button className="btn small ghost" onClick={onDismiss}>知道了</button>}
        </div>
      </div>
      <div className="error-message">{error.message}</div>
      <div className="error-detail">
        <div className="error-detail-title">尝试过的源与失败原因</div>
        {detailLines.length > 0 ? (
          <ul className="error-source-list">
            {detailLines.map((line, i) => (
              <li key={i}>{line}</li>
            ))}
          </ul>
        ) : (
          <div className="hint">后端未返回 detail 诊断信息（仅提供错误码与文案）</div>
        )}
      </div>
    </div>
  );
}
