import { Boxes, Clock, Donut, Rocket, Smartphone } from 'lucide-react';
import { useApp } from '../components/AppContext';

const PLANNED = [
  { icon: Rocket, title: '启动器与版本管理', desc: '管理 Minecraft 本体、可选版本与启动参数。', status: '规划中', tone: 'green' },
  { icon: Clock, title: '下载中心', desc: '模组、整合包、资源包下载与进度队列。', status: '规划中', tone: 'amber' },
  { icon: Boxes, title: '云端编译', desc: '把重型 Gradle 构建交给云端，手机也能产出 jar。', status: '研究中', tone: 'cyan' },
  { icon: Donut, title: '服务器聊天社区', desc: '好友、房间、消息与举报拉黑，本地优先、云端可选。', status: '架构预留', tone: 'green' },
  { icon: Smartphone, title: 'iOS 适配', desc: '按 iOS 审核与沙盒限制重新规划文件与编译能力。', status: '待定', tone: 'amber' },
];

export function ComingSoon() {
  const { navigate } = useApp();
  return (
    <>
      <div className="panel" style={{ marginBottom: 16 }}>
        <div className="row between wrap">
          <div>
            <div className="card-title">敬请期待</div>
            <p className="card-desc" style={{ marginBottom: 0 }}>这些能力正在规划，不会放置假入口或假数据。已完成的汉化、模组、投影与指令区工坊可直接使用。</p>
          </div>
          <button className="btn" onClick={() => navigate('home')}>返回首页</button>
        </div>
      </div>
      <div className="grid grid-2">
        {PLANNED.map((item) => {
          const Icon = item.icon;
          return (
            <div key={item.title} className="card">
              <div className="row between">
                <div className={`feature-icon ${item.tone}`} style={{ width: 40, height: 40 }}><Icon size={20} /></div>
                <span className="badge warn">{item.status}</span>
              </div>
              <div className="card-title" style={{ marginTop: 12 }}>{item.title}</div>
              <p className="card-desc" style={{ marginBottom: 0 }}>{item.desc}</p>
            </div>
          );
        })}
      </div>
    </>
  );
}
