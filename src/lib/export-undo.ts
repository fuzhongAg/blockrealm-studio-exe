// 撤销/重做栈（内存，刷新后清空）与导出说明.txt 生成。
// 最多保留 20 步；只存工程快照引用，不落持久化存储。

export interface UndoState {
  blocks: import('./enhanced-building').Block[];
  name: string;
}

export const MAX_HISTORY = 20;

export class UndoStack {
  private past: UndoState[] = [];
  private future: UndoState[] = [];

  /** 在应用一次编辑前调用，压入旧状态 */
  push(previous: UndoState): void {
    this.past.push(cloneState(previous));
    if (this.past.length > MAX_HISTORY) this.past.shift();
    this.future = [];
  }

  canUndo(): boolean {
    return this.past.length > 0;
  }

  canRedo(): boolean {
    return this.future.length > 0;
  }

  undo(current: UndoState): UndoState | null {
    const prev = this.past.pop();
    if (!prev) return null;
    this.future.push(cloneState(current));
    if (this.future.length > MAX_HISTORY) this.future.shift();
    return cloneState(prev);
  }

  redo(current: UndoState): UndoState | null {
    const next = this.future.pop();
    if (!next) return null;
    this.past.push(cloneState(current));
    if (this.past.length > MAX_HISTORY) this.past.shift();
    return cloneState(next);
  }

  clear(): void {
    this.past = [];
    this.future = [];
  }

  size(): { past: number; future: number } {
    return { past: this.past.length, future: this.future.length };
  }
}

function cloneState(state: UndoState): UndoState {
  return {
    name: state.name,
    blocks: state.blocks.map((b) => ({ ...b, properties: b.properties ? { ...b.properties } : undefined })),
  };
}

/** 导出说明.txt：包含适用版本、模组清单、红石与命令方块注意事项 */
export interface ExportReadmeOpts {
  name: string;
  kind: 'litematic' | 'mcstructure';
  mcVersion: string;
  styleLabel?: string;
  functionLabel?: string;
  width: number;
  height: number;
  depth: number;
  blockCount: number;
  mods: { mod: string; label: string; recommendedVersion: string; blocks: string[] }[];
  redstoneBlockCount: number;
  commandBlockCount: number;
  commandCount?: number;
  compatIssues?: { block: string; reason: string; suggestion: string }[];
}

export function buildExportReadme(opts: ExportReadmeOpts): string {
  const now = new Date();
  const fmt = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, '0')}-${String(now.getDate()).padStart(2, '0')} ${String(now.getHours()).padStart(2, '0')}:${String(now.getMinutes()).padStart(2, '0')}`;
  const lines: string[] = [];
  lines.push(`方界 MC Studio 导出说明`);
  lines.push(`导出时间：${fmt}`);
  lines.push(`工程名称：${opts.name}`);
  lines.push(`导出格式：${opts.kind === 'litematic' ? '.litematic（Java 版 Litematica 投影）' : '.mcstructure（基岩版结构方块）'}`);
  lines.push('');
  lines.push('一、适用游戏版本');
  lines.push(`- 目标 Minecraft 版本：${opts.mcVersion}`);
  lines.push(`- 建筑尺寸：${opts.width} x ${opts.height} x ${opts.depth}，共 ${opts.blockCount} 个方块`);
  if (opts.styleLabel || opts.functionLabel) {
    lines.push(`- 风格 / 功能：${opts.styleLabel || '未指定'} / ${opts.functionLabel || '未指定'}`);
  }
  lines.push('- 投影文件按所选版本导出；方块 ID 与方块状态仍可能因 Java / 基岩差异需要调整。');
  lines.push('');
  lines.push('二、用到的模组清单');
  if (opts.mods.length === 0) {
    lines.push('- 未使用模组方块，仅需原版 Minecraft。');
  } else {
    for (const m of opts.mods) {
      lines.push(`- ${m.label}（${m.mod}）`);
      lines.push(`  推荐版本：${m.recommendedVersion}`);
      lines.push(`  用到的方块：${m.blocks.join('、')}`);
    }
    lines.push('- 请先安装对应模组及匹配的游戏版本，否则这些方块会缺失或被替换。');
  }
  lines.push('');
  lines.push('三、红石注意事项');
  if (opts.redstoneBlockCount === 0) {
    lines.push('- 本工程未包含红石元件。');
  } else {
    lines.push(`- 本工程包含 ${opts.redstoneBlockCount} 个红石相关方块。`);
    lines.push('- 投影只记录方块摆放，不保证电路在游戏内已通电或可直接运行。');
    lines.push('- 请在测试存档中检查拉杆/按钮触发、红石信号方向、中继器延迟与活塞朝向，再用于正式世界。');
  }
  lines.push('');
  lines.push('四、命令方块说明');
  if (opts.commandBlockCount === 0) {
    lines.push('- 本工程未包含命令方块。');
  } else {
    lines.push(`- 本工程包含 ${opts.commandBlockCount} 个命令方块${opts.commandCount !== undefined ? `，共 ${opts.commandCount} 条命令` : ''}。`);
    lines.push('- 命令方块中的命令保存在方块 NBT/状态中，Litematica 或结构方块导入后可能需要开启“忽略命令方块”检查或手动补填。');
    lines.push('- 请确认世界已开启“允许命令方块”，并先在测试存档验证语法、选择器与权限。');
    lines.push('- 循环命令方块与传送类命令可能产生高频执行，请谨慎在多人服务器使用。');
  }
  if (opts.compatIssues && opts.compatIssues.length) {
    lines.push('');
    lines.push('五、版本兼容提示');
    for (const c of opts.compatIssues) lines.push(`- ${c.block}：${c.reason}。建议：${c.suggestion}`);
  }
  lines.push('');
  lines.push('说明：本文件由方界 MC Studio 自动生成，仅作为导入和实机验证参考。');
  lines.push('本应用为非官方 Minecraft 工具，与 Mojang Studios / Microsoft 无关。');
  return lines.join('\n');
}
