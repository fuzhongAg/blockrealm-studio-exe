import { ArrowRight, Languages, Boxes, Sparkles, Gamepad2 } from 'lucide-react';
import { useApp } from '../components/AppContext';

const FEATURES = [
  {
    key: 'launcher',
    icon: Gamepad2,
    tone: 'green',
    title: '游戏实例',
    desc: '创建实例、安装游戏版本、管理 Java 运行时并启动游戏。',
    tags: ['版本安装', 'Java 运行时', '一键启动'],
  },
  {
    key: 'localize',
    icon: Languages,
    tone: 'green',
    title: 'MC 汉化工坊',
    desc: '识别模组与资源包里的英文语言文件，保护占位符后批量翻译，导出可直接使用的资源包。',
    tags: ['jar / zip', '免 Key 线路', '资源包导出'],
  },
  {
    key: 'mod',
    icon: Boxes,
    tone: 'amber',
    title: 'MC 模组工坊',
    desc: '按需生成 Fabric / Forge 工程骨架与源码，电脑端可调用 JDK 与 Gradle 真正编译出 jar。',
    tags: ['工程生成', '本地编译', '多版本'],
  },
  {
    key: 'projection',
    icon: Sparkles,
    tone: 'cyan',
    title: 'AI 创作中心',
    desc: '投影工坊与指令区工坊：用参数或提示词生成建筑投影与命令方块工程，实时 3D 预览并导出文件。',
    tags: ['投影工坊', '指令区工坊', '3D 预览'],
  },
];

export function Home({ onOpen }: { onOpen: (view: string) => void }) {
  const { profile, settings } = useApp();
  return (
    <>
      <div className="hero">
        <div className="row" style={{ gap: 8 }}>
          <span className="badge ok">v0.1.0 预览</span>
          <span className="badge">{settings.mode === 'fast' ? '快速模式' : '综合模式'}</span>
          <span className="badge">{profile.name}</span>
        </div>
        <h2>把想法，搭成方块。</h2>
        <p>方界 MC Studio 是你的 Minecraft 创作工具箱：从模组汉化、模组工程，到建筑投影与指令区，一站式完成。</p>
      </div>

      <div className="grid grid-3">
        {FEATURES.map((f) => {
          const Icon = f.icon;
          return (
            <button key={f.key} className="feature-card" onClick={() => onOpen(f.key)}>
              <ArrowRight size={18} className="feature-arrow" />
              <div className={`feature-icon ${f.tone}`}><Icon size={24} /></div>
              <h3>{f.title}</h3>
              <p>{f.desc}</p>
              <div className="feature-tags">
                {f.tags.map((t) => <span key={t} className="badge">{t}</span>)}
              </div>
            </button>
          );
        })}
      </div>

      <div className="card" style={{ marginTop: 20 }}>
        <div className="card-title">下一步计划</div>
        <p className="card-desc">以下能力正在规划中，不提供假入口；完成后会在这里发布。</p>
        <div className="row wrap" style={{ gap: 10 }}>
          <span className="badge">启动器与版本管理</span>
          <span className="badge">下载中心</span>
          <span className="badge">云端编译</span>
          <span className="badge">服务器聊天社区</span>
          <span className="badge">iOS 适配</span>
        </div>
      </div>
    </>
  );
}
