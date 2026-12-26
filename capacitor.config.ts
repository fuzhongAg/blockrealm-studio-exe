/**
 * Capacitor 安卓端配置（方界 · MC Studio）。
 *
 * webDir 必须与 Vite 的实际构建输出目录一致：
 * - vite.config.ts 未覆盖 build.outDir，Vite 默认输出到项目根目录下的 dist/
 * - package.json 的 build 脚本为 `tsc --noEmit && vite build`，产物同样落在 dist/
 * 因此这里写 'dist'，与 Tauri 的 frontendDist: "../dist" 指向同一份产物。
 *
 * 首次初始化（仅需执行一次，生成的 android/ 目录需要提交到 Git）：
 *   npm run build
 *   npx cap add android
 *
 * 之后每次前端改动只需同步（CI 流水线也使用此命令，不重复 cap add）：
 *   npm run cap:sync
 */
import type { CapacitorConfig } from '@capacitor/cli';

const config: CapacitorConfig = {
  appId: 'com.blockrealm.studio',
  appName: '方界 MC Studio',
  webDir: 'dist',
  // 复用现有前端代码：页面以 hash 路由 (#/home) 切换，无需服务端 rewrite
  server: {
    androidScheme: 'https',
    cleartext: true,
  },
  android: {
    // 允许混合内容仅用于本地 WebView 加载内置资源；不额外申请原生权限
    allowMixedContent: false,
    backgroundColor: '#0d1015',
    webContentsDebuggingEnabled: true,
  },
  plugins: {
    // 预留：后续可在此配置原生插件（文件、启动器等），当前骨架不启用任何原生能力
  },
};

export default config;
