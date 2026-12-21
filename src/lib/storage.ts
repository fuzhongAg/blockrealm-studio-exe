import { useEffect, useState } from 'react';
import type { AiSettings, ThemeMode, UserProfile } from '../types';

const AI_KEY = 'br_ai_settings_v1';
const PROFILE_KEY = 'br_profile_v1';

export const DEFAULT_AI_SETTINGS: AiSettings = {
  mode: 'fast',
  targetLang: 'zh-CN',
  baseUrl: '',
  apiKey: '',
  model: '',
  extraProviders: [],
  mcVersion: '1.21.1',
  mcDir: '',
  javaPath: '',
  outputDir: '',
  theme: 'dark',
  accent: 'green',
  compact: false,
  notifyUpdates: true,
};

export const DEFAULT_PROFILE: UserProfile = {
  name: '方界创作者',
  bio: '把想法搭成方块。',
  avatar: '',
  joinedAt: Date.now(),
};

function readJson<T>(key: string, fallback: T): T {
  try {
    const raw = localStorage.getItem(key);
    if (!raw) return fallback;
    return { ...fallback, ...(JSON.parse(raw) as Partial<T>) };
  } catch {
    return fallback;
  }
}

export function loadAiSettings(): AiSettings {
  return readJson<AiSettings>(AI_KEY, DEFAULT_AI_SETTINGS);
}

export function saveAiSettings(settings: AiSettings): void {
  localStorage.setItem(AI_KEY, JSON.stringify(settings));
}

export function loadProfile(): UserProfile {
  return readJson<UserProfile>(PROFILE_KEY, DEFAULT_PROFILE);
}

export function saveProfile(profile: UserProfile): void {
  localStorage.setItem(PROFILE_KEY, JSON.stringify(profile));
}

export function useSettings() {
  const [settings, setSettings] = useState<AiSettings>(() => loadAiSettings());
  const update = (patch: Partial<AiSettings>) => {
    setSettings((prev) => {
      const next = { ...prev, ...patch };
      saveAiSettings(next);
      return next;
    });
  };
  const reset = () => {
    saveAiSettings(DEFAULT_AI_SETTINGS);
    setSettings({ ...DEFAULT_AI_SETTINGS });
  };
  return { settings, update, reset };
}

export function useProfile() {
  const [profile, setProfile] = useState<UserProfile>(() => loadProfile());
  const update = (patch: Partial<UserProfile>) => {
    setProfile((prev) => {
      const next = { ...prev, ...patch };
      saveProfile(next);
      return next;
    });
  };
  const reset = () => {
    saveProfile(DEFAULT_PROFILE);
    setProfile({ ...DEFAULT_PROFILE });
  };
  return { profile, update, reset };
}

export function applyTheme(theme: ThemeMode, accent: import('../types').AccentTheme = 'green'): void {
  const root = document.documentElement;
  const prefersDark = window.matchMedia?.('(prefers-color-scheme: dark)').matches ?? true;
  const dark = theme === 'dark' || (theme === 'system' && prefersDark);
  root.dataset.theme = dark ? 'dark' : 'light';
  root.dataset.accent = accent || 'green';
}

export function useTheme(theme: ThemeMode, accent: import('../types').AccentTheme = 'green'): void {
  useEffect(() => {
    applyTheme(theme, accent);
    const mq = window.matchMedia?.('(prefers-color-scheme: dark)');
    if (!mq || theme !== 'system') return;
    const handler = () => applyTheme('system', accent);
    mq.addEventListener('change', handler);
    return () => mq.removeEventListener('change', handler);
  }, [theme, accent]);
}

const BG_KEY = 'br_theme_bg_v2';

export function loadCustomBg(): string {
  try { return localStorage.getItem(BG_KEY) || ''; } catch { return ''; }
}

export function applyCustomBg(dataUrl: string): void {
  const root = document.documentElement;
  if (dataUrl) {
    root.style.setProperty('--custom-bg', `url(${JSON.stringify(dataUrl)})`);
    root.dataset.customBg = 'on';
  } else {
    root.style.removeProperty('--custom-bg');
    root.dataset.customBg = 'off';
  }
}

export function saveCustomBg(dataUrl: string): void {
  try {
    if (dataUrl) localStorage.setItem(BG_KEY, dataUrl);
    else localStorage.removeItem(BG_KEY);
  } catch { /* 图片过大时忽略，由调用方提示 */ }
  applyCustomBg(dataUrl);
}
