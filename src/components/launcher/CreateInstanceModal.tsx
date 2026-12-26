// 新建实例弹窗：名称、类型（client/server）、存储模式（shared/isolated）、目录（fs/pick_dir 系统选择器）、加载器。
// 目录用途与存储模式按契约对应：shared → game_root，isolated → instance_dir（后端仍会校验）。
// 目录只能由用户在系统选择器里实际点选，不接受前端手填路径（1.3.0 (a)）。
import { useState } from 'react';
import { Modal, Segmented } from '../Common';
import {
  launcherApi,
  LOADER_LABEL,
  normalizeError,
  type ErrorInfo,
  type PickDirOut,
} from '../../lib/launcher-api';
import { ErrorCard } from './ErrorCard';

const LOADER_OPTIONS = ['vanilla', 'fabric', 'forge', 'neoforge', 'quilt', 'paper', 'spigot'];

export function CreateInstanceModal({
  onClose,
  onCreated,
}: {
  onClose: () => void;
  onCreated: (instanceId: string) => void;
}) {
  const [name, setName] = useState('');
  const [instanceType, setInstanceType] = useState<'client' | 'server'>('client');
  const [storageMode, setStorageMode] = useState<'shared' | 'isolated'>('shared');
  const [loaderType, setLoaderType] = useState('vanilla');
  const [picked, setPicked] = useState<PickDirOut | null>(null);
  const [error, setError] = useState<ErrorInfo | null>(null);
  const [busy, setBusy] = useState(false);
  const [picking, setPicking] = useState(false);

  const changeType = (v: 'client' | 'server') => {
    setInstanceType(v);
    if (v === 'server') {
      setStorageMode('isolated');
      setPicked(null);
    }
  };
  const changeStorage = (v: 'shared' | 'isolated') => {
    if (instanceType === 'server' && v === 'shared') return;
    setStorageMode(v);
    setPicked(null);
  };

  const pickDirectory = async () => {
    setError(null);
    setPicking(true);
    try {
      const purpose = storageMode === 'shared' ? 'game_root' : 'instance_dir';
      const out = await launcherApi.pickDir('选择游戏目录', purpose, 'readwrite');
      setPicked(out);
    } catch (e) {
      setPicked(null);
      setError(normalizeError(e).toInfo());
    } finally {
      setPicking(false);
    }
  };

  const submit = async () => {
    setError(null);
    if (!name.trim()) {
      setError({ code: 'INVALID_ARGUMENT', message: '实例名不能为空' });
      return;
    }
    if (!picked) {
      setError({ code: 'DIR_NOT_AUTHORIZED', message: '请先确认授权目录（点击“确认目录”）' });
      return;
    }
    setBusy(true);
    try {
      const { instanceId } = await launcherApi.instanceCreate({
        instanceType,
        name: name.trim(),
        dirId: picked.dirId,
        storageMode,
        loaderType,
        loaderVersion: '',
      });
      onCreated(instanceId);
    } catch (e) {
      setError(normalizeError(e).toInfo());
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      title="新建实例"
      onClose={onClose}
      footer={
        <>
          <button className="btn ghost" onClick={onClose}>取消</button>
          <button className="btn primary" disabled={busy} onClick={() => void submit()}>
            {busy ? '正在创建…' : '创建实例'}
          </button>
        </>
      }
    >
      <div className="field">
        <label>实例名</label>
        <input className="input" value={name} onChange={(e) => setName(e.target.value)} placeholder="例如：生存 1.20.1" />
      </div>

      <div className="field">
        <label>实例类型</label>
        <Segmented
          value={instanceType}
          options={[
            { value: 'client', label: '客户端' },
            { value: 'server', label: '服务端' },
          ]}
          onChange={changeType}
        />
      </div>

      <div className="field">
        <label>存储模式</label>
        <Segmented
          value={storageMode}
          options={[
            { value: 'shared', label: '共享目录（.minecraft 多版本共存）' },
            { value: 'isolated', label: '独立目录' },
          ]}
          onChange={changeStorage}
        />
        {instanceType === 'server' && (
          <div className="hint">服务端实例只支持独立目录（server.properties、world/、plugins/ 均为单实例私有内容）。</div>
        )}
      </div>

      <div className="field">
        <label>游戏目录</label>
        <div className="row" style={{ gap: 8 }}>
          <button className="btn small" disabled={picking} onClick={() => void pickDirectory()}>
            {picking ? '正在打开选择器…' : '选择目录…'}
          </button>
          <span className="hint">将弹出系统目录选择器，由你实际点选后授权（不接收手填路径）</span>
        </div>
        {picked && (
          <div className="hint">
            已授权：{picked.pathMasked}（用途 {storageMode === 'shared' ? 'game_root' : 'instance_dir'} · 可读写）
          </div>
        )}
      </div>

      <div className="field">
        <label>加载器</label>
        <select className="select" value={loaderType} onChange={(e) => setLoaderType(e.target.value)}>
          {LOADER_OPTIONS.map((lt) => (
            <option key={lt} value={lt}>{LOADER_LABEL[lt] || lt}</option>
          ))}
        </select>
        <div className="hint">版本安装完成后可在实例页继续安装指定游戏版本。</div>
      </div>

      {error && <ErrorCard error={error} onDismiss={() => setError(null)} />}
    </Modal>
  );
}
