// 平台检测（M17/M18）：只做环境判定，不改变桌面端任何业务行为。
// 桌面端（Tauri Windows/Linux/macOS）判定为非 Android，所有既有路径保持不变。

export type AppPlatform = 'android' | 'desktop';

/** 是否运行在 Android 外壳（Tauri Android WebView 或 Capacitor Android WebView）。 */
export function isAndroidPlatform(): boolean {
  if (typeof navigator !== 'undefined' && /Android/i.test(navigator.userAgent || '')) return true;
  const cap = (globalThis as { Capacitor?: { getPlatform?: () => string } }).Capacitor;
  try {
    if (cap?.getPlatform?.() === 'android') return true;
  } catch {
    /* ignore */
  }
  return false;
}

export function detectPlatform(): AppPlatform {
  return isAndroidPlatform() ? 'android' : 'desktop';
}

/** 是否运行在 Tauri 运行时（原生 invoke 可用）。Capacitor / 浏览器环境为 false。 */
export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

/** 点「启动游戏」时 Android 端固定提示文案（不做 JVM/OpenGL 启动）。 */
export const ANDROID_LAUNCH_TIP = 'Android 端暂不支持在应用内直接启动游戏，将在下一期实现。';
