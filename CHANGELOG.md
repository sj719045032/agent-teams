# Changelog

All notable changes to **Baton (Agent Teams)** are documented in this file.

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
