// 下载进度页：显示下载源、实时速度、已下载/总字节、剩余时间、取消按钮。
// 数据只读 task:progress 的 done/total/speed（比例与剩余时间由前端按 done/total/speed 自算）。
import { useEffect, useMemo, useRef, useState } from 'react';
import {
  formatBytes,
  formatDuration,
  launcherApi,
  normalizeError,
  onTaskCancelled,
  onTaskDone,
  onTaskError,
  onTaskProgress,
  PHASE_LABEL,
  type ErrorInfo,
  type TaskProgress,
} from '../../lib/launcher-api';
import { ErrorCard } from './ErrorCard';

type Status = 'running' | 'done' | 'error' | 'cancelled';

export function DownloadProgress({
  taskId,
  title,
  sourceName,
  onBack,
  onFinished,
}: {
  taskId: string;
  title: string;
  /** 当前下载源名称（后端暂未在事件里下发源字段，默认显示官方源） */
  sourceName?: string;
  onBack: () => void;
  onFinished?: (result: Record<string, unknown>) => void;
}) {
  const [progress, setProgress] = useState<TaskProgress | null>(null);
  const [status, setStatus] = useState<Status>('running');
  const [error, setError] = useState<ErrorInfo | null>(null);
  const [result, setResult] = useState<Record<string, unknown> | null>(null);
  const [cancelling, setCancelling] = useState(false);
  const finishedRef = useRef(onFinished);
  finishedRef.current = onFinished;

  useEffect(() => {
    let alive = true;
    const unlisteners: Array<() => void> = [];
    const track = (p: Promise<{ (): void }>) => {
      p.then((un) => {
        if (alive) unlisteners.push(un);
        else un();
      }).catch(() => undefined);
    };
    track(onTaskProgress((p) => {
      if (p.taskId === taskId) setProgress(p);
    }));
    track(onTaskDone((p) => {
      if (p.taskId !== taskId) return;
      setStatus('done');
      setResult(p.result);
      finishedRef.current?.(p.result);
    }));
    track(onTaskError((p) => {
      if (p.taskId !== taskId) return;
      setStatus('error');
      setError({ code: p.code, message: p.message });
    }));
    track(onTaskCancelled((p) => {
      if (p.taskId !== taskId) return;
      setStatus('cancelled');
    }));
    return () => {
      alive = false;
      unlisteners.forEach((un) => un());
    };
  }, [taskId]);

  const percent = useMemo(() => {
    if (!progress || progress.total <= 0) return 0;
    return Math.max(0, Math.min(100, (progress.done / progress.total) * 100));
  }, [progress]);

  const remainingSeconds = useMemo(() => {
    if (!progress || progress.speed <= 0 || progress.total <= progress.done) return null;
    return (progress.total - progress.done) / progress.speed;
  }, [progress]);

  const cancel = async () => {
    setCancelling(true);
    try {
      await launcherApi.taskCancel(taskId, true);
    } catch (e) {
      setError(normalizeError(e).toInfo());
      setCancelling(false);
    }
  };

  const phaseLabel = progress ? (PHASE_LABEL[progress.phase] || progress.phase) : '准备中';

  return (
    <div className="card launcher-progress">
      <div className="row between wrap" style={{ gap: 10 }}>
        <div>
          <h3 className="card-title">{title}</h3>
          <div className="row wrap" style={{ gap: 8, marginTop: 4 }}>
            <span className="badge">{status === 'running' ? phaseLabel : status === 'done' ? '已完成' : status === 'cancelled' ? '已取消' : '失败'}</span>
            <span className="badge">下载源：{sourceName || '官方源'}</span>
          </div>
        </div>
        <div className="row" style={{ gap: 8 }}>
          {status === 'running' && (
            <button className="btn danger small" onClick={cancel} disabled={cancelling}>
              {cancelling ? '取消中…' : '取消下载'}
            </button>
          )}
          {status !== 'running' && (
            <button className="btn small" onClick={onBack}>返回实例列表</button>
          )}
        </div>
      </div>

      <div className="progress launcher-progress-bar">
        <div style={{ width: `${percent.toFixed(1)}%` }} />
      </div>
      <div className="row between wrap launcher-progress-meta">
        <span className="muted">{percent.toFixed(1)}%</span>
        <span className="muted">
          {progress ? `${formatBytes(progress.done)} / ${formatBytes(progress.total)}` : '等待进度…'}
        </span>
        <span className="muted">
          速度：{progress ? `${formatBytes(progress.speed)}/s` : '—'}
        </span>
        <span className="muted">
          剩余时间：{status === 'running' ? (remainingSeconds == null ? '计算中…' : formatDuration(remainingSeconds)) : '—'}
        </span>
      </div>

      {status === 'done' && (
        <div className="hint" style={{ marginTop: 12 }}>
          任务完成：{result ? JSON.stringify(result) : '{}'}
        </div>
      )}
      {status === 'cancelled' && (
        <div className="hint" style={{ marginTop: 12 }}>已取消，本次下载未完成。</div>
      )}
      {error && (
        <div style={{ marginTop: 12 }}>
          <ErrorCard error={error} onDismiss={() => setError(null)} />
        </div>
      )}
    </div>
  );
}
