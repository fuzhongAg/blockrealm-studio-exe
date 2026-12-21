// 投影 / 结构解码 Web Worker：把同步 NBT 解析从 UI 线程移开，避免大蓝图卡死页面。
import { decodeLitematic, litematicToVoxels, type LitematicData } from '../lib/litematic';
import { decodeMcStructure, decodeMcStructureToVoxels } from '../lib/mcstructure';

export interface DecodeRequest {
  id: number;
  kind: 'litematic' | 'mcstructure';
  name: string;
  bytes: Uint8Array;
}

import type { ViewerVoxel } from '../components/VoxelViewer';

export type DecodeResponse =
  | {
    id: number;
    ok: true;
    kind: 'litematic';
    data: LitematicData;
    voxels: ViewerVoxel[];
  }
  | {
    id: number;
    ok: true;
    kind: 'mcstructure';
    blocks: { x: number; y: number; z: number; block: string }[];
    sizeX: number;
    sizeY: number;
    sizeZ: number;
  }
  | { id: number; ok: false; error: string };

const ctx = self as unknown as {
  onmessage: ((e: MessageEvent<DecodeRequest>) => void) | null;
  postMessage: (msg: DecodeResponse) => void;
};

ctx.onmessage = (e) => {
  const req = e.data;
  try {
    if (req.kind === 'litematic') {
      const data = decodeLitematic(req.bytes);
      const voxels: ViewerVoxel[] = litematicToVoxels(data).map((v, i) => ({
        ...v, id: `v${i}`,
      }));
      ctx.postMessage({ id: req.id, ok: true, kind: 'litematic', data, voxels });
    } else {
      const mc = decodeMcStructure(req.bytes);
      const { blocks, sizeX, sizeY, sizeZ } = decodeMcStructureToVoxels(mc);
      ctx.postMessage({ id: req.id, ok: true, kind: 'mcstructure', blocks, sizeX, sizeY, sizeZ });
    }
  } catch (err) {
    ctx.postMessage({ id: req.id, ok: false, error: err instanceof Error ? err.message : '未知错误' });
  }
};
