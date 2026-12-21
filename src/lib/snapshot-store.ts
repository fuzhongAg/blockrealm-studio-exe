// 工程快照（IndexedDB，最多 8 份）与容量接近上限时的友好提示。
import { newId, DB_NAME, DB_VERSION } from './project-store';

export const MAX_SNAPSHOTS = 8;
const STORE = 'snapshots';

export interface ProjectSnapshot {
  id: string;
  projectId: string;
  name: string;
  createdAt: number;
  blockCount: number;
  payload: unknown;
  note?: string;
}

function openDb(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const req = indexedDB.open(DB_NAME, DB_VERSION);
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains('projects')) db.createObjectStore('projects', { keyPath: 'id' });
      if (!db.objectStoreNames.contains(STORE)) db.createObjectStore(STORE, { keyPath: 'id' });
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

export async function listSnapshots(projectId?: string): Promise<ProjectSnapshot[]> {
  const all = await tx<ProjectSnapshot[]>('readonly', (s) => s.getAll());
  return all
    .filter((s) => !projectId || s.projectId === projectId)
    .sort((a, b) => b.createdAt - a.createdAt);
}

export async function saveSnapshot(snapshot: Omit<ProjectSnapshot, 'id'> & { id?: string }): Promise<ProjectSnapshot> {
  const all = await listSnapshots(snapshot.projectId);
  // 最多 8 份：若已满，先删除最旧的一份
  if (all.length >= MAX_SNAPSHOTS) {
    const oldest = all[all.length - 1];
    await deleteSnapshot(oldest.id);
  }
  const item: ProjectSnapshot = { ...snapshot, id: snapshot.id || newId('snap') };
  await tx('readwrite', (s) => s.put(item));
  return item;
}

export async function deleteSnapshot(id: string): Promise<void> {
  await tx('readwrite', (s) => s.delete(id));
}

export async function clearSnapshots(): Promise<void> {
  await tx('readwrite', (s) => s.clear());
}

/** 检测存储是否接近容量上限（默认 85% 提示） */
export async function checkStoragePressure(threshold = 0.85): Promise<{ nearFull: boolean; usage: number; quota: number; ratio: number }> {
  try {
    if (!navigator.storage?.estimate) return { nearFull: false, usage: 0, quota: 0, ratio: 0 };
    const est = await navigator.storage.estimate();
    const usage = est.usage || 0;
    const quota = est.quota || 0;
    const ratio = quota > 0 ? usage / quota : 0;
    return { nearFull: ratio >= threshold, usage, quota, ratio };
  } catch {
    return { nearFull: false, usage: 0, quota: 0, ratio: 0 };
  }
}
