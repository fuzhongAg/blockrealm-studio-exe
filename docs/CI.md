# CI 构建说明

仓库内有两条**手动触发**的工作流（`workflow_dispatch`，不在 push 时自动跑）：

| 工作流 | 运行环境 | 产物 | 推送目标仓库 |
| --- | --- | --- | --- |
| `.github/workflows/build-exe.yml` | `windows-latest` | Windows NSIS 安装包（`*.exe`） | `fuzhongAg/blockrealm-studio-exe` |
| `.github/workflows/build-apk.yml` | `ubuntu-latest` | Android debug APK（`*.apk`） | `fuzhongAg/blockrealm-studio-apk` |

两条流程一致：安装依赖 → 构建前端 → `cargo test --workspace`（不通过就不打包）→ 打包 →
读取 `src-tauri/tauri.conf.json` 的 `version` → 用 `v<version>` 作为 tag 在目标仓库创建/复用 Release 并上传产物（两个产物同版本同 tag）。

`build-apk.yml` 会先安装 Linux 壳层依赖（与 CONTRACT 第 7 节一致）：
`libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev`。

## 需要在 GitHub 仓库配置的 Secrets

在**主仓库**（本仓库）的 Settings → Secrets and variables → Actions → Repository secrets 里配置：

| Secret 名称 | 必填 | 说明 |
| --- | --- | --- |
| `RELEASE_TOKEN` | 是 | GitHub Personal Access Token（fine-grained 或 classic 均可），需对 `fuzhongAg/blockrealm-studio-exe` 与 `fuzhongAg/blockrealm-studio-apk` 两个仓库拥有 **Contents: Read and write** 权限（classic PAT 对应 `repo` 范围）。用于跨仓库创建 Release 与上传产物，不使用默认 `GITHUB_TOKEN`。 |

说明：
- 目标仓库若不存在需先建好；PAT 过期后更新该 Secret 即可。
- 工作流只用只读的默认 `GITHUB_TOKEN` 检出本仓库，跨库写入统一走 `RELEASE_TOKEN`。
- 手动触发方式：GitHub 仓库页面 → Actions → 选择 `build-exe` 或 `build-apk` → Run workflow。
