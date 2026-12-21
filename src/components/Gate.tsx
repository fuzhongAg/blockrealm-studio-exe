import { useState } from 'react';
import { LockKeyhole, AlertTriangle, Eye, EyeOff, ShieldCheck } from 'lucide-react';

export const GATE_PASS = '世界和平';
export const GATE_ATTEMPTS_KEY = 'br_gate_attempts';
export const GATE_UNLOCKED_KEY = 'br_gate_unlocked_v1';
export const GATE_LOCKED_KEY = 'br_gate_locked_v1';
export const GATE_MAX_ATTEMPTS = 3;

export function readGateAttempts(): number {
  try { return Number(localStorage.getItem(GATE_ATTEMPTS_KEY) || '0') || 0; } catch { return 0; }
}

export function isGateLockedOut(): boolean {
  try { return localStorage.getItem(GATE_LOCKED_KEY) === '1'; } catch { return false; }
}

export function isGateUnlocked(): boolean {
  try {
    if (isGateLockedOut()) return false;
    return localStorage.getItem(GATE_UNLOCKED_KEY) === '1';
  } catch {
    return false;
  }
}

export function markGateUnlocked(): void {
  try {
    localStorage.setItem(GATE_UNLOCKED_KEY, '1');
    localStorage.removeItem(GATE_LOCKED_KEY);
    localStorage.setItem(GATE_ATTEMPTS_KEY, '0');
  } catch { /* ignore */ }
}

export function markGateLockedOut(): void {
  try { localStorage.setItem(GATE_LOCKED_KEY, '1'); } catch { /* ignore */ }
}

/** 仅清除本应用的解锁标记与尝试计数（用于手动“解除锁定”时不碰数据） */
export function clearGateLockoutOnly(): void {
  try {
    localStorage.removeItem(GATE_LOCKED_KEY);
    localStorage.removeItem(GATE_ATTEMPTS_KEY);
  } catch { /* ignore */ }
}

export async function wipeAllLocalData(): Promise<void> {
  // 仅本应用保存在浏览器里的数据；不会也不能卸载程序或删除磁盘文件
  try { localStorage.clear(); } catch { /* ignore */ }
  try {
    if (indexedDB.databases) {
      const dbs = await indexedDB.databases();
      for (const d of dbs) {
        if (d.name) indexedDB.deleteDatabase(d.name);
      }
    } else {
      indexedDB.deleteDatabase('blockrealm-studio');
    }
  } catch { /* ignore */ }
  try {
    if ('caches' in window) {
      const keys = await caches.keys();
      for (const k of keys) await caches.delete(k);
    }
  } catch { /* ignore */ }
}

/** 和平鸽装饰（SVG） */
export function DoveDecoration({ size = 86 }: { size?: number }) {
  return (
    <svg width={size} height={size * 0.72} viewBox="0 0 160 116" fill="none" aria-hidden="true">
      <defs>
        <linearGradient id="doveBody" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0" stopColor="var(--accent)" stopOpacity="0.95" />
          <stop offset="1" stopColor="var(--accent-2)" stopOpacity="0.7" />
        </linearGradient>
      </defs>
      <circle cx="128" cy="22" r="10" fill="var(--warning)" opacity="0.75" />
      <path d="M22 78c14-4 22-14 27-27 8 10 15 22 27 29 10 6 22 9 36 8-9-16-21-27-35-34 9-1 20-1 30 3-6 10-15 19-25 25 12 5 26 6 39 3-10-13-19-22-27-28 13-3 26-3 38 1-7 8-17 15-27 20 14 0 27-5 36-13 1 13-8 26-24 34-19 9-45 10-65 4-9-3-16-8-20-16 6 2 12 3 18 2-4-3-8-7-11-11z" fill="url(#doveBody)" />
      <path d="M66 62c-12 2-25 10-34 24 15-4 29-12 40-22z" fill="var(--accent)" opacity="0.55" />
      <circle cx="116" cy="60" r="2.2" fill="#052e20" />
      <path d="M120 62l10-3-8 7z" fill="var(--warning)" />
    </svg>
  );
}

export interface GateState {
  unlocked: boolean;
  lockedOut: boolean;
  attempts: number;
}

export function GateModal({
  onClose,
  onUnlocked,
  onLockedOut,
}: {
  onClose: () => void;
  onUnlocked: () => void;
  onLockedOut: () => void;
}) {
  const [value, setValue] = useState('');
  const [show, setShow] = useState(false);
  const [error, setError] = useState('');
  const [attempts, setAttempts] = useState(() => readGateAttempts());
  const [lockedOut, setLockedOut] = useState(() => isGateLockedOut());
  const [confirmWipe, setConfirmWipe] = useState(false);
  const [confirmStep, setConfirmStep] = useState<0 | 1 | 2>(0);

  function submit() {
    if (lockedOut) return;
    if (value.trim() === GATE_PASS) {
      markGateUnlocked();
      onUnlocked();
      return;
    }
    const next = attempts + 1;
    setAttempts(next);
    try { localStorage.setItem(GATE_ATTEMPTS_KEY, String(next)); } catch { /* ignore */ }
    setValue('');
    if (next >= GATE_MAX_ATTEMPTS) {
      setLockedOut(true);
      markGateLockedOut();
      setError('连续输错 3 次，全部功能已锁定。');
      onLockedOut();
    } else {
      setError(`密钥不正确，还剩 ${GATE_MAX_ATTEMPTS - next} 次机会`);
    }
  }

  return (
    <div className="modal-mask" style={{ zIndex: 100 }} onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }}>
      <div className="modal" style={{ maxWidth: 430 }} role="dialog" aria-modal="true">
        <div className="row between" style={{ alignItems: 'flex-start', marginBottom: 6 }}>
          <div style={{ width: 86, display: 'flex', justifyContent: 'center' }}><DoveDecoration /></div>
          <button className="btn ghost small" onClick={onClose}>关闭</button>
        </div>
        <div className="row" style={{ gap: 8, marginBottom: 10 }}>
          <div className="brand-mark"><LockKeyhole size={18} /></div>
          <div>
            <div style={{ fontSize: 18, fontWeight: 750 }}>解锁创作功能</div>
            <div className="hint">输入四个字密钥后解锁生成、导出、编辑与导入</div>
          </div>
        </div>

        {lockedOut ? (
          <>
            <div className="row" style={{ gap: 8, color: 'var(--danger)', fontSize: 12.5 }}>
              <AlertTriangle size={16} />
              <span>已连续输错 {GATE_MAX_ATTEMPTS} 次，功能已锁定。</span>
            </div>
            <p className="card-desc mt-8">
              数据不会自动删除。你可以手动选择“清空本地数据”，需要二次确认后才会清除本应用保存的工程、设置与解锁标记。
            </p>
            {!confirmWipe && (
              <div className="row wrap mt-8">
                <button className="btn danger" onClick={() => setConfirmWipe(true)}>清空本地数据…</button>
                <button className="btn ghost" onClick={() => { clearGateLockoutOnly(); setLockedOut(false); setAttempts(0); setError(''); onClose(); }}>我暂不清空</button>
              </div>
            )}
            {confirmWipe && (
              <div className="card" style={{ padding: 12, marginTop: 8 }}>
                {confirmStep === 0 && (
                  <>
                    <div style={{ fontWeight: 650, fontSize: 13 }}>第二次确认</div>
                    <p className="card-desc" style={{ marginBottom: 8 }}>将清除本地工程、设置、头像、解锁标记和快照，操作不可恢复。请确认已经导出备份。</p>
                    <div className="row wrap">
                      <button className="btn danger" onClick={() => setConfirmStep(1)}>我已备份，继续</button>
                      <button className="btn ghost" onClick={() => { setConfirmWipe(false); setConfirmStep(0); }}>取消</button>
                    </div>
                  </>
                )}
                {confirmStep === 1 && (
                  <>
                    <div style={{ fontWeight: 650, fontSize: 13 }}>最终确认</div>
                    <p className="card-desc" style={{ marginBottom: 8 }}>点击下方按钮后将立即清空本应用全部本地数据。</p>
                    <div className="row wrap">
                      <button className="btn danger" onClick={async () => {
                        await wipeAllLocalData();
                        setConfirmStep(0);
                        setConfirmWipe(false);
                        setLockedOut(false);
                        setAttempts(0);
                        setError('本地数据已清空，请关闭页面或重新加载。');
                      }}>确认清空</button>
                      <button className="btn ghost" onClick={() => { setConfirmStep(0); setConfirmWipe(false); }}>取消</button>
                    </div>
                  </>
                )}
              </div>
            )}
          </>
        ) : (
          <>
            <div className="field mt-8">
              <label>密钥（四个字）</label>
              <div className="row" style={{ gap: 6 }}>
                <input
                  className="input"
                  autoFocus
                  type={show ? 'text' : 'password'}
                  value={value}
                  placeholder="请输入密钥"
                  maxLength={16}
                  onChange={(e) => setValue(e.target.value)}
                  onKeyDown={(e) => { if (e.key === 'Enter') submit(); }}
                />
                <button className="btn small ghost" onClick={() => setShow((s) => !s)} aria-label="显示或隐藏密钥">{show ? <EyeOff size={14} /> : <Eye size={14} />}</button>
              </div>
              <span className="hint">剩余机会：{Math.max(0, GATE_MAX_ATTEMPTS - attempts)} 次</span>
            </div>
            {error && <div className="hint" style={{ color: 'var(--danger)', marginBottom: 10 }}>{error}</div>}
            <button className="btn primary" style={{ width: '100%' }} onClick={submit}>解锁</button>
            <div className="row" style={{ gap: 6, marginTop: 10, color: 'var(--text-faint)', fontSize: 12 }}>
              <ShieldCheck size={13} />
              <span>密钥只保存在本机浏览器，清除缓存后需要重新输入。</span>
            </div>
          </>
        )}
      </div>
    </div>
  );
}
