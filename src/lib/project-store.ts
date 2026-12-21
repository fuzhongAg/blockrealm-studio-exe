// 浏览器端 IndexedDB 项目库：真实保存投影、指令、汉化、模组工程，不依赖后端。

import type { ProjectSummary } from '../types';

export interface StoredProject extends ProjectSummary {
  payload: unknown;
  files?: { name: string; base64: string }[];
}

export const DB_NAME = 'blockrealm-studio';
// 数据库版本：与 snapshot-store 共享，新增对象仓库时统一递增并各自补建
export const DB_VERSION = 2;
const STORE = 'projects';

function openDb(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const req = indexedDB.open(DB_NAME, DB_VERSION);
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains(STORE)) {
        db.createObjectStore(STORE, { keyPath: 'id' });
      }
      if (!db.objectStoreNames.contains('snapshots')) {
        db.createObjectStore('snapshots', { keyPath: 'id' });
      }
    };
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
}

function tx<T>(mode: IDBTransactionMode, run: (store: IDBObjectStore) => IDBRequest<T>): Promise<T> {
  return openDb().then((db) => new Promise<T>((resolve, reject) => {
    const transaction = db.transaction(STORE, mode);
    const request = run(transaction.objectStore(STORE));
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
    transaction.oncomplete = () => db.close();
  }));
}

export async function listProjects(): Promise<ProjectSummary[]> {
  const all = await tx<StoredProject[]>('readonly', (store) => store.getAll());
  return all
    .map((p) => ({ ...p, payload: undefined, files: undefined }))
    .sort((a, b) => b.updatedAt - a.updatedAt);
}

export async function getProject(id: string): Promise<StoredProject | undefined> {
  return tx<StoredProject | undefined>('readonly', (store) => store.get(id));
}

export async function saveProject(project: StoredProject): Promise<void> {
  await tx('readwrite', (store) => store.put(project));
}

export async function deleteProject(id: string): Promise<void> {
  await tx('readwrite', (store) => store.delete(id));
}

export async function clearProjects(): Promise<void> {
  await tx('readwrite', (store) => store.clear());
}

export function newId(prefix: string): string {
  return `${prefix}_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 8)}`;
}

export async function estimateStorage(): Promise<{ usage: number; quota: number }> {
  if (navigator.storage?.estimate) {
    const est = await navigator.storage.estimate();
    return { usage: est.usage || 0, quota: est.quota || 0 };
  }
  return { usage: 0, quota: 0 };
}

export async function clearCacheStore(): Promise<void> {
  // 清空翻译缓存的键空间
  const keys = Object.keys(localStorage).filter((k) => k.startsWith('br_translate_cache:'));
  for (const k of keys) localStorage.removeItem(k);
}
