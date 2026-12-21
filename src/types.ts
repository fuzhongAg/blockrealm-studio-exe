export type AppView = 'home' | 'projection' | 'commands' | 'templates' | 'apps' | 'settings';

export type ThemeMode = 'system' | 'dark' | 'light';

export type AccentTheme = 'green' | 'blue' | 'violet' | 'rose' | 'amber' | 'cyan';

export type AiMode = 'fast' | 'balanced';

export interface AiSettings {
  mode: AiMode;
  targetLang: 'zh-CN' | 'zh-TW';
  baseUrl: string;
  apiKey: string;
  model: string;
  extraProviders: ProviderConfig[];
  mcVersion: string;
  mcDir: string;
  javaPath: string;
  outputDir: string;
  theme: ThemeMode;
  accent: AccentTheme;
  compact: boolean;
  notifyUpdates: boolean;
}

export interface ProviderConfig {
  id: string;
  label: string;
  baseUrl: string;
  model: string;
  apiKey: string;
}

export interface UserProfile {
  name: string;
  bio: string;
  avatar: string;
  joinedAt: number;
}

export interface Voxel {
  id: string;
  x: number;
  y: number;
  z: number;
  block: string;
  properties?: Record<string, string>;
}

export type CommandKind = 'impulse' | 'chain' | 'repeat';
export type CommandFacing = 'east' | 'west' | 'north' | 'south' | 'up' | 'down';

export interface CommandVoxel extends Voxel {
  command: string;
  commandKind: CommandKind;
  conditional: boolean;
  auto: boolean;
  facing: CommandFacing;
}

export interface BuildingSpec {
  prompt: string;
  name: string;
  width: number;
  depth: number;
  height: number;
  floors: number;
  style: 'modern' | 'chinese' | 'medieval' | 'survival';
  palette: 'oak' | 'stone' | 'cherry';
  version: string;
  includeInterior: boolean;
}

export interface CommandSpec {
  prompt: string;
  name: string;
  width: number;
  height: number;
  depth: number;
  reasoning: 'minimal' | 'low' | 'medium' | 'high';
  protection: 'none' | 'bedrock' | 'barrier';
  direction: 'horizontal' | 'vertical';
  version: string;
}

export interface ProjectSummary {
  id: string;
  name: string;
  kind: 'projection' | 'command' | 'localization' | 'mod';
  description: string;
  updatedAt: number;
  blockCount: number;
  version: string;
  sizeBytes: number;
  thumbnail?: string;
}

export interface StorageBreakdown {
  projects: number;
  cache: number;
  downloads: number;
  logs: number;
  total: number;
  free: number;
  capacity: number;
}

export interface LocalizedEntry {
  key: string;
  source: string;
  target: string;
  engine: string;
  cached?: boolean;
  failed?: boolean;
}

export interface LocalizationResult {
  file: string;
  entries: LocalizedEntry[];
  targetFile: string;
  total: number;
  translated: number;
  failed: number;
}

export interface AiProbeResult {
  id: string;
  label: string;
  ok: boolean;
  latencyMs: number;
  engine: string;
  error?: string;
  preview?: string;
}
