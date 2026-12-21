export interface LegalSection { heading: string; paragraphs: string[] }

export const APP_VERSION = '0.1.0';
export const APP_BUILD = '2026.12-preview';

export const LEGAL_DOCS: Record<string, { title: string; updated: string; intro: string; sections: LegalSection[] }> = {
  terms: {
    title: '用户协议',
    updated: '2026-12-20',
    intro: '欢迎使用方界 MC Studio（以下简称“本应用”）。使用本应用即表示你已阅读并同意本协议。',
    sections: [
      { heading: '一、服务说明', paragraphs: ['本应用是一款非官方的 Minecraft 辅助创作工具箱，提供界面汉化、模组工程生成、建筑投影与指令区工程制作等功能。', '本应用与 Mojang Studios、Microsoft 及任何模组/插件作者无隶属或官方合作关系。'] },
      { heading: '二、使用规范', paragraphs: ['你应遵守所在地区法律法规及所使用第三方翻译、模型服务的条款，不得利用本应用制作、传播违法或侵权内容。', '不得对本应用的免费线路进行高频滥用、自动化刷取或绕过限额。'] },
      { heading: '三、生成内容归属', paragraphs: ['你使用本应用生成的投射、指令、翻译与模组工程归你自行处理和使用；你需自行确保所使用素材与代码的合法性。', 'AI 与机器翻译结果可能存在偏差，正式发布前请人工校对。'] },
      { heading: '四、服务变更与终止', paragraphs: ['本应用可能随版本更新调整功能，免费第三方线路可能随时变化或不可用，我们不对其持续可用性作保证。'] },
    ],
  },
  privacy: {
    title: '隐私政策',
    updated: '2026-12-20',
    intro: '我们重视你的数据安全。本应用采用“本地优先”设计，尽可能让数据保留在你的设备中。',
    sections: [
      { heading: '一、本地存储的数据', paragraphs: ['你的个人资料、头像、设置、AI 配置（含 API Key）仅保存在本机浏览器存储中，不会上传到我们的服务器。', '你的项目工程、翻译缓存与导出文件同样保存在本地设备中，可随时清除。'] },
      { heading: '二、向第三方发送的数据', paragraphs: ['使用在线翻译时，待翻译文本会发送给 Google、百度、有道、MyMemory、LibreTranslate 或你自行配置的模型服务，用于返回译文。', '使用 AI 功能时，你提交的提示词会发送到你配置的大模型服务。', '我们使用本机代理转发这些请求，但不记录、不存储你的文本与密钥。'] },
      { heading: '三、数据删除', paragraphs: ['你可以在“我的-危险操作”中清除全部本地数据，或直接清除浏览器站点数据。'] },
    ],
  },
  disclaimer: {
    title: '免责声明与非官方声明',
    updated: '2026-12-20',
    intro: '本应用为独立开发的学习与创作工具，与 Minecraft 官方无关。',
    sections: [
      { heading: '商标声明', paragraphs: ['Minecraft、Mojang、Forge、Fabric 等名称和标识归其各自权利人所有，本应用仅出于描述与兼容目的引用。'] },
      { heading: '生成结果风险', paragraphs: ['投影文件按方块状态生成，可能因游戏版本差异需要调整；指令区工程请在测试存档中验证后再用于正式世界。', '模组工程需配合对应版本的 JDK 与 Gradle 构建，作者不对未经验证的第三方代码安全性负责。'] },
    ],
  },
  community: {
    title: '社区规范（预览）',
    updated: '2026-12-20',
    intro: '服务器聊天与社区功能尚在规划中，以下规范为上线后的基本准则。',
    sections: [
      { heading: '禁止内容', paragraphs: ['禁止发布违法、侵权、色情、暴力、歧视、欺诈或广告刷屏内容。', '禁止分享恶意软件、盗版资源与破坏他人服务器的工具。'] },
      { heading: '处理方式', paragraphs: ['社区将提供举报、拉黑与管理员审核机制，违规内容将被删除，严重者封禁账号。'] },
    ],
  },
};

export const OPEN_SOURCE_NOTICES = [
  { name: 'React', license: 'MIT', url: 'https://react.dev' },
  { name: 'Three.js', license: 'MIT', url: 'https://threejs.org' },
  { name: 'lucide-react', license: 'ISC', url: 'https://lucide.dev' },
  { name: 'fflate', license: 'MIT', url: 'https://github.com/101arrowz/fflate' },
  { name: 'Express', license: 'MIT', url: 'https://expressjs.com' },
  { name: 'Vite', license: 'MIT', url: 'https://vitejs.dev' },
];

export const CHANGELOG = [
  { version: '0.1.0', date: '2026-12-20', items: ['统一三板块界面：首页、敬请期待、我的', '汉化工坊支持 jar/zip 语言识别与资源包导出', '模组工坊支持本地工程生成与构建', '投影与指令区工坊支持生成与导出', '快速/综合双模式 AI 调度与免费线路测速', '完整的个人资料、主题、存储、法律与版本页面'] },
];
