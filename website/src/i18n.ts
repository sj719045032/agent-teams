export type Locale = "zh" | "en";

export const REPO_URL = "https://github.com/sj719045032/agent-teams";
export const RELEASES_URL = `${REPO_URL}/releases`;

export interface SiteCopy {
  meta: {
    title: string;
    description: string;
  };
  a11y: {
    skipToContent: string;
    primaryNav: string;
    mobileNav: string;
    openMenu: string;
    closeMenu: string;
    switchLocale: string;
    scenarioTabs: string;
  };
  nav: {
    features: string;
    workflow: string;
    security: string;
    manifesto: string;
    download: string;
    downloadShort: string;
  };
  hero: {
    badge: string;
    titleLine1: string;
    titleLine2: string;
    subtitle: string;
    downloadMac: string;
    viewGithub: string;
    meta: string;
    scenarioTabs: {
      id: "parallel" | "team" | "research" | "pr";
      label: string;
    }[];
  };
  showcase: {
    masterName: string;
    topbar: {
      parallelStatus: string;
      teamStatus: string;
      researchStatus: string;
      prStatus: string;
      teamsPill: string;
      projectsPill: string;
      themeToggleTitle: string;
    };
    composer: {
      placeholder: string;
      workerLabel: string;
      mention: string;
      skills: string;
      attachTitle: string;
      newChat: string;
    };
    parallel: {
      linkedBadge: string;
      masterReply: string;
      task1Title: string;
      task1LiveStep: string;
      task2Title: string;
      viewProgress: string;
      stop: string;
      viewSummary: string;
      viewDiff: string;
      nextActionsLabel: string;
      nextActions: string[];
    };
    team: {
      userPrompt: string;
      masterReply: string;
      teamTitle: string;
      roundBadge: string;
      coderMsg: string;
      reviewerMsg: string;
    };
    research: {
      userPrompt: string;
      masterReply: string;
      generalTag: string;
      taskTitle: string;
      elevateHint: string;
      executeInPlace: string;
      promoteWorktree: string;
      elevatedInPlace: string;
      elevatedWorktree: string;
      resetDemo: string;
    };
    pr: {
      vsMain: string;
      panelTitle: string;
      panelDesc: string;
      ctaIdle: string;
      ctaPushed: string;
      ctaReset: string;
      ideHint: string;
    };
  };
  beforeAfter: {
    eyebrow: string;
    title: string;
    beforeBadge: string;
    beforeTitle: string;
    beforeItems: string[];
    afterBadge: string;
    afterTitle: string;
    afterItems: string[];
  };
  bento: {
    eyebrow: string;
    title: string;
    subtitle: string;
    cards: {
      enginesTitle: string;
      enginesDesc: string;
      enginesVisualNote: string;
      teamsTitle: string;
      teamsDesc: string;
      teamsGuardBadge: string;
      teamsVisualNote: string;
      schedulerTitle: string;
      schedulerDesc: string;
      schedulerPoolLabel: string;
      schedulerDagBadge: string;
      schedulerPipelineNote: string;
      workspaceTitle: string;
      workspaceDesc: string;
      workspaceActionPlace: string;
      workspaceActionBranch: string;
      skillsTitle: string;
      skillsDesc: string;
      memoryTitle: string;
      memoryDesc: string;
      memoryTriggerLabel: string;
      memorySummaryBadge: string;
      memoryArchiveNote: string;
    };
  };
  security: {
    eyebrow: string;
    title: string;
    subtitle: string;
    planes: {
      name: string;
      badge: string;
      desc: string;
    }[];
    matrixTitle: string;
    matrixTierHeader: string;
    matrixModes: string[];
    matrixRows: {
      tier: string;
      desc: string;
      cells: ("allow" | "prompt" | "block")[];
    }[];
    legend: {
      allow: string;
      prompt: string;
      block: string;
    };
    shortLegend: {
      allow: string;
      prompt: string;
      block: string;
    };
  };
  manifesto: {
    eyebrow: string;
    title: string;
    subtitle: string;
    items: {
      title: string;
      desc: string;
    }[];
  };
  download: {
    eyebrow: string;
    title: string;
    subtitle: string;
    appleSilicon: string;
    intelMac: string;
    allReleases: string;
    nonMacNotice: string;
    gatekeeperNote: string;
    copied: string;
    copy: string;
    copyFailed: string;
    prereqLabel: string;
    prereqNote: string;
  };
  footer: {
    tagline: string;
    license: string;
    releases: string;
    architecture: string;
  };
}

export const COPY: Record<Locale, SiteCopy> = {
  zh: {
    meta: {
      title: "Baton — 一根指挥棒，调度你的全部编码 Agent",
      description:
        "Baton 是极简本地优先的 macOS 多 Agent 总控台（Chief-of-Staff），统一编排 Antigravity (agy)、Codex 与 Claude Code，提供跨引擎交接、写审与跨仓协作小队、硬件自适应并发调度及实时审批提权管控。",
    },
    a11y: {
      skipToContent: "跳至正文内容",
      primaryNav: "主导航",
      mobileNav: "移动端导航菜单",
      openMenu: "打开导航菜单",
      closeMenu: "关闭导航菜单",
      switchLocale: "Switch to English",
      scenarioTabs: "产品场景交互演示",
    },
    nav: {
      features: "核心能力",
      workflow: "对比",
      security: "安全与权限",
      manifesto: "产品边界",
      download: "下载 macOS 版",
      downloadShort: "下载",
    },
    hero: {
      badge: "macOS First · 开源个人多 Agent 总控台",
      titleLine1: "一根指挥棒，",
      titleLine2: "调度你的全部编码 Agent。",
      subtitle:
        "在一个极简单画布里，由「总控大管家」统一指挥 Antigravity (agy)、Codex 与 Claude Code——多引擎同台协同与跨引擎交接、写审与跨仓协作小队、硬件自适应并发调度，以及本地全链路实时审批管控。",
      downloadMac: "下载 macOS 版",
      viewGithub: "GitHub 源码",
      meta: "macOS 13+ (Apple Silicon & Intel) · MIT 开源 · 本地 SQLite 持久化 · 内置自动更新",
      scenarioTabs: [
        { id: "parallel", label: "总控多引擎编排" },
        { id: "team", label: "异构写-审小队" },
        { id: "research", label: "无仓调研 & 显式提权" },
        { id: "pr", label: "轻量巡检 & 提 PR" },
      ],
    },
    showcase: {
      masterName: "总控大管家",
      topbar: {
        parallelStatus: "2 运行中",
        teamStatus: "写审小队 · 第 2 轮",
        researchStatus: "1 通用调研",
        prStatus: "1 分支待提 PR",
        teamsPill: "小队 (1)",
        projectsPill: "6 项目",
        themeToggleTitle: "体验深色 / 浅色双主题预览",
      },
      composer: {
        placeholder:
          "一切从这里开始：派发任务、管理项目、输入 / 看全部能力，拖入文件夹或文档/图片",
        workerLabel: "工作",
        mention: "引用",
        skills: "技能",
        attachTitle: "上传图片、PDF、文档或代码文件",
        newChat: "新会话",
      },
      parallel: {
        linkedBadge: "已关联 2 个任务",
        masterReply:
          "已按硬件自适应并发策略跨仓库派发 2 个异构引擎任务（底层自动做好分支隔离，互不干扰），后台盯进度并在关键节点回调汇报：",
        task1Title: "实现令牌桶限流中间件",
        task1LiveStep: "执行命令: cargo test middleware::rate_limit",
        task2Title: "补齐结账流 E2E 回归测试",
        viewProgress: "看进展",
        stop: "停止",
        viewSummary: "看结论",
        viewDiff: "看改动",
        nextActionsLabel: "下一步",
        nextActions: ["查看限流任务进度", "推送 web-app 测试分支提 PR"],
      },
      team: {
        userPrompt:
          "@payments-core 重构 Webhook 幂等校验，让 Claude 只读审查直到零 P0/P1 隐患再交付。",
        masterReply:
          "已按「写-审闭环」组建跨引擎协作小队，启用隔离留言板通过 @mention 自动交接，直至复核通过：",
        teamTitle: "Webhook 幂等重构写审小队",
        roundBadge: "第 2/8 轮 · 协作中",
        coderMsg: "已补齐并发重放锁与 14 条单测，请 @reviewer 核查边界竞态。",
        reviewerMsg: "复核通过，0 个 P0/P1 隐患，测试门禁全绿，交回 @user 验收！",
      },
      research: {
        userPrompt:
          "帮我深度调研 Tauri v2 自动更新与 minisign 签名最佳实践，不用绑定任何仓库。",
        masterReply:
          "已直接派发至内置通用工作区（自动分配独立目录，零仓库前置门槛）：",
        generalTag: "通用",
        taskTitle: "Tauri v2 自动更新与签名方案调研",
        elevateHint: "只读调研查清根因后，无需重开上下文即可由你显式提权（点击体验）：",
        executeInPlace: "原地执行",
        promoteWorktree: "升级隔离分支",
        elevatedInPlace: "已授权原地可写执行 · 保留完整调研上下文",
        elevatedWorktree: "已创建隔离分支 feat/tauri-updater · 保留完整调研上下文",
        resetDemo: "重置演示",
      },
      pr: {
        vsMain: "相对 main",
        panelTitle: "一键推送并创建 PR",
        panelDesc:
          "自动在独立特性分支完成暂存提交、推送远端并创建 GitHub PR（严禁直推 main/master）；后续继续微调可一键推送更新。",
        ctaIdle: "点击模拟：推送分支并打开 PR #142 ↗",
        ctaPushed: "已推送 feat/rate-limit-8a2c · PR #142 已就绪",
        ctaReset: "再试一次",
        ideHint: "或一键在 Cursor / VS Code 中打开精审",
      },
    },
    beforeAfter: {
      eyebrow: "WHY BATON",
      title: "告别在多个 CLI 窗口间当「人工调度员」",
      beforeBadge: "之前",
      beforeTitle: "碎片化的多 CLI 人工盯盘",
      beforeItems: [
        "开一堆终端分别跑 agy / claude / codex，手动拆任务、来回复制上下文，心智过载",
        "各家引擎各自为战：换模型续跑得从头讲一遍，写完代码还得手动切另一个 CLI 做 Review",
        "盲目多开拖垮本机资源，任务卡死只能干等或肉眼翻几百行滚动日志",
        "权限非黑即白：全放行担心越权误操作，只读排查完又没法原地平滑提权继续修",
      ],
      afterBadge: "使用 Baton",
      afterTitle: "Baton 的 Chief-of-Staff 统一编排闭环",
      afterItems: [
        "单一总控画布一句话派活，总控跨仓拆解与 DAG 接力、后台盯进度，只在关键节点回调你",
        "agy / codex / claude 同台协同：写-审小队与跨仓联动自动 @mention 交接，中途随时换引擎无缝续跑",
        "纯 Rust 硬件自适应并发调度 + 静默看门狗，底层按需自动完成 Worktree 分支隔离与崩溃恢复",
        "本地全链路实时审批与显式提权管控，验收改动后一键推分支建 PR 或跳外部 IDE 精审",
      ],
    },
    bento: {
      eyebrow: "BUILT FOR REAL ENGINEERING",
      title: "重内核、极薄界面，为多引擎协同编排而生",
      subtitle:
        "零 Tauri 依赖的纯 Rust 编排内核，配 React 19 极简画布——快、稳、全链路可控地跑在你本机。",
      cards: {
        enginesTitle: "三家 CLI 同台指挥 & 跨引擎无缝接力",
        enginesDesc:
          "原生双向协议直连 agy acp、Codex app-server 与 Claude Code stdio。按任务自由指定引擎与推理强度，中途随时切换引擎续跑并自动交接上下文。",
        enginesVisualNote: "跨引擎上下文交接",
        teamsTitle: "写-审闭环与跨仓协作小队",
        teamsDesc:
          "单引擎深度攻坚透传官方原生多 Agent（/swarm、Agent Teams、multi_agent_v2）；跨引擎写-审闭环与跨仓库联调由自研隔离留言板承接，支持 @mention 自动休眠唤醒与互唤轮次熔断。",
        teamsGuardBadge: "互唤熔断保护",
        teamsVisualNote: "隔离留言板 · @mention 自动休眠与按需唤醒",
        schedulerTitle: "硬件自适应并发、DAG 编排与 PR 交付",
        schedulerDesc:
          "调度器按本机 CPU 与内存自动计算并发度（默认 4–12 槽排队），支持任务依赖 DAG 自动接力、静默超时看门狗与重启恢复；底层静默处理分支与 Worktree 隔离，验收后一键推分支提 PR。",
        schedulerPoolLabel: "自适应并发池 · 4–12 槽",
        schedulerDagBadge: "DAG 依赖接力",
        schedulerPipelineNote: "spec → impl → e2e → 1-Click PR",
        workspaceTitle: "无仓通用调研 & Plan 实时显式提权",
        workspaceDesc:
          "不绑代码仓的技术调研与方案对比直接说就行，自动分配独立工作子目录；只读 Plan 模式查清根因后，无需重开上下文，经你确认一键「原地执行」或「升级隔离分支」。",
        workspaceActionPlace: "原地执行",
        workspaceActionBranch: "升级隔离分支",
        skillsTitle: "总控可扩展 `/` 技能体系",
        skillsDesc:
          "内置 /team、/swarm、/audit、/status、/clean 五大旗舰技能，并支持在 ~/.baton/skills/ 沉淀团队工程规范，派活时自动透传给总控与子 Agent。",
        memoryTitle: "自动无感压缩、热尾保真与按需回忆",
        memoryDesc:
          "实时采集底层 CLI 真实上下文占比，达到 65% 或 110k tokens 时在空闲间隙自动无感压缩——沉淀结构化决策摘要并完整保留近期 2–3 轮热尾对话；开启新会话时静默归档历史，随口追问即可按需回忆。",
        memoryTriggerLabel: "65% / 110k 空闲自动无感压缩",
        memorySummaryBadge: "摘要 + 热尾",
        memoryArchiveNote: "新会话静默归档 → 跨会话按需检索回忆",
      },
    },
    security: {
      eyebrow: "SECURITY & CONTROL",
      title: "本地全链路可控：实时审批、提权管控与三平面隔离",
      subtitle:
        "代码、SQLite 状态与凭证 100% 留在你本机，内嵌 Loopback MCP 严防 DNS Rebinding 与 CSRF；工具审批、只读护栏与显式提权永远只由你在 UI 实时裁决。",
      planes: [
        {
          name: "控制面 · Control Plane",
          badge: "User UI Only",
          desc: "权限模式（Plan / Accept-Edits / Auto / Turbo）、外部 IDE 命令与所有审批/提权/提问裁决，严格只由用户在桌面界面控制。",
        },
        {
          name: "编排面 · Orchestration Plane",
          badge: "/mcp/{token}",
          desc: "总控只能表达业务意图（只读调研、组建小队、续跑任务），严禁传 mode、禁止提权、禁止代点审批。",
        },
        {
          name: "协作面 · Collaboration Plane",
          badge: "Per-Worker HMAC-SHA256",
          desc: "小队 Worker 仅挂载受限留言板工具（roster / read / post），使用按成员派生的独立 HMAC 密钥隔离。",
        },
      ],
      matrixTitle: "统一工具信任分级与权限矩阵",
      matrixTierHeader: "工具信任分级",
      matrixModes: ["Plan", "Accept-Edits", "Auto", "Turbo"],
      matrixRows: [
        {
          tier: "只读探测 & 小队留言板",
          desc: "读文件、搜索、严格只读 git/grep 命令与内置留言板",
          cells: ["allow", "allow", "allow", "allow"],
        },
        {
          tier: "工作区文件写入",
          desc: "Edit / Write / 代码修改（Plan 下可一键提权）",
          cells: ["block", "allow", "allow", "allow"],
        },
        {
          tier: "外部 MCP & 可写 Shell",
          desc: "第三方 MCP 工具与非常规终端命令（叠加危险命令护栏）",
          cells: ["prompt", "prompt", "allow", "allow"],
        },
        {
          tier: "交互式多选提问",
          desc: "需求澄清与架构拍板选项，任何模式始终由你决策",
          cells: ["prompt", "prompt", "prompt", "prompt"],
        },
      ],
      legend: {
        allow: "自动放行",
        prompt: "弹窗确认",
        block: "拦截（可显式提权）",
      },
      shortLegend: {
        allow: "放行",
        prompt: "确认",
        block: "拦截",
      },
    },
    manifesto: {
      eyebrow: "PRODUCT BOUNDARY",
      title: "我们明确绝不做",
      subtitle: "克制边界，是让工作台永远保持轻盈、顺手的唯一秘诀。",
      items: [
        {
          title: "绝不内置 PTY 终端或代码编辑器",
          desc: "重度代码精审、断点调试与命令行交互，一键交给本机 Cursor / VS Code 与系统终端。",
        },
        {
          title: "绝不做多标签页或左侧文件树",
          desc: "拒绝把总控台做成半吊子 IDE 壳，坚持单一总控画布 + 按需分屏钉住抽屉。",
        },
        {
          title: "绝不做重型 Ticket / 看板系统",
          desc: "不制造管理负担——任务、小队、历史记忆全在自然语言与轻量实时卡片里自然流转。",
        },
        {
          title: "绝不篡改全局 CLI 配置文件",
          desc: "所有数据隔离在本地 ~/.baton/，零侵入你的 ~/.gemini、~/.claude 与 ~/.codex 配置。",
        },
      ],
    },
    download: {
      eyebrow: "GET STARTED",
      title: "拿上你的指挥棒",
      subtitle:
        "下载 Baton macOS 客户端，直接接管你本机已登录的 agy / Codex / Claude Code，一分钟内开启多引擎协同与总控编排。",
      appleSilicon: "下载 Apple Silicon 版",
      intelMac: "下载 Intel Mac 版",
      allReleases: "查看全部版本与更新日志",
      nonMacNotice: "检测到当前为非 macOS 设备：Baton 目前优先提供 macOS 版本，欢迎在 GitHub 关注跨平台进展。",
      gatekeeperNote: "首次打开未公证构建如遇 macOS 提示，运行一次解除隔离即可：",
      copied: "已复制",
      copy: "复制",
      copyFailed: "请手动复制",
      prereqLabel: "前置要求",
      prereqNote:
        "本机需至少安装并登录 agy、claude 或 codex 之一；安装 GitHub CLI (gh) 可解锁一键自动创建 PR。",
    },
    footer: {
      tagline: "重内核、极薄界面的个人多 Agent 总控台。",
      license: "MIT License",
      releases: "Releases",
      architecture: "架构文档",
    },
  },
  en: {
    meta: {
      title: "Baton — One Baton. Every Coding Agent.",
      description:
        "Baton is a minimalist local-first macOS Chief-of-Staff workbench that orchestrates Antigravity (agy), Codex, and Claude Code — with cross-engine handoff, write-review teams, hardware-adaptive concurrency, and real-time approval controls.",
    },
    a11y: {
      skipToContent: "Skip to main content",
      primaryNav: "Primary navigation",
      mobileNav: "Mobile navigation menu",
      openMenu: "Open navigation menu",
      closeMenu: "Close navigation menu",
      switchLocale: "切换为中文",
      scenarioTabs: "Interactive product scenarios",
    },
    nav: {
      features: "Features",
      workflow: "Compare",
      security: "Security",
      manifesto: "Philosophy",
      download: "Download for macOS",
      downloadShort: "Download",
    },
    hero: {
      badge: "macOS First · Open-Source Multi-Agent Workbench",
      titleLine1: "One Baton.",
      titleLine2: "Every Coding Agent.",
      subtitle:
        "Let one Chief-of-Staff canvas orchestrate Antigravity (agy), Codex, and Claude Code — cross-engine collaboration & handoff, write-review & cross-repo teams, hardware-adaptive concurrency, and local real-time approval control.",
      downloadMac: "Download for macOS",
      viewGithub: "View on GitHub",
      meta: "macOS 13+ (Apple Silicon & Intel) · MIT Licensed · Local-First SQLite · Built-in Auto-Update",
      scenarioTabs: [
        { id: "parallel", label: "Chief-of-Staff Dispatch" },
        { id: "team", label: "Write-Review Team" },
        { id: "research", label: "Research & Elevation" },
        { id: "pr", label: "Review & Ship PR" },
      ],
    },
    showcase: {
      masterName: "Master Orchestrator",
      topbar: {
        parallelStatus: "2 Running",
        teamStatus: "Team · Round 2",
        researchStatus: "1 Research Task",
        prStatus: "1 Branch Ready",
        teamsPill: "Teams (1)",
        projectsPill: "6 Projects",
        themeToggleTitle: "Preview Dark / Light theme",
      },
      composer: {
        placeholder:
          "Start here: dispatch tasks, manage repos, type / for skills, or drop folders & files",
        workerLabel: "Work",
        mention: "Mention",
        skills: "Skills",
        attachTitle: "Attach images, PDFs, docs, or code files",
        newChat: "New Chat",
      },
      parallel: {
        linkedBadge: "2 tasks linked",
        masterReply:
          "Dispatched 2 cross-engine tasks across both repos via the adaptive concurrency scheduler (auto-isolated branches under the hood). I'll ping you on milestones or approvals:",
        task1Title: "Token-bucket rate limiter",
        task1LiveStep: "Running: cargo test middleware::rate_limit",
        task2Title: "Checkout E2E regression suite",
        viewProgress: "Progress",
        stop: "Stop",
        viewSummary: "Summary",
        viewDiff: "Changes",
        nextActionsLabel: "Next",
        nextActions: ["Inspect rate-limit progress", "Push web-app branch & open PR"],
      },
      team: {
        userPrompt:
          "@payments-core Refactor webhook idempotency verification with Claude doing read-only review until zero P0/P1 issues remain.",
        masterReply:
          "Formed a cross-engine write-review team with an isolated board for automatic @mention handoffs until every P0/P1 is cleared:",
        teamTitle: "Webhook Idempotency Write-Review Team",
        roundBadge: "Round 2/8 · Active",
        coderMsg: "Added replay lock + 14 unit tests. @reviewer please audit race edge cases.",
        reviewerMsg: "Verified clean: 0 P0/P1 issues, all gates green. Handing off to @user!",
      },
      research: {
        userPrompt:
          "Deeply research Tauri v2 auto-updater and minisign signing best practices — no repository needed.",
        masterReply:
          "Dispatched directly into the built-in General Workspace (auto-isolated subfolder, zero repo setup needed):",
        generalTag: "General",
        taskTitle: "Tauri v2 Auto-Updater & Signing Research",
        elevateHint:
          "Once a read-only Plan task finds root cause, explicitly elevate without losing context (try clicking):",
        executeInPlace: "Execute in Place",
        promoteWorktree: "Promote to Isolated Branch",
        elevatedInPlace: "Elevated to writable in-place execution · Full research context preserved",
        elevatedWorktree: "Created isolated branch feat/tauri-updater · Full research context preserved",
        resetDemo: "Reset demo",
      },
      pr: {
        vsMain: "vs main",
        panelTitle: "Push & Create PR",
        panelDesc:
          "Commits cleanly on the isolated feature branch (never main/master), pushes to remote, and opens a GitHub PR. Push follow-up fixes in one click.",
        ctaIdle: "Try demo: Push Branch & Open PR #142 ↗",
        ctaPushed: "Pushed feat/rate-limit-8a2c · PR #142 ready",
        ctaReset: "Try again",
        ideHint: "Or jump straight into Cursor / VS Code",
      },
    },
    beforeAfter: {
      eyebrow: "WHY BATON",
      title: "Stop acting as a human router across six CLI tabs",
      beforeBadge: "Before",
      beforeTitle: "Fragmented, manual multi-CLI juggling",
      beforeItems: [
        "Juggling separate terminal panes for agy, claude, and codex — copy-pasting context back and forth",
        "Siloed engines: switching models mid-task means starting over, and cross-model review is all manual",
        "Unthrottled parallel runs choke your Mac while stalled tool calls hide inside endless scrolling logs",
        "All-or-nothing permissions: full-auto risks reckless commands, while read-only mode forces a restart to apply fixes",
      ],
      afterBadge: "With Baton",
      afterTitle: "Baton's Chief-of-Staff orchestration loop",
      afterItems: [
        "Dispatch in plain language from one canvas — Master orchestrates repos & DAGs and pings you only on decisions",
        "agy, codex, and claude side by side: automated write-review & cross-repo teams plus seamless mid-task handoff",
        "Hardware-adaptive Rust concurrency scheduler, stall watchdog, and automatic branch/worktree isolation under the hood",
        "Real-time approvals and explicit Plan-to-write elevation — then inspect changes, ship a PR in one click, or jump to your IDE",
      ],
    },
    bento: {
      eyebrow: "BUILT FOR REAL ENGINEERING",
      title: "Heavy Rust core. Built for multi-engine orchestration.",
      subtitle:
        "A GUI-independent pure Rust orchestration engine paired with a crisp React 19 canvas — fast, resilient, and 100% under your local control.",
      cards: {
        enginesTitle: "Multi-CLI Side by Side & Seamless Handoff",
        enginesDesc:
          "Native bidirectional protocols for agy acp, Codex app-server, and Claude Code stdio. Pick any engine and reasoning effort per task, or switch engines mid-task with automatic context handoff.",
        enginesVisualNote: "Cross-engine handoff",
        teamsTitle: "Write-Review Loops & Cross-Repo Teams",
        teamsDesc:
          "Pass heavy single-engine jobs to native /swarm, Agent Teams, or multi_agent_v2. Coordinate cross-engine write-review loops and multi-repo work via an isolated team board with @mention wakeups and round limits.",
        teamsGuardBadge: "Round guard",
        teamsVisualNote: "Isolated board · Standby & @mention wakeup",
        schedulerTitle: "Adaptive Concurrency, DAG & PR Delivery",
        schedulerDesc:
          "The Rust scheduler auto-tunes concurrency (4–12 slots by CPU & RAM) with DAG dependency handoffs, stall watchdog, and crash recovery. Branch/worktree isolation runs quietly under the hood — ending in 1-click PR delivery.",
        schedulerPoolLabel: "Adaptive Pool · 4–12 slots",
        schedulerDagBadge: "DAG Handoff",
        schedulerPipelineNote: "spec → impl → e2e → 1-Click PR",
        workspaceTitle: "Repo-Free Research & Explicit Elevation",
        workspaceDesc:
          "Run repo-free research tasks or audit teams instantly in auto-isolated folders. Once a read-only Plan run finds root cause, explicitly elevate in place or into an isolated branch without losing context.",
        workspaceActionPlace: "Execute in Place",
        workspaceActionBranch: "Promote to Branch",
        skillsTitle: "Extensible `/` Skill Playbooks",
        skillsDesc:
          "Ships with 5 flagship skills (/team, /swarm, /audit, /status, /clean) plus your custom playbooks in ~/.baton/skills/ injected cleanly into Master and Workers.",
        memoryTitle: "Auto-Compaction, Hot-Tail & On-Demand Recall",
        memoryDesc:
          "Tracks real CLI context occupancy and auto-compacts silently during idle gaps at 65% or 110k tokens — keeping a structured decision summary plus your recent 2–3 hot-tail turns intact. Starting a new chat silently archives notes for instant recall anytime.",
        memoryTriggerLabel: "Auto-compact at 65% / 110k idle",
        memorySummaryBadge: "Summary + Tail",
        memoryArchiveNote: "Silent archive on reset → Cross-session recall",
      },
    },
    security: {
      eyebrow: "SECURITY & CONTROL",
      title: "Local-first control: real-time approvals & three isolated planes",
      subtitle:
        "Code, SQLite state, and credentials stay 100% on your Mac. Embedded loopback MCP guards against DNS rebinding and CSRF — approvals, read-only guardrails, and privilege elevation belong strictly to you.",
      planes: [
        {
          name: "Control Plane",
          badge: "User UI Only",
          desc: "Permission modes (Plan / Accept-Edits / Auto / Turbo), IDE commands, and every approval, elevation, or question decision stay strictly in the desktop UI.",
        },
        {
          name: "Orchestration Plane",
          badge: "/mcp/{token}",
          desc: "Master expresses business intent (read-only research, team creation, follow-ups) and can never pass mode, escalate privileges, or self-approve.",
        },
        {
          name: "Collaboration Plane",
          badge: "Per-Worker HMAC-SHA256",
          desc: "Team workers only access restricted board tools (roster / read / post), authenticated with per-worker HMAC-SHA256 tokens.",
        },
      ],
      matrixTitle: "Centralized Tool Trust Tiers & Permission Policy",
      matrixTierHeader: "Tool Trust Tier",
      matrixModes: ["Plan", "Accept-Edits", "Auto", "Turbo"],
      matrixRows: [
        {
          tier: "Read-Only Inspection & Team Board",
          desc: "File reads, search, fail-closed read-only shell commands, built-in board",
          cells: ["allow", "allow", "allow", "allow"],
        },
        {
          tier: "Workspace File Writes",
          desc: "Edit / Write code inside workspace (elevatable from Plan on demand)",
          cells: ["block", "allow", "allow", "allow"],
        },
        {
          tier: "External MCP & Writable Shell",
          desc: "Third-party MCP tools & mutating shell commands (with guardrail protection)",
          cells: ["prompt", "prompt", "allow", "allow"],
        },
        {
          tier: "Interactive Questions",
          desc: "Clarifying choices & architecture calls — always prompted to the user",
          cells: ["prompt", "prompt", "prompt", "prompt"],
        },
      ],
      legend: {
        allow: "Auto-allow",
        prompt: "Prompt user",
        block: "Blocked (explicit elevation)",
      },
      shortLegend: {
        allow: "Allow",
        prompt: "Ask",
        block: "Block",
      },
    },
    manifesto: {
      eyebrow: "PRODUCT BOUNDARY",
      title: "What we intentionally don't build",
      subtitle: "Sharp boundaries keep Baton fast, calm, and effortless every single day.",
      items: [
        {
          title: "No built-in PTY terminal or code editor",
          desc: "Deep editing and debugging belong in your native Cursor, VS Code, or Terminal — always one click away.",
        },
        {
          title: "No multi-tab workspace or file tree",
          desc: "Refuse to become a half-baked IDE wrapper. One calm command canvas with resizable split-pin drawers.",
        },
        {
          title: "No heavy ticket boards or sidebar clutter",
          desc: "Tasks, teams, and archived memory flow naturally through concise conversation and live inline cards.",
        },
        {
          title: "Never touches global CLI configs",
          desc: "All local state lives cleanly under ~/.baton/ without mutating ~/.gemini, ~/.claude, or ~/.codex.",
        },
      ],
    },
    download: {
      eyebrow: "GET STARTED",
      title: "Pick up the Baton",
      subtitle:
        "Download Baton for macOS, connect your existing agy, Codex, or Claude Code CLIs, and start orchestrating multi-engine teams in under a minute.",
      appleSilicon: "Download for Apple Silicon",
      intelMac: "Download for Intel Mac",
      allReleases: "Browse all releases & changelog",
      nonMacNotice: "Non-macOS device detected: Baton is currently macOS-first. Follow GitHub for cross-platform updates.",
      gatekeeperNote: "If macOS flags an unsigned build on first launch, run once:",
      copied: "Copied",
      copy: "Copy",
      copyFailed: "Select to copy",
      prereqLabel: "Prerequisites",
      prereqNote:
        "Have at least one CLI installed & signed in (agy, claude, or codex). Install GitHub CLI (gh) for 1-click GitHub PR creation.",
    },
    footer: {
      tagline: "Minimalist local-first Chief-of-Staff workbench for coding agents.",
      license: "MIT License",
      releases: "Releases",
      architecture: "Architecture",
    },
  },
};
