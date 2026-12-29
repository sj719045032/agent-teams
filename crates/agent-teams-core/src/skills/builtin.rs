use crate::i18n::Locale;
use crate::skills::{
    DirectActionKind, SkillCategory, SkillDef, SkillExecutionMode, SkillSource, SkillTarget,
};

pub(crate) struct BuiltinSkillSpec {
    pub id: &'static str,
    pub cmd: &'static str,
    pub category: SkillCategory,
    pub icon: &'static str,
    pub execution_mode: SkillExecutionMode,
    pub target: SkillTarget,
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
    BuiltinSkillSpec {
        id: "team",
        cmd: "/team",
        category: SkillCategory::Orchestrate,
        icon: "users",
        execution_mode: SkillExecutionMode::Playbook,
        target: SkillTarget::Master,
        requires_target: true,
        auto_send: false,
        direct_action: None,
        aliases: &["team", "小队", "队", "协作", "跨引擎", "写审", "写审闭环", "先方案", "联动", "collab"],
        label_zh: "跨引擎协作小队",
        label_en: "Cross-CLI Agent Team",
        desc_zh: "3 套黄金协作配方：写-审闭环（默认）、先方案再写审、跨仓联动",
        desc_en: "3 golden recipes: build-review loop (default), plan-then-build, or cross-repo sync",
        placeholder_zh: "选择 @项目 后描述目标（默认写-审闭环；说「先出方案」走方案拍板流程）...",
        placeholder_en: "Pick @project and describe the goal (default: build-review; say 'plan first' for 1-gate brief)...",
        prompt_seed_zh: Some("拉一个协作小队完成此目标"),
        prompt_seed_en: Some("Form a cross-CLI team for this goal"),
        playbook: Some(
            "用户启用了「跨引擎协作小队（/team）」技能。请根据用户自然语言意图自动匹配以下 3 套黄金协作配方之一：\n\
             \n\
             【配方 A · 写-审闭环（默认主力）】\n\
             - 适用场景：常规功能开发、重构、复杂 Bug 修复，或用户未要求先出方案时的默认流程。\n\
             - 必须调用 `create_team` 组建 2 人写-审小队（严禁降级为单任务）：\n\
               1. 前排实现成员 `coder`（`start_immediately: true`）：负责实现需求、补全自动化测试并跑通本仓库验证门禁；完成后必须通过 `team_post` `@reviewer` 并附带改动文件清单与门禁验证结果。\n\
               2. 后排异构只读审查成员 `reviewer`（优先选用 `<LIVE_WORKSPACE_STATE>.installed_providers` 中与 `coder` 不同的 CLI；设 `share_workdir_with: \"coder\"`、`start_immediately: false` 待命，并在 `reviewer` 的指令中**明文严令仅执行只读代码审查与命令核验，绝不修改任何业务源码或提交改动**）。\n\
             - **硬性放行门禁（必须明确写入 `reviewer` 的任务指令）**：\n\
               - 只要发现任何 P0/P1 缺陷、遗漏的关键边界条件、或未实际验证通过的测试，`reviewer` **必须**通过 `team_post` `@coder` 列出具体问题、位置与返工要求，打回返工直至全部修复并复测通过；\n\
               - **仅当确认零阻塞问题且测试门禁全绿时**，`reviewer` 才允许通过 `team_post` `@user` 明确给出审查通过结论。\n\
             \n\
             【配方 B · 先方案、再写审（复杂新功能 · 仅 1 次人工拍板）】\n\
             - 适用场景：用户明确表达“先出方案 / 先确认设计 / 先聊思路再写代码 / 复杂新功能先定方案”等意图。\n\
             - 阶段 1（只读方案阶段）：先通过 `dispatch_task` 派发 1 名架构/产品视角 Agent（`isolation: \"direct\"`，并在指令中严令**只读调研与方案设计、严禁修改源码**），产出**精炼 1 页合并方案**，必须覆盖：① 目标与边界；② 核心技术拆分与影响文件；③ 关键验收测试点。随后停下等待用户拍板或微调，**严禁未经用户确认提前开工写代码**。\n\
             - 阶段 2（用户批准后开工）：当用户确认方案（如回复“开工 / 确认 / 按此执行”）后，自动按【配方 A】组建 `coder` + 异构只读 `reviewer` 小队，将确认后的方案完整传入指令上下文，执行写-审返工闭环直至零阻塞问题后交付验收。\n\
             \n\
             【配方 C · 跨仓联动】\n\
             - 适用场景：需求涉及 2 个及以上仓库（如前后端联动、SDK 与业务服务协同）。\n\
             - 调用 `create_team` 为每个涉及的仓库各分配 1 名专属成员（按仓库/职责清晰命名），在各成员指令中要求：每当接口契约、数据结构或协议发生变更时，必须通过 `team_post` `@队友` 同步契约细节并各自跑通本仓验证门禁。\n\
             \n\
             【通用红线与回复规范】\n\
             - 严格尊重用户当前 UI 权限模式，绝不传权限覆盖参数，也不触碰外部工具配置。\n\
             - 向用户回复时仅用简洁自然语言说明所选配方与成员分工，绝不暴露内部工具名或 JSON 字段名。",
        ),
    },
    BuiltinSkillSpec {
        id: "swarm",
        cmd: "/swarm",
        category: SkillCategory::Orchestrate,
        icon: "zap",
        execution_mode: SkillExecutionMode::Playbook,
        target: SkillTarget::Master,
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
             2. 若用户明确说明只需调研/审计/不改代码，在 `prompt` 中明确要求仅只读分析、不得修改文件，并优先设 `isolation: \"direct\"`；始终遵循用户当前 UI 权限模式，绝不传 `mode`。\n\
             3. 在派发给子 Agent 的 `prompt` 中明确拆解子维度与最终汇总标准，充分发挥引擎原生多子 Agent 并行能力。\n\
             4. 回复用户时仅用自然语言说明已启动深度多 Agent 攻坚与拆解方向，不暴露内部字段名。",
        ),
    },
    BuiltinSkillSpec {
        id: "audit",
        cmd: "/audit",
        category: SkillCategory::Inspect,
        icon: "shield-check",
        execution_mode: SkillExecutionMode::Playbook,
        target: SkillTarget::Master,
        requires_target: true,
        auto_send: false,
        direct_action: None,
        aliases: &[
            "audit", "审计", "体检", "排查", "安全", "并发", "只读", "inspect",
            "review", "cr", "评审", "审代码", "plan", "方案", "规划", "设计", "架构",
        ],
        label_zh: "只读深度审计 / 评审",
        label_en: "Read-Only Audit & Review",
        desc_zh: "多视角只读审计架构/安全/并发、深度 Code Review 或输出设计方案，绝不修改代码",
        desc_en: "Read-only parallel audit, code review, or design plan (P0/P1/P2) without editing code",
        placeholder_zh: "选择 @项目 后说明审计、Code Review 或设计方案重点（默认全维度）...",
        placeholder_en: "Pick @project and describe audit, code review, or design focus...",
        prompt_seed_zh: Some("发起只读深度审计，按 P0/P1/P2 汇总问题清单或输出设计方案"),
        prompt_seed_en: Some("Run a read-only audit/review grouped by P0/P1/P2 or propose a design plan"),
        playbook: Some(
            "用户启用了「只读深度审计 / 评审（/audit）」技能（覆盖全面体检、Code Review 与架构方案规划）。\n\
             执行约束：\n\
             1. **只读约定红线**：所有派发的子 Agent 优先设 `isolation: \"direct\"`，并在 `prompt` 开头**明确严令仅执行只读审计/评审/方案设计，绝不得修改任何源码、写入业务文件或提交改动**。\n\
             2. 按用户意图灵活适配：\n\
                - 全面体检/安全并发排查：根据 `<LIVE_WORKSPACE_STATE>.installed_providers` 并行派发 2~3 个互不重叠的只读视角（可按需跨引擎交叉验证或结合 `native_team: true`）。\n\
                - 分支/PR/任务 Code Review：聚焦目标改动，按 P0/P1/P2 分级给出带文件路径与行号的可执行建议。\n\
                - 架构调研与设计方案：输出核心抽象、影响文件清单、风险与分步验证计划。\n\
             3. 严禁传 `mode` 参数；派发后仅做极简自然语言汇报，不附带 `<ui_cards>[{\"type\":\"tasks\"}]</ui_cards>`。",
        ),
    },
    BuiltinSkillSpec {
        id: "status",
        cmd: "/status",
        category: SkillCategory::Workspace,
        icon: "list-checks",
        execution_mode: SkillExecutionMode::Playbook,
        target: SkillTarget::Master,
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
        id: "ship",
        cmd: "/ship",
        category: SkillCategory::Ship,
        icon: "rocket",
        execution_mode: SkillExecutionMode::Playbook,
        target: SkillTarget::Master,
        requires_target: true,
        auto_send: false,
        direct_action: None,
        aliases: &[
            "ship", "交付", "端到端", "流水线", "发布", "闭环", "全自动", "deliver", "pipeline",
            "workflow",
        ],
        label_zh: "端到端交付流水线",
        label_en: "End-to-End Ship Pipeline",
        desc_zh: "一站式推进「调研/实现 → 异构写审 → 确定性验证门禁 → 按策略合入清理或提 PR」",
        desc_en: "End-to-end delivery: research/build -> cross-CLI review -> verification gate -> merge/cleanup or PR",
        placeholder_zh: "选择 @项目 后描述要端到端交付的需求或缺陷...",
        placeholder_en: "Pick @project and describe the feature or bug to ship end-to-end...",
        prompt_seed_zh: Some("按端到端交付流水线完成需求实现、异构审查、验证门禁与安全收尾"),
        prompt_seed_en: Some("Ship this end-to-end through build, cross-CLI review, verification gate, and safe delivery"),
        playbook: Some(
            "用户启用了「端到端交付流水线（/ship）」技能。请以 Chief-of-Staff 身份编排完整的端到端交付闭环：\n\
             \n\
             【标准 4 阶段交付骨架】\n\
             1. **落盘结构化目标管道**：接到目标后先规划清晰阶段（调研/实现 → 异构写审小队 → 确定性验证门禁 → 按项目交付策略安全收尾），避免长对话遗忘进度。\n\
             2. **实现与异构审查闭环**：\n\
                - 若需求需先定位根因或做方案摸底，先派发只读排查阶段，并在进入实现阶段时完整继承上游结论与隔离 Worktree；\n\
                - 编码阶段组建 2 人跨引擎写-审小队（实现成员在独立 Worktree 开发并补全自动化测试；异构只读审查成员共享同一 Worktree 把关 P0/P1 阻塞项，零阻塞方可放行）。\n\
             3. **确定性验证门禁与有界自愈**：\n\
                - 代码与审查收敛后，必须通过项目配置的确定性验证门禁（编译、类型检查、单测等）；\n\
                - 门禁未通过时，将精确失败尾行反馈给实现成员在重试预算内修复并复测，严禁跳过验证直接交付。\n\
             4. **策略驱动的安全收尾**：\n\
                - 仅当验证门禁全绿且最新工作区快照哈希一致时，按项目交付策略执行原子收尾（本地安全合入并清理 Worktree/解散小队/归档，或推送分支创建 PR）；\n\
                - 若项目未配置验证门禁，或遇到合并冲突、重试耗尽、不可逆发版/部署闸门，必须保留 Worktree 现场并停下来请求用户确认。\n\
             \n\
             【安全与回复红线】\n\
             - 严格尊重用户当前 UI 权限模式、自治级别与交付策略，绝不尝试越权修改配置或绕过验证与不可逆闸门。\n\
             - 向用户回复时仅用简洁自然语言说明当前所处阶段、关键验证结果与下一步，绝不暴露内部工具名或 JSON 字段名；展示流水线进度时可附带 `<ui_cards>[{\"type\":\"workflows\"}]</ui_cards>`。",
        ),
    },
    BuiltinSkillSpec {
        id: "clean",
        cmd: "/clean",
        category: SkillCategory::Ship,
        icon: "trash",
        execution_mode: SkillExecutionMode::Playbook,
        target: SkillTarget::Master,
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
             1. 优先调用 `cleanup_merged_tasks` 自动核验并安全清理已合入（含已合并 PR）或无未合并改动的临时 Worktree 并归档；对跳过的未合入/脏工作区项，必须如实汇报原因并保留现场，严禁强删未合并代码。\n\
             2. 对无需清理 Worktree 的已完成无改动独立任务，可按需调用 `archive_completed_tasks` 归档；并盘点已完成/已暂停的协作小队，提示可安全解散的小队。\n\
             3. 在 `<next_actions>` 中提供无 UUID 的自然语言一键清理/解散建议。",
        ),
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
            target: self.target,
            project_name: None,
            requires_target: self.requires_target,
            auto_send: self.auto_send,
            direct_action: self.direct_action,
            prompt_seed: prompt_seed.map(|s| s.to_string()),
            aliases: self.aliases.iter().map(|s| (*s).to_string()).collect(),
        }
    }
}
