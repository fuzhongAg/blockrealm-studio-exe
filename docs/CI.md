# CI 构建说明

仓库内有两条**手动触发**的工作流（`workflow_dispatch`，不在 push 时自动跑）：

| 工作流 | 运行环境 | 产物 | 推送目标仓库 |
| --- | --- | --- | --- |
| `.github/workflows/build-exe.yml` | `windows-latest` | Windows NSIS 安装包（`*.exe`） | `fuzhongAg/blockrealm-studio-exe` |
| `.github/workflows/real-checks.yml` | `ubuntu-latest` | 无产物（只跑三条 ignored 真实解析回归） | — |

`build-apk.yml` 已改名为 `build-apk.yml.disabled` 暂时停用：Android 工程未建，待开工五启用；现在误触发只会红一片，堆失败记录。

`build-exe.yml` 流程：安装依赖 → 构建前端 → `cargo test --workspace`（不通过就不打包）→ 打包 →
读取 `src-tauri/tauri.conf.json` 的 `version`（当前引用 `../package.json`）→ 用 `v<version>` 作为 tag 在目标仓库创建/复用 Release 并上传产物。

`real-checks.yml` 只编译 `blockrealm-core`（不编 Tauri 壳），依次跑 `real_fabric_profile`、`real_optifine_page`、`real_forge_installer` 三条 ignored 测试，带 `--nocapture`，失败时把测试打印的原始响应片段留在日志里。

## 版本号规则

发版前**手动**修改 `package.json` 的 `version`（`src-tauri/tauri.conf.json` 的 `version` 指向 `../package.json`，改一处即可），
Release tag 跟着走 `v<version>`。不要靠改 `tauri.conf.json` 里的引用路径绕开。版本号不递增会导致新产物往旧 tag 撞名（`--clobber` 覆盖旧附件），所以每次发版前必须先升版本号。

`build-apk.yml.disabled` 启用时需先安装 Linux 壳层依赖（与 CONTRACT 第 7 节一致）：
`libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev`。

## 需要在 GitHub 仓库配置的 Secrets

在**主仓库**（本仓库）的 Settings → Secrets and variables → Actions → Repository secrets 里配置：

| Secret 名称 | 必填 | 说明 |
| --- | --- | --- |
| `RELEASE_TOKEN` | 跨库时必填 | GitHub Personal Access Token（fine-grained 或 classic 均可），需对目标 Release 仓库拥有 **Contents: Read and write** 权限（classic PAT 对应 `repo` 范围）。用于跨仓库创建 Release 与上传产物。未配置时工作流回退到 `github.token`（仅能发布到运行工作流的本仓库，即当前 exe 库/ apk 库同库发布场景可用）。 |

说明：
- 目标仓库若不存在需先建好；PAT 过期后更新该 Secret 即可。
- 工作流只用只读的默认 `GITHUB_TOKEN` 检出本仓库，跨库写入统一走 `RELEASE_TOKEN`。
- 手动触发方式：GitHub 仓库页面 → Actions → 选择 `build-exe` 或 `real-checks` → Run workflow。
