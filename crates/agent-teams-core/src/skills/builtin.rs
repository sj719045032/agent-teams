use crate::i18n::Locale;
use crate::skills::{
    DirectActionKind, SkillCategory, SkillDef, SkillExecutionMode, SkillSource,
};

pub(crate) struct BuiltinSkillSpec {
    pub id: &'static str,
    pub cmd: &'static str,
    pub category: SkillCategory,
    pub icon: &'static str,
    pub execution_mode: SkillExecutionMode,
    pub requires_target: bool,
    pub auto_send: bool,
    pub direct_action: Option<DirectActionKind>,
    pub aliases: &'static [&'static str],
    pub label_zh: &'static str,
    pub label_en: &'static str,
    pub desc_zh: &'static str,
    pub desc_en: &'static str,
    pub placeholder_zh: &'static str,
    pub placeholder_en: &'static str,
    pub prompt_seed_zh: Option<&'static str>,
    pub prompt_seed_en: Option<&'static str>,
    pub playbook: Option<&'static str>,
}

pub(crate) fn category_label(category: SkillCategory, locale: Locale) -> &'static str {
    match (category, locale) {
        (SkillCategory::Orchestrate, Locale::ZhCn) => "派活与协作",
        (SkillCategory::Orchestrate, Locale::EnUs) => "Orchestrate & Collaborate",
        (SkillCategory::Inspect, Locale::ZhCn) => "代码与版本",
        (SkillCategory::Inspect, Locale::EnUs) => "Inspect & Review",
        (SkillCategory::Ship, Locale::ZhCn) => "验收与收尾",
        (SkillCategory::Ship, Locale::EnUs) => "Ship & Clean",
        (SkillCategory::Workspace, Locale::ZhCn) => "工作台",
        (SkillCategory::Workspace, Locale::EnUs) => "Workspace",
    }
}

pub(crate) const BUILTIN_SKILLS: &[BuiltinSkillSpec] = &[
    // ==================== 1. Orchestrate ====================
    BuiltinSkillSpec {
        id: "team",
        cmd: "/team",
        category: SkillCategory::Orchestrate,
        icon: "users",
        execution_mode: SkillExecutionMode::Playbook,
        requires_target: true,
        auto_send: false,
        direct_action: None,
        aliases: &["team", "小队", "队", "协作", "跨引擎", "写审", "联动", "collab"],
        label_zh: "跨引擎协作小队",
        label_en: "Cross-CLI Agent Team",
        desc_zh: "自动组建多角色协作小队（开发 + 异构审查，或跨仓库联动）",
        desc_en: "Spin up a multi-role team for build + cross-CLI review or multi-repo work",
        placeholder_zh: "选择 @项目 后描述分工或目标（默认开发 + 异构只读审查）...",
        placeholder_en: "Pick @project and describe the goal (default: build + cross-CLI review)...",
        prompt_seed_zh: Some("拉一个协作小队完成此目标"),
        prompt_seed_en: Some("Form a cross-CLI team for this goal"),
        playbook: Some(
            "用户启用了「跨引擎协作小队（/team）」技能。\n\
             执行约束：\n\
             1. 必须调用 `create_team` 组建协作小队，严禁降级为单任务。\n\
             2. 若用户未明确指定成员分工，默认构建 2 人写-审闭环：前排实现成员（`start_immediately: true`，要求完成后通过协作留言板 `@` 审查者附带改动摘要），后排异构审查成员（优先选用 `<LIVE_WORKSPACE_STATE>.installed_providers` 中与前排不同的 CLI，设 `read_only: true`、`share_workdir_with` 指向前排、`start_immediately: false` 待命）。\n\
             3. 若用户提及多个仓库联动，则为各仓库分配清晰角色并要求在接口变动后 `@` 队友同步。\n\
             4. 严格尊重用户当前 UI 权限模式，不得传 `mode` 参数；向用户回复时仅用自然语言描述角色分工，不暴露内部工具名或字段名。",
        ),
    },
    BuiltinSkillSpec {
        id: "swarm",
        cmd: "/swarm",
        category: SkillCategory::Orchestrate,
        icon: "zap",
        execution_mode: SkillExecutionMode::Playbook,
        requires_target: true,
        auto_send: false,
        direct_action: None,
        aliases: &["swarm", "多agent", "攻坚", "拆解", "并行", "subagent", "batch"],
        label_zh: "原生多 Agent 攻坚",
        label_en: "Native Multi-Agent Swarm",
        desc_zh: "开启当前引擎原生多 Agent 深度并行拆解（AGY Swarm / Claude / Codex）",
        desc_en: "Enable engine-native multi-agent mode (AGY Swarm / Claude / Codex)",
        placeholder_zh: "选择 @项目 后描述需要深度并行攻坚的复杂需求...",
        placeholder_en: "Pick @project and describe the complex task to tackle in swarm mode...",
        prompt_seed_zh: Some("使用引擎原生多 Agent 攻坚模式处理"),
        prompt_seed_en: Some("Use engine-native multi-agent swarm mode to tackle this"),
        playbook: Some(
            "用户启用了「原生多 Agent 攻坚（/swarm）」技能。\n\
             执行约束：\n\
             1. 调用 `dispatch_task` 时必须设置 `native_team: true`。\n\
             2. 若用户明确说明只需调研/审计/不改代码，同时设置 `read_only: true`；否则遵循用户当前 UI 权限模式，绝不传 `mode`。\n\
             3. 在派发给子 Agent 的 `prompt` 中明确拆解子维度与最终汇总标准，充分发挥引擎原生多子 Agent 并行能力。\n\
             4. 回复用户时仅用自然语言说明已启动深度多 Agent 攻坚与拆解方向，不暴露内部字段名。",
        ),
    },
    BuiltinSkillSpec {
        id: "audit",
        cmd: "/audit",
        category: SkillCategory::Orchestrate,
        icon: "shield-check",
        execution_mode: SkillExecutionMode::Playbook,
        requires_target: true,
        auto_send: false,
        direct_action: None,
        aliases: &["audit", "审计", "体检", "排查", "安全", "并发", "只读", "inspect"],
        label_zh: "并行只读深度审计",
        label_en: "Parallel Read-Only Audit",
        desc_zh: "多视角/多引擎只读排查架构、安全与并发风险，按 P0/P1/P2 汇总",
        desc_en: "Read-only parallel audit across architecture, security & concurrency (P0/P1/P2)",
        placeholder_zh: "选择 @项目 后可补充重点审计方向（默认全维度架构/安全/并发）...",
        placeholder_en: "Pick @project and optional focus areas (default: arch, security & concurrency)...",
        prompt_seed_zh: Some("发起并行只读深度审计，按 P0/P1/P2 汇总问题清单"),
        prompt_seed_en: Some("Run a parallel read-only audit and report P0/P1/P2 findings"),
        playbook: Some(
            "用户启用了「并行只读深度审计（/audit）」技能。\n\
             执行约束：\n\
             1. **强制只读红线**：所有派发的子 Agent 必须传 `read_only: true`，并在指令中严令不得修改任何源码或提交改动。\n\
             2. 根据 `<LIVE_WORKSPACE_STATE>.installed_providers` 和目标复杂度，优先并行派发 2~3 个职责互不重叠的只读审计视角（若用户要求多引擎交叉验证，则分配不同 CLI 引擎，并可结合 `native_team: true`）。\n\
             3. 要求每个子 Agent 带精确文件路径与行号引用，按 P0 / P1 / P2 严重级别输出去重清单与修复建议。\n\
             4. 严禁传 `mode` 参数；派发后仅做极简自然语言汇报，不附带 `<ui_cards>[{\"type\":\"tasks\"}]</ui_cards>`。",
        ),
    },
    BuiltinSkillSpec {
        id: "fix",
        cmd: "/fix",
        category: SkillCategory::Orchestrate,
        icon: "wrench",
        execution_mode: SkillExecutionMode::Playbook,
        requires_target: true,
        auto_send: false,
        direct_action: None,
        aliases: &["fix", "修复", "修", "bug", "实现", "改造", "debug"],
        label_zh: "派发修复并验证",
        label_en: "Fix & Verify",
        desc_zh: "派发子 Agent 定位并修复问题，完成后自动验证构建与测试",
        desc_en: "Dispatch a worker to fix an issue and verify build & tests pass",
        placeholder_zh: "选择 @项目 后描述要修复的问题或报错现象...",
        placeholder_en: "Pick @project and describe the bug or error to fix...",
        prompt_seed_zh: Some("修复以下问题并验证构建与测试通过"),
        prompt_seed_en: Some("Fix the issue and verify build & tests pass"),
        playbook: Some(
            "用户启用了「派发修复并验证（/fix）」技能。\n\
             执行约束：\n\
             1. 调用 `dispatch_task` 派发修复任务（默认遵循用户当前 UI 权限模式，严禁传 `mode` 或强行提权）。\n\
             2. 在子 Agent 的 `prompt` 中要求：先定位根因并遵循仓库规范修复（拒绝打补丁式特判），改完后必须执行项目对应的类型检查、单测与构建门禁，最终汇报根因、改动文件与验证结果。\n\
             3. 派发后用 1~2 句自然语言确认，不附带冗余任务列表卡片。",
        ),
    },
    BuiltinSkillSpec {
        id: "plan",
        cmd: "/plan",
        category: SkillCategory::Orchestrate,
        icon: "compass",
        execution_mode: SkillExecutionMode::Playbook,
        requires_target: true,
        auto_send: false,
        direct_action: None,
        aliases: &["plan", "方案", "规划", "设计", "架构", "调研", "design"],
        label_zh: "只读设计方案",
        label_en: "Read-Only Design & Plan",
        desc_zh: "只读调研代码并输出架构方案与分步实施计划，不修改代码",
        desc_en: "Research codebase read-only and produce a step-by-step design plan",
        placeholder_zh: "选择 @项目 后描述你想规划的新需求或重构目标...",
        placeholder_en: "Pick @project and describe the feature or refactor to plan...",
        prompt_seed_zh: Some("做只读调研并输出设计方案与实施步骤"),
        prompt_seed_en: Some("Research read-only and propose a design and implementation plan"),
        playbook: Some(
            "用户启用了「只读设计方案（/plan）」技能。\n\
             执行约束：\n\
             1. 调用 `dispatch_task` 时必须传 `read_only: true`，严禁修改任何业务文件。\n\
             2. 要求子 Agent 输出：现状诊断、核心抽象/模块设计、影响文件清单、潜在风险与分步实施与验证计划。\n\
             3. 派发后用自然语言简短确认即可，不暴露内部字段名。",
        ),
    },
    // ==================== 2. Inspect ====================
    BuiltinSkillSpec {
        id: "diff",
        cmd: "/diff",
        category: SkillCategory::Inspect,
        icon: "file-diff",
        execution_mode: SkillExecutionMode::DirectOrPlaybook,
        requires_target: true,
        auto_send: false,
        direct_action: Some(DirectActionKind::OpenDiffView),
        aliases: &["diff", "改动", "差异", "变更", "代码diff", "changes"],
        label_zh: "直出最新 Diff",
        label_en: "Open Latest Diff",
        desc_zh: "0 延迟打开项目或任务双栏 Diff；附带追问时由总控同步总结改动",
        desc_en: "Instantly open side-by-side diff; add a question to get a Master summary too",
        placeholder_zh: "选择 @项目 或任务直接回车秒开 Diff，或追加问题让总控解读...",
        placeholder_en: "Pick @project or task and press Enter for instant Diff, or add a question...",
        prompt_seed_zh: Some("直接打开最新代码 Diff"),
        prompt_seed_en: Some("Open the latest code diff"),
        playbook: Some(
            "用户启用了「直出最新 Diff（/diff）」技能。\n\
             执行约束：\n\
             1. **严禁为看 Diff 启动子 Agent（`dispatch_task`）**！必须毫秒级直接调用 `open_diff_view`。\n\
             2. 根据工具返回摘要用极简自然语言回答用户附带的问题；不要逐行复述 Diff 原文。",
        ),
    },
    BuiltinSkillSpec {
        id: "log",
        cmd: "/log",
        category: SkillCategory::Inspect,
        icon: "git-commit",
        execution_mode: SkillExecutionMode::Playbook,
        requires_target: true,
        auto_send: false,
        direct_action: None,
        aliases: &["log", "git", "提交", "历史", "commit", "history"],
        label_zh: "查看 Git 提交历史",
        label_en: "Project Git Log",
        desc_zh: "毫秒级展示最近提交记录卡片，点击任意提交直接查看双栏 Diff",
        desc_en: "Show recent commits card with one-click side-by-side diff inspection",
        placeholder_zh: "选择 @项目 后回车查看最近提交历史（可指定条数）...",
        placeholder_en: "Pick @project to view recent Git commits (optional limit)...",
        prompt_seed_zh: Some("查看最近 Git 提交历史"),
        prompt_seed_en: Some("Show recent Git commit history"),
        playbook: Some(
            "用户启用了「查看 Git 提交历史（/log）」技能。\n\
             执行约束：\n\
             1. **严禁启动子 Agent（`dispatch_task`）**！必须直接调用 `get_project_git_log`。\n\
             2. 工具会自动附带可点击查看 Diff 的提交记录卡片；回复正文只写 1 句极简总览（≤30字），不要再用列表重复罗列提交记录。",
        ),
    },
    BuiltinSkillSpec {
        id: "review",
        cmd: "/review",
        category: SkillCategory::Inspect,
        icon: "search-code",
        execution_mode: SkillExecutionMode::Playbook,
        requires_target: true,
        auto_send: false,
        direct_action: None,
        aliases: &["review", "cr", "评审", "审代码", "代码审查", "pr"],
        label_zh: "深度 Code Review",
        label_en: "Deep Code Review",
        desc_zh: "对分支、PR 或任务改动做只读评审，按 P0/P1/P2 输出问题清单",
        desc_en: "Read-only review of branch, PR, or task diff grouped by P0/P1/P2",
        placeholder_zh: "选择 @项目 或任务后说明要评审的分支/PR/改动范围...",
        placeholder_en: "Pick @project or task and specify the branch, PR, or scope to review...",
        prompt_seed_zh: Some("做深度只读 Code Review 并按 P0/P1/P2 输出清单"),
        prompt_seed_en: Some("Run a deep read-only Code Review grouped by P0/P1/P2"),
        playbook: Some(
            "用户启用了「深度 Code Review（/review）」技能。\n\
             执行约束：\n\
             1. 调用 `dispatch_task` 时必须设置 `read_only: true`，绝不修改代码。\n\
             2. 聚焦本次目标改动（工作区 / 指定分支 / 任务 Worktree Diff），按 P0（阻塞/正确性/安全）、P1（边界/并发/可维护性）、P2（风格/优化建议）分级输出，每条带精确文件路径与行号及可执行修复建议。",
        ),
    },
    // ==================== 3. Ship & Clean ====================
    BuiltinSkillSpec {
        id: "merge",
        cmd: "/merge",
        category: SkillCategory::Ship,
        icon: "git-merge",
        execution_mode: SkillExecutionMode::Playbook,
        requires_target: false,
        auto_send: false,
        direct_action: None,
        aliases: &["merge", "合并", "合入", "worktree", "验收", "合分支"],
        label_zh: "验收并合并分支",
        label_en: "Review & Merge Worktrees",
        desc_zh: "汇总已完成任务与小队的 Worktree Diff，并协助安全合回主分支",
        desc_en: "Inspect completed task & team worktree diffs and merge into main",
        placeholder_zh: "可直接回车检查全部待合并分支，或 @指定项目/任务...",
        placeholder_en: "Press Enter to inspect all ready worktrees, or @project / task...",
        prompt_seed_zh: Some("检查已完成任务与协作小队的 Worktree Diff 并协助合回主分支"),
        prompt_seed_en: Some("Review completed task and team worktree diffs and help merge into main"),
        playbook: Some(
            "用户启用了「验收并合并分支（/merge）」技能。\n\
             执行约束：\n\
             1. 先从 `<LIVE_WORKSPACE_STATE>` 盘点带 Worktree 分支的已完成独立任务与协作小队成员。\n\
             2. 若用户已指定单个任务且明确要求合并，先核对 Diff 概况再调用 `merge_task_worktree`；若有多个候选或用户未明确确认，先简明列出各自改动摘要并通过 `<next_actions>` 让用户一键确认合并（严禁在未确认时盲目批量合并多个分支）。\n\
             3. 提及任务/小队时仅用人类可读标题，严禁暴露原始 UUID。",
        ),
    },
    BuiltinSkillSpec {
        id: "clean",
        cmd: "/clean",
        category: SkillCategory::Ship,
        icon: "trash",
        execution_mode: SkillExecutionMode::Playbook,
        requires_target: false,
        auto_send: true,
        direct_action: None,
        aliases: &["clean", "清理", "归档", "解散", "gc", "archive"],
        label_zh: "归档与清理工作区",
        label_en: "Archive & Clean Workspaces",
        desc_zh: "归档已完成任务，检查可安全清理的无改动 Worktree 与已结束小队",
        desc_en: "Archive finished tasks and check cleanable worktrees & completed teams",
        placeholder_zh: "直接回车执行归档与工作区清理巡检...",
        placeholder_en: "Press Enter to archive finished tasks and check cleanable worktrees...",
        prompt_seed_zh: Some("归档已完成任务，并检查可安全清理的临时工作区与已结束协作小队"),
        prompt_seed_en: Some("Archive completed tasks and list cleanable worktrees and finished teams"),
        playbook: Some(
            "用户启用了「归档与清理工作区（/clean）」技能。\n\
             执行约束：\n\
             1. 调用 `archive_completed_tasks` 归档已完成的独立任务。\n\
             2. 盘点 `<LIVE_WORKSPACE_STATE>` 中的临时 Worktree 与已完成/已暂停的协作小队：仅建议或清理无未合并改动的安全 Worktree；存在未合并代码改动的 Worktree 必须明确保留并提醒用户验收，切勿丢失代码。\n\
             3. 在 `<next_actions>` 中提供无 UUID 的自然语言一键清理/解散建议。",
        ),
    },
    // ==================== 4. Workspace ====================
    BuiltinSkillSpec {
        id: "status",
        cmd: "/status",
        category: SkillCategory::Workspace,
        icon: "list-checks",
        execution_mode: SkillExecutionMode::Playbook,
        requires_target: false,
        auto_send: true,
        direct_action: None,
        aliases: &["status", "状态", "巡检", "进度", "活跃", "overview", "tasks"],
        label_zh: "全局状态巡检",
        label_en: "Global Status Check",
        desc_zh: "一屏汇总活跃任务、协作小队进度与待你审批/验收的事项",
        desc_en: "Summarize active tasks, teams, and pending approvals needing attention",
        placeholder_zh: "直接回车巡检全部项目、活跃任务与协作小队状态...",
        placeholder_en: "Press Enter to summarize projects, active tasks, teams & approvals...",
        prompt_seed_zh: Some("巡检当前全局进度：汇总活跃任务、协作小队与待决策/审批事项"),
        prompt_seed_en: Some("Summarize active tasks, teams, and anything waiting for my approval or review"),
        playbook: Some(
            "用户启用了「全局状态巡检（/status）」技能。\n\
             执行约束：\n\
             1. 直接读取 `<LIVE_WORKSPACE_STATE>`（不要多余调用 `list_tasks` 或 `list_projects`）。\n\
             2. 正文只写 1~2 句极简总览（明确给出独立任务数 + 协作小队数，以及是否有待审批/报错/待验收项），**严禁用列表重复罗列明细**。\n\
             3. 必须在回复末尾附带 `<ui_cards>[{\"type\":\"tasks\",\"filter\":\"active\"}]</ui_cards>`，将明细交由实时卡片展示。",
        ),
    },
    BuiltinSkillSpec {
        id: "add",
        cmd: "/add",
        category: SkillCategory::Workspace,
        icon: "folder-plus",
        execution_mode: SkillExecutionMode::PromptSeed,
        requires_target: false,
        auto_send: false,
        direct_action: None,
        aliases: &["add", "接入", "项目", "扫描", "仓库", "repo", "project", "import"],
        label_zh: "接入本地项目",
        label_en: "Connect Local Projects",
        desc_zh: "扫描指定目录下的 Git 仓库，或按路径接入本地代码项目",
        desc_en: "Scan a local directory for Git repositories or register a project path",
        placeholder_zh: "输入要扫描的本地代码目录路径，如 ~/work 或 ~/learn ...",
        placeholder_en: "Enter a local folder path to scan, e.g. ~/work ...",
        prompt_seed_zh: Some("请扫描以下目录中的 Git 仓库并列出可接入项目：~/"),
        prompt_seed_en: Some("Scan local Git repositories in this directory: ~/"),
        playbook: None,
    },
    BuiltinSkillSpec {
        id: "config",
        cmd: "/config",
        category: SkillCategory::Workspace,
        icon: "sliders",
        execution_mode: SkillExecutionMode::DirectAction,
        requires_target: false,
        auto_send: false,
        direct_action: Some(DirectActionKind::OpenSettings),
        aliases: &["config", "settings", "设置", "配置", "模型", "偏好", "权限"],
        label_zh: "全局设置与模型",
        label_en: "Global Settings & Models",
        desc_zh: "直接打开全局设置弹窗，调整引擎、模型、权限模式、IDE 与通知",
        desc_en: "Open Global Settings to configure engines, models, permissions, IDE & alerts",
        placeholder_zh: "",
        placeholder_en: "",
        prompt_seed_zh: None,
        prompt_seed_en: None,
        playbook: None,
    },
    BuiltinSkillSpec {
        id: "guide",
        cmd: "/guide",
        category: SkillCategory::Workspace,
        icon: "help-circle",
        execution_mode: SkillExecutionMode::DirectAction,
        requires_target: false,
        auto_send: false,
        direct_action: Some(DirectActionKind::OpenOnboarding),
        aliases: &["guide", "help", "新手", "指引", "帮助", "教程", "onboarding"],
        label_zh: "打开新手指引",
        label_en: "Open Quickstart Guide",
        desc_zh: "打开 60 秒交互式快速上手清单与工作台功能导览",
        desc_en: "Open the 60-second quickstart checklist and interactive tour",
        placeholder_zh: "",
        placeholder_en: "",
        prompt_seed_zh: None,
        prompt_seed_en: None,
        playbook: None,
    },
];

impl BuiltinSkillSpec {
    pub(crate) fn to_def(&self, locale: Locale) -> SkillDef {
        let (label, desc, placeholder, prompt_seed) = match locale {
            Locale::EnUs => (
                self.label_en,
                self.desc_en,
                self.placeholder_en,
                self.prompt_seed_en,
            ),
            Locale::ZhCn => (
                self.label_zh,
                self.desc_zh,
                self.placeholder_zh,
                self.prompt_seed_zh,
            ),
        };
        SkillDef {
            id: self.id.to_string(),
            cmd: self.cmd.to_string(),
            category: self.category,
            category_label: category_label(self.category, locale).to_string(),
            label: label.to_string(),
            desc: desc.to_string(),
            placeholder: placeholder.to_string(),
            icon: self.icon.to_string(),
            execution_mode: self.execution_mode,
            source: SkillSource::Builtin,
            requires_target: self.requires_target,
            auto_send: self.auto_send,
            direct_action: self.direct_action,
            prompt_seed: prompt_seed.map(|s| s.to_string()),
            aliases: self.aliases.iter().map(|s| (*s).to_string()).collect(),
        }
    }
}
