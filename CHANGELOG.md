# Changelog

All notable changes to **Baton (Agent Teams)** are documented in this file.

## [v0.1.7] - 2026-12-31

### 核心更新

- **PR 链接自动发现与幂等回填（`pr_discovery`）**
  - 新增独立服务 `pr_discovery`，当子 Agent 或用户在外部终端手动执行 `git push` 与 `gh pr create` / `glab mr create` 时，自动识别并幂等回填任务 `pr_url`。
  - GitHub 远端以 `gh pr view` 为唯一权威来源，GitLab/Bitbucket 远端执行远端分支预检与同源仓库校验，结合共享限流/离线退避器避免重复子进程开销，并自动解析小队共享工作区归属任务后广播状态更新。
- **自动创建 PR 标题与正文结构化生成（`pr_content`）**
  - 新增确定性 PR 标题与正文合成服务 `pr_content`，综合分支提交记录、Diff 文件统计、确定性验证凭证（`VerificationReceipt`）与小队结论，自动生成规范的 Conventional Commit 标题与结构化 PR 描述（过滤低信号小队后缀与内部噪声）。
- **工作流步骤点击跳转与关联绑定增强**
  - 完善工作流步骤与关联任务/小队的双向持久化绑定与解析，`WorkflowRunCard` 与顶栏工作流弹层支持点击步骤直达对应任务抽屉或小队协作板，并补齐前端单测。
- **解散小队与小队操作耗时优化**
  - 将 `get_team_detail`、`resume_team`、`restore_team` 等 Tauri 命令迁至 `tokio::task::spawn_blocking` 异步执行，避免阻塞主线程。
  - 优化 Worktree 清理入队、解散保护与前端命令流，显著降低解散小队操作耗时。

Full Changelog: https://github.com/sj719045032/agent-teams/compare/v0.1.6...v0.1.7

## [v0.1.6] - 2026-12-31

### 核心更新

- **前序任务与小队结论自动透传机制（`TaskContextService`）**
  - 新增独立领域服务 `TaskContextService` 与 SQLite 迁移，自动将已完成任务及协作小队的完整产出原子物化为 `~/.baton/task-outputs/` 下的只读 Markdown 文件（支持缺失/过期时从 SQLite 懒重建）。
  - `dispatch_task` 与 `create_team`（含小队级与成员级）新增 `context_from_task_ids` 与小队级 `depends_on` 参数，支持任务完整/前缀 ID 与 `team:<team_id>` 引用（最多 8 个来源，去重与自引用防环、对运行中上游 Fail-Fast 拒绝）。
  - 在 Worker 冷启动瞬间按预算（总预算 6,000 字符注水分配 + Markdown 大纲/首尾智能摘录）动态拼装 `<UPSTREAM_HANDOFF>` 摘要块并授予只读产物目录访问权限，严格遵循 Events ≠ Prompts 原则，绝不污染持久化的任务指令或事件日志。
- **多工作流顶栏与项目弹层解耦重构**
  - 顶栏新增渐进显露的独立「工作流」胶囊与 `TopBarWorkflowsPopover`，支持多工作流与跨项目并行展示、步骤下钻至关联任务/小队，以及暂停、恢复、取消等控制操作。
  - 提炼单一共享组件 `WorkflowRunCard` 与 `useWorkflowRunControl`，由顶栏工作流弹层与聊天内联 `WorkflowWidget` 共同复用，消除双份视图漂移。
  - 移除寄生于项目资源视图的 `ProjectWorkflowBadge` 与工作流耦合逻辑，使顶栏「项目」弹层与 `ProjectsWidget` 回归纯粹的项目资源视图；补齐 655 行前端工作流单测并同步文档与中英文文案。

Full Changelog: https://github.com/sj719045032/agent-teams/compare/v0.1.5...v0.1.6

## [v0.1.5] - 2026-12-30

### 核心更新

- **工作空间统一分配、缓存共享与异步 Git 清理**
  - 统一工作空间按占用情况自动分配策略，消除多任务/小队并发写冲突，并支持 Worktree 共享依赖与 Cargo 编译缓存。
  - 优化 Git 状态检测路径（减法与异步化清理），归档已完成且无未合并改动的任务时自动安全清理空 Worktree，强化安全归档与规划保护。
- **任务与小队抽屉统一、快捷操作与交互减法**
  - 统一任务与协作小队抽屉视图并移除冗余「产出结论」与「待我处理」抽屉及慢 IPC 轮询，显著精简顶栏与卡片噪音。
  - 任务列表与聊天卡片按状态智能外露单一核心快捷操作（如归档/交付/查看），新增行内 `@mention` 编辑器、常用操作快捷模板、安全归档标识与顶栏分层展示。
- **小队交付闭环与长程工作流增强**
  - 小队复用单任务确定性验证与自动交付架构，完善防漏绑与写锁定保护；支持长程工作流自动触发与轻量状态展示。
  - 强化 `<ui_cards>` 解析渲染与 CI 自愈能力。
- **工程脚本化与关键缺陷修复**
  - 新增本地构建替换重启（`scripts/local-app.mjs`）与隔离凭据一键发版脚本（`scripts/release-local.mjs`）。
  - 修复「发现新版本」按钮无响应、`stalled` 误报与刷屏、只读任务误触发验证门禁、输入框回车换行异常、顶栏弹层遮挡以及前端链接误吞中文标点等问题。

Full Changelog: https://github.com/sj719045032/agent-teams/compare/v0.1.4...v0.1.5
