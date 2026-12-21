import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from 'react';
import type { AiSettings, UserProfile } from '../types';
import { loadAiSettings, loadProfile, saveAiSettings, saveProfile, DEFAULT_AI_SETTINGS, DEFAULT_PROFILE, useTheme, applyCustomBg, loadCustomBg } from '../lib/storage';
import { isGateUnlocked, isGateLockedOut } from './Gate';

interface Toast {
  id: number;
  text: string;
  kind: 'ok' | 'err' | 'info';
}

export interface FriendlyError {
  title: string;
  message: string;
  suggestion?: string;
}

interface AppContextValue {
  settings: AiSettings;
  updateSettings: (patch: Partial<AiSettings>) => void;
  resetSettings: () => void;
  profile: UserProfile;
  updateProfile: (patch: Partial<UserProfile>) => void;
  resetProfile: () => void;
  toast: (text: string, kind?: Toast['kind']) => void;
  navigate: (view: string) => void;
  view: string;
  unlocked: boolean;
  gateLockedOut: boolean;
  refreshGate: () => void;
  requestUnlock: () => void;
  gateOpen: boolean;
  setGateOpen: (open: boolean) => void;
  requireUnlock: (action?: () => void) => boolean;
  showError: (err: FriendlyError) => void;
  clearError: () => void;
  lastError: FriendlyError | null;
}

const Ctx = createContext<AppContextValue | null>(null);

export function AppProvider({ children, navigate, view }: { children: ReactNode; navigate: (v: string) => void; view: string }) {
  const [settings, setSettings] = useState<AiSettings>(() => loadAiSettings());
  const [profile, setProfile] = useState<UserProfile>(() => loadProfile());
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [unlocked, setUnlocked] = useState<boolean>(() => isGateUnlocked());
  const [gateLockedOut, setGateLockedOut] = useState<boolean>(() => isGateLockedOut());
  const [gateOpen, setGateOpen] = useState(false);
  const [lastError, setLastError] = useState<FriendlyError | null>(null);
  useTheme(settings.theme, settings.accent ?? 'green');
  useEffect(() => {
    applyCustomBg(loadCustomBg());
    // 首次尝试加载用户之前导入的模组定义表（失败不影响主流程）
    try {
      const saved = JSON.parse(localStorage.getItem('br_custom_mods_v1') || '[]') as { name: string; text: string }[];
      if (Array.isArray(saved) && saved.length) {
        import('../lib/mod-blocks').then(({ importModBlocksFromJson }) => {
          for (const item of saved) if (item?.text) importModBlocksFromJson(item.text);
        }).catch(() => undefined);
      }
    } catch { /* ignore */ }
  }, []);

  const refreshGate = useCallback(() => {
    setUnlocked(isGateUnlocked());
    setGateLockedOut(isGateLockedOut());
  }, []);

  const requireUnlock = useCallback((action?: () => void): boolean => {
    if (isGateUnlocked() && !isGateLockedOut()) {
      if (action) action();
      return true;
    }
    setUnlocked(false);
    setGateLockedOut(isGateLockedOut());
    setGateOpen(true);
    return false;
  }, []);

  const value = useMemo<AppContextValue>(() => ({
    settings,
    view,
    navigate,
    profile,
    unlocked,
    gateLockedOut,
    refreshGate,
    gateOpen,
    setGateOpen,
    lastError,
    showError(err) { setLastError(err); },
    clearError() { setLastError(null); },
    requestUnlock() { setGateOpen(true); },
    requireUnlock,
    updateSettings(patch) {
      setSettings((prev) => {
        const next = { ...prev, ...patch };
        saveAiSettings(next);
        return next;
      });
    },
    resetSettings() {
      saveAiSettings(DEFAULT_AI_SETTINGS);
      setSettings({ ...DEFAULT_AI_SETTINGS });
    },
    updateProfile(patch) {
      setProfile((prev) => {
        const next = { ...prev, ...patch };
        saveProfile(next);
        return next;
      });
    },
    resetProfile() {
      saveProfile(DEFAULT_PROFILE);
      setProfile({ ...DEFAULT_PROFILE });
    },
    toast(text, kind = 'info') {
      const id = Date.now() + Math.random();
      setToasts((prev) => [...prev.slice(-3), { id, text, kind }]);
      setTimeout(() => setToasts((prev) => prev.filter((t) => t.id !== id)), 3200);
    },
  }), [settings, profile, view, navigate, unlocked, gateLockedOut, gateOpen, lastError, refreshGate, requireUnlock]);

  return (
    <Ctx.Provider value={value}>
      {children}
      <div className="toast-wrap">
        {toasts.map((t) => (
          <div key={t.id} className={`toast ${t.kind}`}>{t.text}</div>
        ))}
      </div>
    </Ctx.Provider>
  );
}

export function useApp(): AppContextValue {
  const ctx = useContext(Ctx);
  if (!ctx) throw new Error('useApp must be used inside AppProvider');
  return ctx;
}
