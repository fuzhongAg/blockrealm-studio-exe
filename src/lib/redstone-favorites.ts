// 红石模板收藏（localStorage，收藏置顶）
export const FAVORITES_KEY = 'br_redstone_favorites_v1';

export function loadFavorites(): string[] {
  try {
    const raw = localStorage.getItem(FAVORITES_KEY);
    const arr = raw ? JSON.parse(raw) : [];
    return Array.isArray(arr) ? arr.filter((x): x is string => typeof x === 'string') : [];
  } catch {
    return [];
  }
}

export function saveFavorites(ids: string[]): void {
  try { localStorage.setItem(FAVORITES_KEY, JSON.stringify([...new Set(ids)])); } catch { /* ignore */ }
}

export function toggleFavorite(id: string): string[] {
  const current = loadFavorites();
  const next = current.includes(id) ? current.filter((x) => x !== id) : [...current, id];
  saveFavorites(next);
  return next;
}

/** 收藏项置顶，其余保持原顺序 */
export function sortTemplatesByFavorites<T extends { id: string }>(templates: T[], favorites: string[]): T[] {
  const set = new Set(favorites);
  const starred = templates.filter((t) => set.has(t.id));
  const rest = templates.filter((t) => !set.has(t.id));
  return [...starred, ...rest];
}
