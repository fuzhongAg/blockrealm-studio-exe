import { useMemo, useState } from 'react';
import { Boxes, Upload, Download, Save, FolderOpen } from 'lucide-react';
import { useApp } from '../components/AppContext';
import { downloadBytes, readFileBytes } from '../components/Common';
import { zipSync, strToU8 } from 'fflate';
import { saveProject as saveStoredProject } from '../lib/project-store';
import { askModel } from '../lib/ai-client';
import { loadAiSettings } from '../lib/storage';

const VERSIONS = ['1.21.1', '1.20.1', '1.19.2', '1.18.2', '1.16.5'] as const;

interface ModSpec {
  name: string;
  modid: string;
  loader: 'fabric' | 'forge';
  mc: typeof VERSIONS[number];
  idea: string;
  version: string;
  group: string;
}

function safeId(raw: string): string {
  const s = raw.toLowerCase().replace(/[^a-z0-9_]/g, '_').replace(/^[^a-z]+/, (m) => `mod_${m}`);
  return s.replace(/^_+/, 'mod_').slice(0, 48) || 'mymod';
}

function camel(raw: string): string {
  return raw.split(/[^a-zA-Z0-9]+/).filter(Boolean).map((p) => p[0].toUpperCase() + p.slice(1)).join('') || 'Mod';
}

function buildGradle(spec: ModSpec): string {
  const isFabric = spec.loader === 'fabric';
  if (isFabric) {
    const yarn = spec.mc === '1.21.1' ? '1.21.1+build.3' : spec.mc === '1.20.1' ? '1.20.1+build.10' : `${spec.mc}+build.1`;
    const api = spec.mc === '1.21.1' ? '0.110.5+1.21.1' : spec.mc === '1.20.1' ? '0.92.2+1.20.1' : '0.76.0+' + spec.mc;
    const java = ['1.21.1'].includes(spec.mc) ? '21' : '17';
    return `plugins {
    id "java"
    id "fabric-loom" version "1.12.7"
}

group = "${spec.group}"
version = "${spec.version}"
base { archivesName = "${spec.modid}" }

repositories { mavenCentral() }

dependencies {
    minecraft "com.mojang:minecraft:${spec.mc}"
    mappings "net.fabricmc:yarn:${yarn}:v2"
    modImplementation "net.fabricmc:fabric-loader:0.16.9"
    modImplementation "net.fabricmc.fabric-api:fabric-api:${api}"
}

java {
    sourceCompatibility = JavaVersion.VERSION_${java}
    targetCompatibility = JavaVersion.VERSION_${java}
}
`;
  }
  const java = '17';
  const forge = spec.mc === '1.20.1' ? '1.20.1-47.3.0' : '1.19.2-43.4.0';
  return `plugins {
    id "java"
    id "net.minecraftforge.gradle" version "6.0.30"
}

group = "${spec.group}"
version = "${spec.version}"
base { archivesName = "${spec.modid}" }
java.toolchain.languageVersion = JavaLanguageVersion.of(${java})

minecraft {
    mappings channel: "official", version: "${spec.mc}"
}

repositories { mavenCentral() }

dependencies {
    minecraft "net.minecraftforge:forge:${forge}"
}
`;
}

function fabricModJson(spec: ModSpec): string {
  return JSON.stringify({
    schemaVersion: 1,
    id: spec.modid,
    version: spec.version,
    name: spec.name,
    description: '由方界 MC Studio 生成',
    authors: ['方界 MC Studio'],
    license: 'MIT',
    environment: '*',
    entrypoints: { main: [`net.${safeId(spec.modid)}.${camel(spec.modid)}Mod`] },
    depends: { fabricloader: '>=0.16.0', minecraft: `~${spec.mc}`, java: '>=17', 'fabric-api': '*' },
  }, null, 2);
}

function mainJava(spec: ModSpec, idea: string): string {
  const pkg = `net.${safeId(spec.modid)}`;
  const cls = `${camel(spec.modid)}Mod`;
  if (spec.loader === 'fabric') {
    return `package ${pkg};

import net.fabricmc.api.ModInitializer;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

public class ${cls} implements ModInitializer {
    public static final String MOD_ID = "${spec.modid}";
    public static final Logger LOGGER = LoggerFactory.getLogger(MOD_ID);

    @Override
    public void onInitialize() {
        LOGGER.info("${idea.replace(/"/g, '\\"')}");
    }
}
`;
  }
  return `package ${pkg};

import net.minecraftforge.fml.common.Mod;

@Mod("${spec.modid}")
public class ${cls} {
    public ${cls}() {
        // ${idea.replace(/\r?\n/g, ' ')}
    }
}
`;
}

function modsToml(spec: ModSpec): string {
  return `modLoader="javafml"
loaderVersion="[47,)"
license="MIT"

[[mods]]
modId="${spec.modid}"
version="${spec.version}"
displayName="${spec.name}"
description="""由方界 MC Studio 生成"""
`;
}

function projectFiles(spec: ModSpec): Record<string, string> {
  const ver = spec.mc;
  const modid = safeId(spec.modid);
  const safeSpec = { ...spec, modid };
  const resRoot = spec.loader === 'fabric' ? 'src/main/resources' : 'src/main/resources/META-INF';
  const files: Record<string, string> = {
    'settings.gradle': `pluginManagement {
    repositories { gradlePluginPortal(); mavenCentral(); maven { url = "https://maven.fabricmc.net/" } }
}
rootProject.name = "${modid}"
`,
    'build.gradle': buildGradle(safeSpec),
    'gradle.properties': 'org.gradle.jvmargs=-Xmx2G\n',
    [`${resRoot}/${spec.loader === 'fabric' ? 'fabric.mod.json' : 'mods.toml'}`]: spec.loader === 'fabric' ? fabricModJson(safeSpec) : modsToml(safeSpec),
    [`src/main/java/net/${modid}/${camel(modid)}Mod.java`]: mainJava(safeSpec, spec.idea || 'Hello Minecraft'),
    'README.md': `# ${spec.name}\n\n由方界 MC Studio 生成。\n\n- loader: ${spec.loader}\n- Minecraft: ${ver}\n- modid: ${modid}\n\n运行 \`gradle build\`（需要 JDK 17/21）后，jar 位于 build/libs。\n`,
  };
  if (spec.loader === 'forge') {
    files['src/main/resources/META-INF/mods.toml'] = modsToml(safeSpec);
  }
  return files;
}

export function ModWorkshop() {
  const { toast, requireUnlock, unlocked, gateLockedOut, showError } = useApp();
  const isLocked = !unlocked || gateLockedOut;
  const [spec, setSpec] = useState<ModSpec>({
    name: '我的第一个模组', modid: 'myfirstmod', loader: 'fabric', mc: '1.21.1',
    idea: '进入世界时在日志打印一句欢迎语', version: '0.1.0', group: 'com.example.myfirstmod',
  });
  const [files, setFiles] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [aiBusy, setAiBusy] = useState(false);
  const [selectedFile, setSelectedFile] = useState<string | null>(null);

  const patch = (p: Partial<ModSpec>) => setSpec((prev) => ({ ...prev, ...p }));

  function generate() {
    if (!spec.name.trim()) { toast('请填写模组名称', 'err'); return; }
    const modid = safeId(spec.modid || spec.name);
    const clean = { ...spec, modid, group: `com.example.${modid}` };
    setSpec(clean);
    const next = projectFiles(clean);
    setFiles(next);
    setSelectedFile(Object.keys(next).find((k) => k.endsWith('.java')) || Object.keys(next)[0]);
    toast(`已生成 ${Object.keys(next).length} 个文件`, 'ok');
  }

  async function aiFill() {
    if (!spec.idea.trim()) { toast('先写下模组想法', 'err'); return; }
    const settings = loadAiSettings();
    if (!settings.baseUrl || !settings.model) {
      toast('尚未配置模型：已按模板本地生成基础工程；配置模型后可让 AI 细化代码', 'info');
      generate();
      return;
    }
    setAiBusy(true);
    try {
      const reply = await askModel(
        `为 Minecraft ${spec.mc} ${spec.loader} 模组「${spec.name}」写一个入口 Java 类，modid=${safeId(spec.modid)}。要求：${spec.idea}。只输出完整 Java 代码，不要 markdown。`,
        { id: 'mod', label: '模组工坊', baseUrl: settings.baseUrl, model: settings.model, apiKey: settings.apiKey },
      );
      generate();
      const code = reply.text.replace(/^```java\n?|```$/gm, '').trim();
      const javaPath = Object.keys(projectFiles(spec)).find((k) => k.endsWith('.java'));
      if (javaPath && code) {
        setFiles((prev) => ({ ...prev, [javaPath]: code }));
        setSelectedFile(javaPath);
      }
      toast('AI 已生成入口代码，请检查后导出', 'ok');
    } catch (err) {
      toast(`模型调用失败：${err instanceof Error ? err.message : '未知错误'}，已回退模板`, 'err');
      generate();
    } finally {
      setAiBusy(false);
    }
  }

  function exportZip() {
    if (!requireUnlock()) return;
    if (!Object.keys(files).length) { generate(); return; }
    const archive: Record<string, Uint8Array> = {};
    for (const [path, content] of Object.entries(files)) archive[path] = strToU8(content);
    downloadBytes(zipSync(archive, { level: 6 }), `${safeId(spec.modid)}-project.zip`, 'application/zip');
    toast('工程 zip 已导出', 'ok');
  }

  async function saveProject() {
    if (!requireUnlock()) return;
    if (!Object.keys(files).length) generate();
    const id = `mod_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 8)}`;
    await saveStoredProject({
      id, name: spec.name, kind: 'mod',
      description: `${spec.loader} · ${spec.mc} · ${spec.idea.slice(0, 40)}`,
      updatedAt: Date.now(), blockCount: Object.keys(files).length, version: spec.version,
      sizeBytes: Object.values(files).reduce((n, c) => n + c.length, 0),
      payload: { spec, files }, files: [],
    });
    toast('模组工程已保存到本地项目库', 'ok');
  }

  const current = selectedFile ? files[selectedFile] : '';
  const fileList = useMemo(() => Object.keys(files), [files]);

  return (
    <div className="workspace">
      <div className="panel">
        <h3>模组工坊 · 工程参数</h3>
        <div className="field">
          <label>模组名称</label>
          <input className="input" value={spec.name} onChange={(e) => patch({ name: e.target.value })} />
        </div>
        <div className="field">
          <label>模组 ID（字母数字下划线）</label>
          <input className="input mono" value={spec.modid} onChange={(e) => patch({ modid: e.target.value })} />
        </div>
        <div className="field">
          <label>加载器</label>
          <div className="row" style={{ gap: 6 }}>
            <button className={`btn small ${spec.loader === 'fabric' ? 'primary' : 'ghost'}`} onClick={() => patch({ loader: 'fabric' })}>Fabric</button>
            <button className={`btn small ${spec.loader === 'forge' ? 'primary' : 'ghost'}`} onClick={() => patch({ loader: 'forge', mc: spec.mc === '1.21.1' ? '1.20.1' : spec.mc })}>Forge</button>
          </div>
        </div>
        <div className="field">
          <label>Minecraft 版本</label>
          <select className="select" value={spec.mc} onChange={(e) => patch({ mc: e.target.value as ModSpec['mc'] })}>
            {VERSIONS.map((v) => (
              <option key={v} value={v} disabled={spec.loader === 'forge' && !['1.20.1', '1.19.2'].includes(v)}>{v}</option>
            ))}
          </select>
        </div>
        <div className="field">
          <label>版本号</label>
          <input className="input" value={spec.version} onChange={(e) => patch({ version: e.target.value })} />
        </div>
        <div className="field">
          <label>模组功能想法</label>
          <textarea className="textarea" value={spec.idea} onChange={(e) => patch({ idea: e.target.value })} />
        </div>
        <div className="row wrap">
          <button className="btn primary" onClick={generate} disabled={isLocked}><Boxes size={14} /> 生成工程</button>
          <button className="btn" onClick={aiFill} disabled={aiBusy || isLocked}>{aiBusy ? 'AI 生成中…' : 'AI 生成入口代码'}</button>
        </div>
        <div className="hint mt-8">电脑端可下载 zip 后执行 gradle build；未配置模型时使用本地模板。</div>
      </div>

      <div className="panel">
        <div className="row between mb-16">
          <h3 style={{ margin: 0 }}>工程文件</h3>
          {fileList.length > 0 && <span className="badge ok">{fileList.length} 个文件</span>}
        </div>
        {fileList.length === 0 ? (
          <div className="empty">
            <FolderOpen size={28} color="var(--text-faint)" />
            <div>点击“生成工程”后在此查看和编辑源码</div>
          </div>
        ) : (
          <div className="grid" style={{ gridTemplateColumns: '210px minmax(0,1fr)', gap: 12 }}>
            <div style={{ border: '1px solid var(--border)', borderRadius: 10, padding: 6, maxHeight: 420, overflow: 'auto', background: 'var(--bg-elev)' }}>
              {fileList.map((f) => (
                <button key={f} className={`nav-item ${selectedFile === f ? 'active' : ''}`} style={{ fontSize: 12, padding: '7px 9px' }} onClick={() => setSelectedFile(f)}>
                  {f.split('/').pop()}
                </button>
              ))}
            </div>
            <div>
              <div className="faint mono" style={{ fontSize: 11, marginBottom: 6 }}>{selectedFile}</div>
              <textarea
                className="textarea mono" value={current} style={{ minHeight: 360, fontSize: 12 }}
                spellCheck={false}
                onChange={(e) => selectedFile && setFiles((prev) => ({ ...prev, [selectedFile]: e.target.value }))}
              />
            </div>
          </div>
        )}
        <div className="row wrap mt-16">
          <button className="btn" onClick={exportZip} disabled={!fileList.length || isLocked}><Download size={14} /> 导出工程 zip</button>
          <button className="btn" onClick={saveProject} disabled={!fileList.length || isLocked}><Save size={14} /> 保存工程</button>
        </div>
      </div>
    </div>
  );
}

void Upload; void readFileBytes;
