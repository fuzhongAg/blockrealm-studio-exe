export interface CuratedEntry {
  projectId: string;
  provider: 'modrinth';
  type: 'mod' | 'resourcepack' | 'shader';
  titleZh: string;
  descZh: string;
  license: string;
  tag: string;
}

// M12 精选清单：只存 projectId 与中文元数据，不内嵌、不再分发任何第三方 jar。
// 许可证来自 Modrinth 项目接口（2026-12 核对）：Sodium 为 Polyform Shield（仅链接/元数据，不再分发），
// Lithium / Iris / Krypton 为 LGPL-3.0-only，Mod Menu 为 MIT，Fabric API 为 Apache-2.0。
export const CURATED_RESOURCES: CuratedEntry[] = [
  {
    projectId: 'AANobbMI',
    provider: 'modrinth',
    type: 'mod',
    titleZh: '钠 · Sodium',
    descZh: '渲染优化核心，重写区块渲染管线，显著提升帧率与帧时间稳定性。',
    license: 'LicenseRef-Polyform-Shield-1.0.0',
    tag: '性能',
  },
  {
    projectId: 'gvQqBUqZ',
    provider: 'modrinth',
    type: 'mod',
    titleZh: '锂 · Lithium',
    descZh: '游戏逻辑优化，改进区块加载、实体与方块刻，不改玩法。',
    license: 'LGPL-3.0-only',
    tag: '性能',
  },
  {
    projectId: 'fQEb0iXm',
    provider: 'modrinth',
    type: 'mod',
    titleZh: '氪 · Krypton',
    descZh: '网络栈优化，降低多人游戏延迟与带宽占用。',
    license: 'LGPL-3.0-only',
    tag: '性能',
  },
  {
    projectId: 'YL57xq9U',
    provider: 'modrinth',
    type: 'mod',
    titleZh: '虹膜 · Iris Shaders',
    descZh: '光影加载器，兼容主流光影包（通常与 Sodium 搭配使用）。',
    license: 'LGPL-3.0-only',
    tag: '光影',
  },
  {
    projectId: 'mOgUt4GM',
    provider: 'modrinth',
    type: 'mod',
    titleZh: '模组菜单 · Mod Menu',
    descZh: '在游戏内查看与配置已安装模组，自动补齐 Fabric API 等依赖。',
    license: 'MIT',
    tag: '工具',
  },
  {
    projectId: 'P7dR8mSH',
    provider: 'modrinth',
    type: 'mod',
    titleZh: 'Fabric API',
    descZh: '大多数 Fabric 模组的基础前置库。',
    license: 'Apache-2.0',
    tag: '前置',
  },
];
