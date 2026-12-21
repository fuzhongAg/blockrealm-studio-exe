import { useEffect, useRef } from 'react';
import * as THREE from 'three';

export const LARGE_BLUEPRINT_THRESHOLD = 50000;

function isLarge(count: number): boolean {
  return count > LARGE_BLUEPRINT_THRESHOLD;
}

export interface ViewerVoxel {
  x: number;
  y: number;
  z: number;
  block: string;
  commandKind?: 'impulse' | 'chain' | 'repeat';
  /** 红石信号强度 0-15，仅对红石元件生效 */
  signal?: number;
}

export interface VoxelViewerProps {
  voxels: ViewerVoxel[];
  heightHint?: number;
  /** 只显示指定 y 层范围（含） */
  layerRange?: { min: number; max: number } | null;
  /** 红石信号可视化开关 */
  showSignal?: boolean;
  /** 手动性能模式：传 true 强制低精度；不传则按方块数自动判断 */
  performanceMode?: boolean;
}

const BLOCK_COLORS: Record<string, string> = {
  'minecraft:oak_planks': '#b8863f',
  'minecraft:oak_log': '#6b4a2a',
  'minecraft:dark_oak_planks': '#4e3520',
  'minecraft:dark_oak_log': '#3a2a1a',
  'minecraft:dark_oak_stairs': '#3f2c18',
  'minecraft:cherry_planks': '#e8b4b8',
  'minecraft:cherry_log': '#4a2f33',
  'minecraft:cherry_stairs': '#e0a3a8',
  'minecraft:birch_planks': '#d9c48b',
  'minecraft:spruce_log': '#3f2c1c',
  'minecraft:spruce_planks': '#6e4f33',
  'minecraft:spruce_stairs': '#4a3421',
  'minecraft:oak_stairs': '#b07c37',
  'minecraft:stone_bricks': '#8b8f94',
  'minecraft:stone_brick_stairs': '#8b8f94',
  'minecraft:polished_andesite': '#9d9f9f',
  'minecraft:cobblestone': '#777a7c',
  'minecraft:deepslate': '#3f4145',
  'minecraft:cobbled_deepslate': '#484a4e',
  'minecraft:deepslate_bricks': '#424448',
  'minecraft:smooth_stone': '#a0a0a0',
  'minecraft:stone': '#7e8084',
  'minecraft:glass': '#8ec5e8',
  'minecraft:white_wool': '#e9e9e4',
  'minecraft:white_concrete': '#e3e3e0',
  'minecraft:iron_block': '#b9bcc0',
  'minecraft:copper_block': '#c06a3e',
  'minecraft:lantern': '#ffd166',
  'minecraft:torch': '#ffcf4a',
  'minecraft:sea_lantern': '#9be7e0',
  'minecraft:glowstone': '#f0c35a',
  'minecraft:bedrock': '#3b3b3b',
  'minecraft:barrier': '#d946ef',
  'minecraft:impulse_command_block': '#c97b3f',
  'minecraft:chain_command_block': '#4f9d6d',
  'minecraft:repeating_command_block': '#8b5cf6',
  'minecraft:commanded_block': '#b06cf0',
  'minecraft:redstone_wire': '#c62b1f',
  'minecraft:redstone_block': '#c62b1f',
  'minecraft:redstone_torch': '#e0392b',
  'minecraft:redstone_repeater': '#a58b7a',
  'minecraft:redstone_comparator': '#a58b7a',
  'minecraft:piston': '#9a8a74',
  'minecraft:sticky_piston': '#9c8b5a',
  'minecraft:observer': '#6f7478',
  'minecraft:lever': '#8a7a66',
  'minecraft:stone_button': '#8e8e8e',
  'minecraft:dispenser': '#7e8084',
  'minecraft:hopper': '#6e7075',
  'minecraft:furnace': '#8d8f92',
  'minecraft:chest': '#b8863f',
  'minecraft:barrel': '#a37c48',
  'minecraft:crafting_table': '#a07845',
  'minecraft:water': '#3a7bd5',
  'minecraft:lava': '#e06b2a',
  'minecraft:farmland': '#6b4a2a',
  'minecraft:wheat': '#c8b45a',
  'minecraft:carrot': '#e08c2a',
  'minecraft:rail': '#8b8f94',
  'minecraft:soul_sand': '#4a3a2e',
  'minecraft:tnt': '#c0392b',
};

export function colorFor(block: string): string {
  if (BLOCK_COLORS[block]) return BLOCK_COLORS[block];
  if (block.includes('command_block')) return '#b06cf0';
  if (block.includes('glass')) return '#8ec5e8';
  if (block.includes('stairs')) return '#a07a4a';
  if (block.includes('slab')) return '#a08a6a';
  if (block.includes('log')) return '#5a3f26';
  if (block.includes('planks') || block.includes('wool') || block.includes('concrete')) {
    if (block.includes('white')) return '#e3e3e0';
    if (block.includes('cherry')) return '#e8b4b8';
    if (block.includes('spruce')) return '#6e4f33';
    if (block.includes('birch')) return '#d9c48b';
    if (block.includes('dark_oak')) return '#4e3520';
    return '#c49a5c';
  }
  if (block.includes('furnace') || block.includes('smoker')) return '#8d8f92';
  if (block.includes('chest') || block.includes('barrel')) return '#b8863f';
  return '#8c8f93';
}

function signalColor(block: string, strength: number): string {
  const t = Math.max(0, Math.min(15, strength)) / 15;
  if (block.includes('redstone_torch')) return strength > 0 ? '#ff5a3c' : '#5a1e16';
  if (block.includes('repeater') || block.includes('comparator')) {
    return strength > 0 ? `rgb(${200 + Math.round(55 * t)}, ${70 + Math.round(80 * t)}, 50)` : '#5b4a3f';
  }
  const r = 120 + Math.round(135 * t);
  const g = 30 + Math.round(60 * t);
  const b = 24 + Math.round(20 * t);
  return `rgb(${r}, ${g}, ${b})`;
}

export function VoxelViewer({ voxels, heightHint = 280, layerRange = null, showSignal = false, performanceMode }: VoxelViewerProps) {
  const hostRef = useRef<HTMLDivElement>(null);
  const boxGeometryRef = useRef<THREE.BoxGeometry | null>(null);
  if (!boxGeometryRef.current) boxGeometryRef.current = new THREE.BoxGeometry(1, 1, 1);

  // 释放上一轮生成的实例网格与材质（共享几何体在卸载时统一释放）
  const disposeGroup = (g: THREE.Group) => {
    g.traverse((obj) => {
      if (obj instanceof THREE.InstancedMesh) {
        obj.dispose();
        (obj.material as THREE.Material).dispose();
      } else if (obj instanceof THREE.GridHelper) {
        obj.geometry.dispose();
        (obj.material as THREE.Material).dispose();
      }
    });
    g.clear();
  };

  const stateRef = useRef<{ renderer: THREE.WebGLRenderer; scene: THREE.Scene; camera: THREE.PerspectiveCamera; group: THREE.Group } | null>(null);
  const perf = performanceMode === true || (performanceMode === undefined && isLarge(voxels.length));

  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    const renderer = new THREE.WebGLRenderer({ antialias: !perf });
    renderer.setPixelRatio(perf ? 1 : Math.min(window.devicePixelRatio || 1, 2));
    renderer.setSize(host.clientWidth, host.clientHeight);
    renderer.setClearColor(0x0a0e14);
    host.appendChild(renderer.domElement);
    const scene = new THREE.Scene();
    const camera = new THREE.PerspectiveCamera(42, host.clientWidth / host.clientHeight, 0.1, 2000);
    const group = new THREE.Group();
    scene.add(group);
    scene.add(new THREE.AmbientLight(0xffffff, perf ? 1.5 : 1.15));
    const sun = new THREE.DirectionalLight(0xffffff, perf ? 0 : 1.5);
    sun.position.set(40, 80, 30);
    scene.add(sun);
    const fill = new THREE.DirectionalLight(0x88ccff, perf ? 0 : 0.5);
    fill.position.set(-40, 20, -30);
    scene.add(fill);

    let theta = Math.PI / 4;
    let phi = Math.PI / 3.2;
    let radius = 30;
    const target = new THREE.Vector3(0, 0, 0);
    let dragging = false;
    let lastX = 0, lastY = 0;
    const fitDistance = { current: 30 };
    (host as unknown as { __setFitDistance?: (n: number) => void }).__setFitDistance = (n: number) => {
      fitDistance.current = n;
      radius = n;
      updateCamera();
    };

    const updateCamera = () => {
      const x = target.x + radius * Math.sin(phi) * Math.sin(theta);
      const y = target.y + radius * Math.cos(phi);
      const z = target.z + radius * Math.sin(phi) * Math.cos(theta);
      camera.position.set(x, y, z);
      camera.lookAt(target);
      renderer.render(scene, camera);
    };

    const onDown = (e: PointerEvent) => { dragging = true; lastX = e.clientX; lastY = e.clientY; renderer.domElement.setPointerCapture(e.pointerId); };
    const onMove = (e: PointerEvent) => {
      if (!dragging) return;
      theta -= (e.clientX - lastX) * 0.008;
      phi = Math.max(0.15, Math.min(Math.PI - 0.15, phi - (e.clientY - lastY) * 0.008));
      lastX = e.clientX; lastY = e.clientY;
      updateCamera();
    };
    const onUp = () => { dragging = false; };
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      radius = Math.max(6, Math.min(320, radius * (e.deltaY > 0 ? 1.1 : 0.9)));
      updateCamera();
    };
    const onResize = () => {
      const w = host.clientWidth, h = host.clientHeight;
      if (!w || !h) return;
      renderer.setSize(w, h);
      camera.aspect = w / h;
      camera.updateProjectionMatrix();
      updateCamera();
    };

    renderer.domElement.addEventListener('pointerdown', onDown);
    renderer.domElement.addEventListener('pointermove', onMove);
    renderer.domElement.addEventListener('pointerup', onUp);
    renderer.domElement.addEventListener('wheel', onWheel, { passive: false });
    window.addEventListener('resize', onResize);

    stateRef.current = { renderer, scene, camera, group };
    updateCamera();

    return () => {
      renderer.domElement.removeEventListener('pointerdown', onDown);
      renderer.domElement.removeEventListener('pointermove', onMove);
      renderer.domElement.removeEventListener('pointerup', onUp);
      renderer.domElement.removeEventListener('wheel', onWheel);
      window.removeEventListener('resize', onResize);
      renderer.dispose();
      boxGeometryRef.current?.dispose();
      boxGeometryRef.current = null;
      renderer.domElement.remove();
      stateRef.current = null;
    };
  }, [perf]);

  useEffect(() => {
    const state = stateRef.current;
    const host = hostRef.current;
    if (!state || !host) return;
    const { group, camera, renderer, scene } = state;

    disposeGroup(group);
    const visible = layerRange
      ? voxels.filter((v) => v.y >= layerRange.min && v.y <= layerRange.max)
      : voxels;
    if (!visible.length) {
      renderer.render(scene, camera);
      return;
    }

    let minX = Infinity, minY = Infinity, minZ = Infinity, maxX = -Infinity, maxY = -Infinity, maxZ = -Infinity;
    for (const v of visible) {
      minX = Math.min(minX, v.x); maxX = Math.max(maxX, v.x);
      minY = Math.min(minY, v.y); maxY = Math.max(maxY, v.y);
      minZ = Math.min(minZ, v.z); maxZ = Math.max(maxZ, v.z);
    }
    const cx = (minX + maxX) / 2, cy = (minY + maxY) / 2, cz = (minZ + maxZ) / 2;

    // 低精度模式：对超大蓝图上采样，避免每个方块一个实例导致卡顿
    const effective: ViewerVoxel[] = perf && isLarge(visible.length)
      ? visible.filter((_, i) => i % 4 === 0)
      : visible;

    const geometry = boxGeometryRef.current!;
    const groups = new Map<string, { positions: number[]; colors: number[]; transparent: boolean }>();
    for (const v of effective) {
      const isRedstone = showSignal && (v.block.includes('redstone') || v.block.includes('repeater') || v.block.includes('comparator'));
      const colorKey = isRedstone ? `${v.block}:s${Math.round((v.signal ?? 0) / 2)}` : (v.commandKind ? `cmd:${v.commandKind}` : v.block);
      let bucket = groups.get(colorKey);
      if (!bucket) { bucket = { positions: [], colors: [], transparent: false }; groups.set(colorKey, bucket); }
      bucket.positions.push(v.x - cx, v.y - cy, v.z - cz);
      const color = new THREE.Color(
        isRedstone ? signalColor(v.block, v.signal ?? 0)
          : v.commandKind === 'impulse' ? colorFor('minecraft:impulse_command_block')
          : v.commandKind === 'chain' ? colorFor('minecraft:chain_command_block')
          : v.commandKind === 'repeat' ? colorFor('minecraft:repeating_command_block')
          : colorFor(v.block),
      );
      bucket.colors.push(color.r, color.g, color.b);
      if (v.block === 'minecraft:glass' || v.block === 'minecraft:barrier') bucket.transparent = true;
    }

    for (const [key, bucket] of groups) {
      const count = bucket.positions.length / 3;
      const isGlass = key === 'minecraft:glass';
      const isBarrier = key === 'minecraft:barrier';
      const mesh = new THREE.InstancedMesh(
        geometry,
        new THREE.MeshStandardMaterial({
          color: 0xffffff,
          roughness: 0.72,
          metalness: perf ? 0 : 0.05,
          transparent: isGlass || isBarrier,
          opacity: isBarrier ? 0.45 : isGlass ? 0.65 : 1,
          emissive: isRedstoneColor(key) ? 0x330000 : 0x000000,
          emissiveIntensity: perf ? 0 : 0.4,
        }),
        count,
      );
      const matrix = new THREE.Matrix4();
      for (let i = 0; i < count; i++) {
        matrix.makeTranslation(bucket.positions[i * 3], bucket.positions[i * 3 + 1], bucket.positions[i * 3 + 2]);
        mesh.setMatrixAt(i, matrix);
        mesh.setColorAt(i, new THREE.Color(bucket.colors[i * 3], bucket.colors[i * 3 + 1], bucket.colors[i * 3 + 2]));
      }
      mesh.instanceMatrix.needsUpdate = true;
      if (mesh.instanceColor) mesh.instanceColor.needsUpdate = true;
      group.add(mesh);
    }

    const size = Math.max(maxX - minX, maxZ - minZ) + 8;
    const grid = new THREE.GridHelper(size, Math.min(60, Math.max(8, Math.floor(size))), 0x223044, 0x1a2534);
    grid.position.set(0, minY - cy - 0.51, 0);
    group.add(grid);

    const maxDimension = Math.max(maxX - minX, maxY - minY, maxZ - minZ, 8);
    camera.far = Math.max(2000, maxDimension * 12);
    camera.updateProjectionMatrix();
    const setDistance = (host as unknown as { __setFitDistance?: (n: number) => void }).__setFitDistance;
    if (setDistance) setDistance(Math.max(12, maxDimension * 1.9));
  }, [voxels, heightHint, layerRange, showSignal, perf]);

  // 卸载时释放最后一轮生成的网格/材质/网格线，避免 GPU 资源残留
  useEffect(() => () => {
    const g = stateRef.current?.group;
    if (g) {
      g.traverse((obj) => {
        if (obj instanceof THREE.InstancedMesh) {
          obj.dispose();
          (obj.material as THREE.Material).dispose();
        } else if (obj instanceof THREE.GridHelper) {
          obj.geometry.dispose();
          (obj.material as THREE.Material).dispose();
        }
      });
    }
  }, []);

  const visibleCount = layerRange ? voxels.filter((v) => v.y >= layerRange.min && v.y <= layerRange.max).length : voxels.length;

  return (
    <div className="viewer" ref={hostRef}>
      {visibleCount === 0 && (
        <div style={{ position: 'absolute', inset: 0, display: 'grid', placeItems: 'center', color: '#6d7b8e', fontSize: 13 }}>
          还没有方块可预览，先生成或导入一个工程
        </div>
      )}
      {visibleCount > 0 && (
        <div className="viewer-hint">
          {layerRange ? `仅显示 Y ${layerRange.min}-${layerRange.max} · ` : ''}{visibleCount} 方块{perf ? ' · 性能模式' : ''} · 拖拽旋转 · 滚轮缩放
        </div>
      )}
    </div>
  );
}

function isRedstoneColor(key: string): boolean {
  return key.startsWith('minecraft:redstone');
}
