export type Locale = "zh-CN" | "en-US";

export interface LocaleOption {
  value: Locale;
  label: string;
  nativeLabel: string;
  shortLabel: string;
}

export interface ProviderCopy {
  name: string;
  desc: string;
  pathLabel: string;
  pathPlaceholder: string;
}

/**
 * Strictly typed translation dictionary shared by every locale.
 * Missing or extra keys in any locale file fail compilation immediately.
 */
export interface TranslationDict {
  common: {
    generalWorkspace: string;
    status: {
      queued: string;
      running: string;
      waiting_input: string;
      done: string;
      error: string;
      stopped: string;
      archived: string;
      stalled: string;
      idle: string;
      active: string;
    };
    actions: {
      confirm: string;
      cancel: string;
      save: string;
      saving: string;
      refresh: string;
      copy: string;
      copied: string;
      copyToClipboard: string;
      delete: string;
      remove: string;
      close: string;
      closeEsc: string;
      retry: string;
      resume: string;
      stop: string;
      approve: string;
      quickApprove: string;
      archive: string;
      unarchive: string;
      expand: string;
      collapse: string;
      expandFullContent: string;
      collapseContent: string;
      viewAll: string;
      search: string;
      reset: string;
      back: string;
      next: string;
      skip: string;
      finish: string;
      openInIde: string;
      openInTerminal: string;
      viewDiff: string;
      mergeToMain: string;
      cleanupWorktree: string;
      quoteToMaster: string;
    };
    time: {
      justNow: string;
      secondsAgo: string;
      minutesAgo: string;
      hoursAgo: string;
      daysAgo: string;
    };
    empty: {
      noMatch: string;
      noData: string;
      loading: string;
    };
    confirm: {
      deleteTaskPermanent: string;
      deleteTaskTitle: string;
      deleteTaskDesc: string;
      removeProjectTitle: string;
      removeProjectDesc: string;
      cleanupWorktreeTitle: string;
      cleanupWorktreeDesc: string;
      cleanupWorktreeOk: string;
      resetMasterTitle: string;
      resetMasterDesc: string;
      resetMasterOk: string;
    };
    toast: {
      initFailed: string;
      sendFailed: string;
      masterCancelled: string;
      masterModelSwitched: string;
      masterProviderSwitched: string;
      workerProviderSwitched: string;
      taskProviderSwitched: string;
      masterReset: string;
      taskStopRequested: string;
      taskResumed: string;
      tasksArchivedAll: string;
      tasksArchivedPartial: string;
      taskArchived: string;
      taskUnarchived: string;
      taskDeleted: string;
      taskApproved: string;
      projectRemoved: string;
      modelsRefreshed: string;
      settingsSaved: string;
      defaultModel: string;
    };
    health: {
      goToSettings: string;
      dismiss: string;
    };
    recovery: {
      bannerTasksAndTeams: string;
      bannerTasksOnly: string;
      bannerTeamsOnly: string;
      bannerWorkflowsOnly: string;
      bannerMixedSummary: string;
      summaryTasks: string;
      summaryTeams: string;
      summaryWorkflows: string;
      resumeAllBtn: string;
      resumingBtn: string;
      dismissBtn: string;
      resumedToast: string;
      autoResumedToast: string;
    };
    errorBoundary: {
      defaultTitle: string;
      defaultMessage: string;
      retryRender: string;
      mermaidFailed: string;
      mermaidRendering: string;
    };
    runLocation: {
      direct: string;
      worktree: string;
      workspace: string;
      sharedTag: string;
      tooltipDirect: string;
      tooltipWorktree: string;
      tooltipWorkspace: string;
      tooltipSharedSuffix: string;
      tooltipBranch: string;
      tooltipPath: string;
      workdirLabel: string;
      moreLocations: string;
    };
  };

  topBar: {
    brand: string;
    tasks: {
      idle: string;
      count: string;
      running: string;
      runningCompact: string;
      attention: string;
      runningAndAttention: string;
      tabActive: string;
      tabArchived: string;
      archiveAllDone: string;
      searchPlaceholder: string;
      emptyActive: string;
      emptyArchived: string;
      approveShort: string;
      stopTitle: string;
      viewDiffTitle: string;
      mergeTitle: string;
      quoteTitle: string;
      unarchiveTitle: string;
      archiveTitle: string;
      deletePermanentTitle: string;
    };
    projects: {
      count: string;
      connect: string;
      header: string;
      dropHint: string;
      searchPlaceholder: string;
      clearSearch: string;
      emptySearch: string;
      emptyTitle: string;
      emptyDesc: string;
      activeCount: string;
      activeBreakdownBoth: string;
      activeBreakdownTasks: string;
      activeBreakdownTeams: string;
      scanRepos: string;
      pickFolder: string;
      openIde: string;
      openTerminal: string;
      quickDispatch: string;
      quickDispatchTitle: string;
      configureProject: string;
      removeProject: string;
    };
    compact: {
      expand: string;
      expandTitle: string;
      collapseTitle: string;
    };
    attention: {
      label: string;
      compactCount: string;
      tooltipEmpty: string;
      tooltipBreakdown: string;
    };
    theme: {
      toggleTitle: string;
      dark: string;
      light: string;
      system: string;
    };
    settings: {
      title: string;
    };
    quickActions: {
      label: string;
      title: string;
    };
  };

  masterChat: {
    welcomeTitle: string;
    welcomeDesc: string;
    scanLocalReposBtn: string;
    pickFolderBtn: string;
    quickStartHint: string;
    starterReadonlyTitle: string;
    starterReadonlyPrompt: string;
    starterParallelTitle: string;
    starterParallelPrompt: string;
    starterArchTitle: string;
    starterArchPrompt: string;
    starterOverviewTitle: string;
    starterOverviewPrompt: string;
    roleMaster: string;
    roleSystem: string;
    roleUser: string;
    quoteReply: string;
    quoteReplyTitle: string;
    quoteReplyStripLabel: string;
    clearQuoteTitle: string;
    jumpToQuotedMessage: string;
    streaming: string;
    thinkingDefault: string;
    processing: string;
    loadEarlier: string;
    latestMessages: string;
    nextActionsLabel: string;
    nextActionSendHint: string;
    nextActionFillHint: string;
    dropOverlayTitle: string;
    dropOverlayDesc: string;
    dropUnsupported: string;
    copyCode: string;
    inlineCard: {
      viewProgress: string;
      viewProgressTitle: string;
      viewSummary: string;
      viewDiff: string;
      merge: string;
      mergeConfirmDesc: string;
      verifyNow: string;
      verifyNowTitle: string;
      standbyLabel: string;
      standbyTitle: string;
      openTeamBoardTitle: string;
      quoteTeamTitle: string;
      archived: string;
      archiveTaskTitle: string;
    };
    templates: {
      compactionTitle: string;
      compactionExpand: string;
      compactionCollapse: string;
      reportTeam: string;
      reportTask: string;
      reportError: string;
      reportAttention: string;
      reportDone: string;
      assistantError: string;
      assistantCancelled: string;
      dispatchTeamBadge: string;
      dispatchTasksBadge: string;
      dispatchMixedBadge: string;
      expandDetails: string;
      collapseDetails: string;
    };
  };

  composer: {
    placeholder: string;
    searchModelPlaceholder: string;
    defaultModelLabel: string;
    masterCliTooltip: string;
    workerCliLabel: string;
    workerCliTooltip: string;
    workerCliNotInstalled: string;
    masterPanelTitle: string;
    workerPanelTitle: string;
    masterPillPrefix: string;
    workerPillPrefix: string;
    panelCliLabel: string;
    panelModelLabel: string;
    panelEffortLabel: string;
    panelModeLabel: string;
    mentionProject: string;
    mentionProjectTitle: string;
    slashMenu: string;
    slashMenuTitle: string;
    templatesMenu: string;
    templatesMenuTitle: string;
    attachImageTitle: string;
    newSession: string;
    newSessionTitle: string;
    shortcutHint: string;
    stopTurnTitle: string;
    sendTitle: string;
    paletteSlashHeader: string;
    paletteMentionHeader: string;
    paletteKeyHint: string;
    paletteMentionKeyHint: string;
    mentionFilterAll: string;
    mentionMoreItems: string;
    badgeProject: string;
    badgeTeam: string;
    badgeTask: string;
    mentionGroupProjects: string;
    mentionGroupTeams: string;
    mentionGroupTasks: string;
    removeMentionTitle: string;
    skillSourceUser: string;
    skillSourceWorkspace: string;
    attachments: {
      unsupportedImage: string;
      maxLimit: string;
      removeImage: string;
      processing: string;
      addMore: string;
      lightboxHint: string;
    };
    scanReposTemplate: string;
    templates: {
      header: string;
      searchPlaceholder: string;
      newBtn: string;
      saveDraftBtn: string;
      saveDraftTitle: string;
      filterAll: string;
      filterPinned: string;
      filterBuild: string;
      filterInspect: string;
      filterOps: string;
      filterCustom: string;
      targetProjectLabel: string;
      targetProjectNone: string;
      autoSendBadge: string;
      fillBadge: string;
      customBadge: string;
      pinTitle: string;
      unpinTitle: string;
      editTitle: string;
      deleteTitle: string;
      emptySearch: string;
      emptyPinned: string;
      emptyCustom: string;
      hintSendOrEdit: string;
      hintFill: string;
      footerKeyHint: string;
      formCreateTitle: string;
      formEditTitle: string;
      formNameLabel: string;
      formNamePlaceholder: string;
      formDescLabel: string;
      formDescPlaceholder: string;
      formCategoryLabel: string;
      formPromptLabel: string;
      formPromptPlaceholder: string;
      formNeedsProject: string;
      formAutoSend: string;
      savedToast: string;
      deletedToast: string;
    };
  };

  artifactDrawer: {
    tabSummary: string;
    tabTimeline: string;
    tabSwarm: string;
    tabDiff: string;
    refreshDiff: string;
    copyFullText: string;
    expandWidth: string;
    pinSplit: string;
    unpinSplit: string;
    pinShort: string;
    pinnedShort: string;
    restoreWidth: string;
    openIdeTitle: string;
    openTerminalTitle: string;
    errorPrefix: string;
    waitingPrefix: string;
    livePreview: string;
    finalOutput: string;
    updatedAt: string;
    runningNoSummary: string;
    switchToTimeline: string;
    noSummary: string;
    copyWorkdir: string;
    renameTitleHint: string;
    renameTitlePlaceholder: string;
    deleteTaskTitle: string;
    quoteToMaster: string;
    quoteDiffHint: string;
    directChatPlaceholder: string;
    directChatRunningPlaceholder: string;
    directChatSend: string;
    directChatQueue: string;
    directChatSteer: string;
    directChatQueueTitle: string;
    queuedHeader: string;
    queuedAutoHint: string;
    queuedSteerNow: string;
    queuedSteerNowTitle: string;
    queuedSendNow: string;
    queuedCancelTitle: string;
    queuedAttachmentsCount: string;
    dropImagesHint: string;
    imageOnlyFallback: string;
    switchCliTitle: string;
    handoffContinue: string;
    changes: {
      filesCount: string;
      notGitRepo: string;
      noChanges: string;
      openInIde: string;
      clickToPreview: string;
      statusAdded: string;
      statusModified: string;
      statusDeleted: string;
      statusRenamed: string;
      viewRawPatch: string;
      hideRawPatch: string;
      copyRawPatch: string;
      truncatedNotice: string;
      vsBase: string;
      mergedBranchBadge: string;
      committedDirectBadge: string;
      worktreeCleanedNotice: string;
      noLiveChangesWithHistory: string;
    };
    push: {
      btn: string;
      confirmTitle: string;
      confirmDesc: string;
      confirmOk: string;
    };
    pr: {
      createBtn: string;
      creating: string;
      popoverTitle: string;
      branchRoute: string;
      targetBranchLabel: string;
      titleLabel: string;
      titlePlaceholder: string;
      draftLabel: string;
      confirmBtn: string;
      createdBadge: string;
      updatedBadge: string;
      fallbackBadge: string;
      openInBrowser: string;
      copyUrl: string;
      viewPr: string;
      prMerged: string;
      cleanAndArchive: string;
      updatePrBtn: string;
      updatePrTitle: string;
      updatePrPlaceholder: string;
      updatePrConfirm: string;
    };
    git: {
      mergeIntoBranch: string;
      branchMerged: string;
      moreActions: string;
      localMergeLabel: string;
      localMergeWarn: string;
    };
    timeline: {
      userInstruction: string;
      workerOutput: string;
      turnDone: string;
      copyOutput: string;
      workerStreaming: string;
      workerRunning: string;
      toolSteps: string;
      commandNonZeroExit: string;
      subagentReported: string;
      waitingBackgroundTool: string;
      waitingContinuation: string;
      quietElapsed: string;
      backgroundToolElapsed: string;
      tools: {
        readFile: string;
        writeFile: string;
        editFile: string;
        batchEdit: string;
        runCommand: string;
        grepSearch: string;
        findFiles: string;
        listDir: string;
      };
    };
    swarm: {
      engineAgySwarm: string;
      engineCodexMultiAgent: string;
      engineClaudeSubagents: string;
      refresh: string;
      rosterTitle: string;
      boardTitle: string;
      noBoardNote: string;
      roleCoordinator: string;
      roleWorker: string;
      roleSubagent: string;
      statusRunning: string;
      statusWaiting: string;
      statusCompleted: string;
      statusStopped: string;
      kindBrief: string;
      kindMessage: string;
      kindSystem: string;
      stepsCount: string;
      memberDetailHint: string;
      memberOutputTitle: string;
      memberStepsTitle: string;
      memberEmptyHint: string;
      closeDetail: string;
      backToBoard: string;
      boardTab: string;
      boardEmptyHint: string;
      toolSwarm: string;
      toolPostMessage: string;
      toolReadBoard: string;
      toolSwarmWait: string;
      toolDispatchSubagent: string;
      toolSendMessage: string;
      toolUpdateProgress: string;
      toolSearchWeb: string;
    };
  };

  widgets: {
    common: {
      collapse: string;
      expand: string;
      itemsCount: string;
      empty: string;
      liveSync: string;
      supersededHint: string;
      jumpToLatest: string;
    };
    tasks: {
      title: string;
      subtitle: string;
      empty: string;
      inspect: string;
      archiveAllDone: string;
      sectionTeams: string;
      sectionStandalone: string;
      countWithTeams: string;
      countTeamsOnly: string;
    };
    projects: {
      title: string;
      subtitle: string;
      empty: string;
      activeTasks: string;
      dispatch: string;
      openIde: string;
    };
    repos: {
      title: string;
      subtitle: string;
      empty: string;
      connected: string;
      connectBtn: string;
      connectSelected: string;
      connectAllNew: string;
      filterPlaceholder: string;
      filterEmpty: string;
    };
    sessions: {
      title: string;
      empty: string;
      untitled: string;
      messageCount: string;
      restoreBtn: string;
      restoredToast: string;
    };
    workflow: {
      title: string;
      empty: string;
      hopsLabel: string;
      pauseBtn: string;
      resumeBtn: string;
      cancelBtn: string;
      pausedToast: string;
      resumedToast: string;
      cancelledToast: string;
      statusRunning: string;
      statusVerifying: string;
      statusAwaitingGate: string;
      statusDelivering: string;
      statusPaused: string;
      statusCompleted: string;
      statusCancelled: string;
      stepKindResearch: string;
      stepKindImplement: string;
      stepKindTeamReview: string;
      stepKindVerifyGate: string;
      stepKindDeliver: string;
      stepKindReleaseCheckpoint: string;
      openLinkedTask: string;
      openLinkedTeam: string;
    };
    backlog: {
      title: string;
      empty: string;
      showClosed: string;
      hideClosed: string;
      addBtn: string;
      addPlaceholder: string;
      projectPlaceholder: string;
      saveBtn: string;
      cancelBtn: string;
      statusPending: string;
      statusInProgress: string;
      statusBlocked: string;
      statusDone: string;
      statusCancelled: string;
      priorityP0: string;
      priorityP1: string;
      priorityP2: string;
      commitmentPrefix: string;
      advanceWithMaster: string;
      markDone: string;
      markBlocked: string;
      reopen: string;
      markCancelled: string;
      openLinkedTask: string;
      openLinkedTeam: string;
      createdToast: string;
      updatedToast: string;
      deletedToast: string;
      masterAdvancePrompt: string;
    };
  };

  settings: {
    title: string;
    syncBanner: string;
    tabs: {
      engines: string;
      preferences: string;
      skills: string;
      diagnostics: string;
    };
    preferencesGroups: {
      appearance: string;
      runtime: string;
      orchestration: string;
      tools: string;
    };
    language: {
      label: string;
      desc: string;
      zhCN: string;
      enUS: string;
    };
    theme: {
      label: string;
      desc: string;
      dark: string;
      light: string;
      system: string;
    };
    provider: {
      sectionTitle: string;
      clickToSelect: string;
      defaultBadge: string;
      masterBadge: string;
      workerBadge: string;
      acpFastHint: string;
      cliResumeHint: string;
      masterProvider: string;
      workerProvider: string;
      binaryPath: string;
      statusReady: string;
      statusMissing: string;
      agy: ProviderCopy;
      codex: ProviderCopy;
      claude: ProviderCopy;
    };
    workerMode: {
      label: string;
      turbo: string;
      auto: string;
      turboShort: string;
      turboDesc: string;
      autoShort: string;
      autoDesc: string;
    };
    models: {
      sectionTitle: string;
      refresh: string;
      masterLabel: string;
      masterDefaultAgy: string;
      masterDefault: string;
      workerLabel: string;
      workerDefaultAgy: string;
      workerDefault: string;
      searchOrCustomPlaceholder: string;
      useCustomModel: string;
      effortDefault: string;
      effortTooltip: string;
    };
    notifications: {
      label: string;
      desc: string;
      testBtn: string;
      testSentToast: string;
      testFailedToast: string;
    };
    autoResume: {
      label: string;
      desc: string;
    };
    stallTimeout: {
      label: string;
      unit: string;
    };
    concurrency: {
      label: string;
      autoBadge: string;
      resetAuto: string;
      hint: string;
      hardwareHint: string;
    };
    ide: {
      label: string;
      placeholder: string;
      hint: string;
    };
    terminal: {
      label: string;
      placeholder: string;
      hint: string;
    };
    cliPaths: {
      sectionTitle: string;
      sectionDesc: string;
      autoDetectedPlaceholder: string;
      notDetectedHint: string;
    };
    skills: {
      dirTitle: string;
      dirDesc: string;
      openDirBtn: string;
      reloadBtn: string;
      reloadingBtn: string;
      reloadedToast: string;
      reloadFailedToast: string;
      openDirFailedToast: string;
      customSectionTitle: string;
      customEmptyTitle: string;
      customEmptyHint: string;
      builtinSectionTitle: string;
      builtinSectionHint: string;
      overrideBtn: string;
      overridingBtn: string;
      overrideCreatedToast: string;
      overrideExistsToast: string;
      overrideFailedToast: string;
      targetMaster: string;
      targetWorker: string;
      targetBoth: string;
    };
    diagnostics: {
      logFile: string;
      sectionTitle: string;
      timeWindowLabel: string;
      window24h: string;
      window7d: string;
      window30d: string;
      windowAll: string;
      refreshBtn: string;
      loadingTelemetry: string;
      loadFailed: string;
      totalRuns: string;
      totalTokens: string;
      tokenSplit: string;
      avgDuration: string;
      totalDurationLabel: string;
      mcpCalls: string;
      avgShort: string;
      failureRate: string;
      failureRateShort: string;
      outcomes: string;
      latencyAvgMax: string;
      retriesLabel: string;
      stallsLabel: string;
      validationErrors: string;
      tokensShort: string;
      masterTitle: string;
      workerTitle: string;
      mcpTitle: string;
      turnsCount: string;
      runsCount: string;
      callsCount: string;
      byProviderTitle: string;
      byProviderHint: string;
      mcpBreakdownTitle: string;
      sortBy: string;
      sortCalls: string;
      sortErrors: string;
      sortLatency: string;
      colPlane: string;
      colTool: string;
      colCommand: string;
      colCalls: string;
      colFailRate: string;
      colSlowErrors: string;
      colLatency: string;
      showLess: string;
      showAllTools: string;
      showAllAnomalies: string;
      bundleTitle: string;
      bundleDbTitle: string;
      bundleDbSummary: string;
      bundleTaskStatuses: string;
      bundleRecentLogs: string;
      frontendTitle: string;
      frontendDesc: string;
      clearSessionBtn: string;
      ipcCallsLabel: string;
      slowIpcLabel: string;
      renderPerfLabel: string;
      maxRenderShort: string;
      frontendErrorsLabel: string;
      healthyBadge: string;
      attentionBadge: string;
      ipcTopCommandsTitle: string;
      recentAnomaliesTitle: string;
      noFrontendAnomalies: string;
      anomalySlowIpc: string;
      anomalyIpcError: string;
      anomalySlowRender: string;
      anomalyRenderError: string;
      anomalyRuntimeError: string;
      errorBoundaryTitle: string;
      errorBoundaryRetry: string;
      slowIpcToast: string;
      renderErrorToast: string;
      exportBtn: string;
      exporting: string;
      exportSuccess: string;
      exportFailed: string;
      noRuns: string;
    };
    resetMaster: string;
    resetMasterDesc: string;
    footerSummary: string;
  };

  onboarding: {
    welcomeBadge: string;
    stepIndicator: string;
    skip: string;
    prev: string;
    next: string;
    start: string;
    step1: {
      title: string;
      desc: string;
      recheck: string;
      detected: string;
      noneDetected: string;
    };
    step2: {
      title: string;
      desc: string;
      scanNow: string;
      pickFolder: string;
      selectedCount: string;
    };
    step3: {
      title: string;
      desc: string;
      recommended: string;
    };
    step4: {
      title: string;
      desc: string;
      tipSlash: string;
      tipMention: string;
      tipCompact: string;
    };
    quickstart: {
      ariaLabel: string;
      title: string;
      completedBadge: string;
      subtitle: string;
      nextHintProject: string;
      nextHintEnv: string;
      nextHintCommand: string;
      nextHintReady: string;
      tourBtn: string;
      expandBtn: string;
      collapseBtn: string;
      expandTitle: string;
      collapseTitle: string;
      doneCloseBtn: string;
      dismissBtn: string;
      step1Title: string;
      step1ConnectedCount: string;
      step1DescPrefix: string;
      step1DescToken: string;
      step1DescSuffix: string;
      scanReposBtn: string;
      scanReposPrompt: string;
      pickFolderBtn: string;
      dragDropHint: string;
      step2Title: string;
      detectingCli: string;
      cliReadyCount: string;
      cliNotFound: string;
      cliMissingHint: string;
      openSettingsBtn: string;
      modeAutoDesc: string;
      modeTurboDesc: string;
      modeOtherDesc: string;
      modeAutoBtn: string;
      modeTurboBtn: string;
      step3Title: string;
      step3ActionHint: string;
      step3DescWithProject: string;
      step3DescNoProject: string;
      tplLockedHint: string;
      tplLockedTitle: string;
      tplSendTitle: string;
      tplFillBtn: string;
      tplFillTitle: string;
      tplAuditBadge: string;
      tplAuditTitle: string;
      tplAuditSubWithProject: string;
      tplAuditSubNoProject: string;
      tplAuditPrompt: string;
      tplTeamBadge: string;
      tplTeamTitle: string;
      tplTeamSubWithProject: string;
      tplTeamSubNoProject: string;
      tplTeamPrompt: string;
      tplStatusBadge: string;
      tplStatusTitle: string;
      tplStatusSub: string;
      tplStatusPrompt: string;
      cheatMention: string;
      cheatSkills: string;
      cheatFocus: string;
      cheatCompact: string;
      reopenHint: string;
    };
    tour: {
      ariaLabel: string;
      closeTitle: string;
      fallbackHint: string;
      stepListAria: string;
      stepAria: string;
      skipBtn: string;
      prevBtn: string;
      nextBtn: string;
      completeBtn: string;
      keyboardHint: string;
      steps: {
        tasks: { tag: string; title: string; description: string; tip: string };
        projects: { tag: string; title: string; description: string; tip: string };
        composer: { tag: string; title: string; description: string; tip: string };
        canvas: { tag: string; title: string; description: string; tip: string };
      };
    };
  };

  approval: {
    bannerTitle: string;
    questionBannerTitle: string;
    queueCount: string;
    prevItem: string;
    nextItem: string;
    inspectTask: string;
    kindCommand: string;
    kindFileEdit: string;
    kindPermissions: string;
    kindTool: string;
    kindQuestion: string;
    modeAuto: string;
    modeTurbo: string;
    multiSelectHint: string;
    otherPlaceholder: string;
    allowOnce: string;
    allowTask: string;
    submitAnswer: string;
    cancelQuestion: string;
    deny: string;
    toastAllowedOnce: string;
    toastAllowedTask: string;
    toastAnswered: string;
    toastDenied: string;
    workflowGateBannerTitle: string;
    kindWorkflowGate: string;
    gateIrreversibleBadge: string;
    gateTargetVersionLabel: string;
    gateSummaryLabel: string;
    gatePrepareStepsLabel: string;
    gateVerificationReceiptsLabel: string;
    gateDryRunArtifactsLabel: string;
    gateCommitCommandLabel: string;
    gateApproveContinue: string;
    gateEditContinue: string;
    gateCancelStop: string;
    gateEditParamsTitle: string;
    gateEditParamsPlaceholder: string;
    gateEditInvalidJson: string;
    gateSubmitEdited: string;
    gateBackToSummary: string;
    toastGateApproved: string;
    toastGateEdited: string;
    toastGateCancelled: string;
  };

  team: {
    topBarCapsule: string;
    drawerTitle: string;
    empty: string;
    rounds: string;
    statusActive: string;
    statusPaused: string;
    statusCompleted: string;
    statusDisbanded: string;
    membersTitle: string;
    boardTitle: string;
    noMessages: string;
    artifactToggle: string;
    inputPlaceholder: string;
    send: string;
    dropImagesHint: string;
    imageOnlyFallback: string;
    disband: string;
    disbandConfirmTitle: string;
    disbandConfirmDesc: string;
    cleanupCompleted: string;
    cleanupCompletedTitle: string;
    mentionHint: string;
    openBoard: string;
    resume: string;
    resumedToast: string;
    restore: string;
    restoreTitle: string;
    restoredToast: string;
    disbandedFooterHint: string;
    tabActive: string;
    tabDisbanded: string;
    emptyActive: string;
    emptyDisbanded: string;
    searchPlaceholder: string;
    searchNoMatch: string;
    loadMoreDisbanded: string;
    loadingDisbanded: string;
    loadingTeamDetail: string;
    backToBoard: string;
  };

  filePreview: {
    title: string;
    loading: string;
    copyPath: string;
    copyPathTitle: string;
    copyContent: string;
    expandWidth: string;
    restoreWidth: string;
    truncatedBanner: string;
    errorTitle: string;
    openInIdeFallback: string;
    linesCount: string;
    viewRendered: string;
    viewSource: string;
    clickToPreview: string;
    imageLoading: string;
    imageLoadFailed: string;
    imageMissingBaseDir: string;
    imageLightboxHint: string;
  };

  updater: {
    sectionTitle: string;
    sectionDesc: string;
    checkBtn: string;
    recheckBtn: string;
    downloadBtn: string;
    retryDownloadBtn: string;
    relaunchBtn: string;
    relaunchAnywayBtn: string;
    retryRelaunchBtn: string;
    relaunchingBtn: string;
    laterBtn: string;
    badgeAvailable: string;
    badgeChecking: string;
    badgeDownloading: string;
    badgeDownloadingPct: string;
    badgeReady: string;
    badgeRelaunching: string;
    badgeError: string;
    popoverTitle: string;
    downloadingDetail: string;
    checkErrorTitle: string;
    downloadErrorTitle: string;
    relaunchErrorTitle: string;
    statusChecking: string;
    statusUpToDate: string;
    statusAvailable: string;
    statusReady: string;
    statusError: string;
    statusDownloadError: string;
    statusRelaunchError: string;
    runningTasksWarning: string;
  };

  autonomy: {
    sectionTitle: string;
    dualAxisHint: string;
    levelLabel: string;
    levelSupervised: string;
    levelSupervisedDesc: string;
    levelMilestone: string;
    levelMilestoneDesc: string;
    levelHandsFree: string;
    levelHandsFreeDesc: string;
    maxVerifyRetriesLabel: string;
    maxVerifyRetriesHint: string;
    maxOrchestratorHopsLabel: string;
    maxOrchestratorHopsHint: string;
    autoSettleStalledLabel: string;
    autoSettleStalledDesc: string;
    levelSwitchedToast: string;
    pillPrefix: string;
    composerTooltip: string;
    topBarTooltip: string;
    project: {
      sectionTitle: string;
      selectProjectLabel: string;
      configureBtn: string;
      verifyCommandLabel: string;
      verifyCommandPlaceholder: string;
      autoDetectBtn: string;
      detectingBtn: string;
      detectedToast: string;
      detectNotFoundToast: string;
      deliveryPolicyLabel: string;
      policyKeepWorktree: string;
      policyCreateDraftPr: string;
      policyCreateReadyPr: string;
      policyLocalMergeCleanup: string;
      autonomyOverrideLabel: string;
      overrideInheritGlobal: string;
      savedToast: string;
      runbooksTitle: string;
      discoverRunbooksBtn: string;
      discoveringRunbooksBtn: string;
      noRunbooksHint: string;
      runbookPrepareCount: string;
      runbookCommitPreview: string;
      runbookAuthorizedBadge: string;
      runbookUnauthorizedBadge: string;
      authorizeBtn: string;
      revokeBtn: string;
      runBtn: string;
      runningBtn: string;
      authorizedToast: string;
      revokedToast: string;
      runStartedToast: string;
    };
  };

  verification: {
    passedBadge: string;
    failedBadge: string;
    notVerifiedBadge: string;
    runningBadge: string;
    hashMatchedHint: string;
    exitCodeLabel: string;
    reverifyBtn: string;
    verifyNowBtn: string;
    showFailureLog: string;
    hideFailureLog: string;
    runSuccessToast: string;
    runFailedToast: string;
  };

  ci: {
    passingBadge: string;
    pendingBadge: string;
    failingBadge: string;
    unknownBadge: string;
    checksSummary: string;
    failedChecksLabel: string;
    autoHealTriggered: string;
    blockedDirty: string;
    blockedShared: string;
    blockedExhausted: string;
    blockedSupervised: string;
    blockedHeadMismatch: string;
    blockedTeamNotResumable: string;
    blockedLogDegraded: string;
    blockedReadOnlyGeneric: string;
    showFailureLog: string;
    hideFailureLog: string;
  };

  delivery: {
    mergeAndCleanupBtn: string;
    mergeAndCleanupTitle: string;
    mergeAndCleanupDesc: string;
    createPrBtn: string;
    deliveringBtn: string;
    mergedAndCleanedToast: string;
    mergedOnlyToast: string;
    downgradedNotice: string;
  };

  attentionInbox: {
    title: string;
    subtitle: string;
    refreshTitle: string;
    tabAll: string;
    tabApprovals: string;
    tabVerification: string;
    tabDelivery: string;
    sectionApprovals: string;
    sectionVerification: string;
    sectionDelivery: string;
    emptyAllTitle: string;
    emptyAllDesc: string;
    emptyCategoryDesc: string;
    badgeApproval: string;
    badgeQuestion: string;
    badgeWorkflowGate: string;
    badgeVerifyExhausted: string;
    badgeReadyDelivery: string;
    verifiedPassedTag: string;
    verifiedFailedTag: string;
    unverifiedTag: string;
    diffSummary: string;
    exitCodeLabel: string;
    actionAllowOnce: string;
    actionAllowTask: string;
    actionDeny: string;
    actionInspectTask: string;
    actionInspectDiff: string;
    actionOpenTeam: string;
    actionReverify: string;
    actionVerifyNow: string;
    actionResumeFix: string;
    actionMergeAndCleanup: string;
    actionArchive: string;
    actionQuoteToMaster: string;
    expandDetails: string;
    collapseDetails: string;
    pinDrawerTitle: string;
    unpinDrawerTitle: string;
  };

  archiveSafety: {
    badges: {
      safeToArchive: string;
      activeWorkflow: string;
      pendingContinuation: string;
      unmergedWorktree: string;
      openPr: string;
      pendingAcceptance: string;
    };
    safeToArchiveTooltip: string;
    archiveBtnSafeTitle: string;
    archiveBtnRiskTitle: string;
    taskReasons: {
      activeWorkflow: string;
      pendingContinuation: string;
      waitingInput: string;
      standby: string;
      runningOrQueued: string;
      unmergedWorktree: string;
      openPr: string;
      unreviewedChanges: string;
    };
    teamReasons: {
      activeWorkflow: string;
      pendingContinuation: string;
      activeMembers: string;
      waitingInputMembers: string;
      standbyMembers: string;
      unmergedWorktree: string;
      openPr: string;
      unreviewedChanges: string;
    };
    singleTaskConfirmTitleProtected: string;
    singleTaskConfirmTitleHighRisk: string;
    singleTaskConfirmDesc: string;
    singleTaskConfirmOk: string;
    singleTaskBlockedToast: string;
    batchTaskSkippedToast: string;
    batchTaskAllSkippedToast: string;
    batchTaskBtnWithSkipped: string;
    batchTaskProtectedHint: string;
    singleTeamConfirmTitleHighRisk: string;
    singleTeamConfirmDesc: string;
    singleTeamConfirmOk: string;
    singleTeamBlockedToast: string;
    batchTeamCleanedToast: string;
    batchTeamSkippedToast: string;
    batchTeamAllSkippedToast: string;
    batchTeamBtnWithSkipped: string;
    batchTeamProtectedHint: string;
  };

  quickActions: {
    dialogLabel: string;
    searchPlaceholder: string;
    tabAll: string;
    tabAttention: string;
    tabTemplates: string;
    tabWorkspace: string;
    tabTasks: string;
    tabTeams: string;
    tabProjects: string;
    sectionAttention: string;
    sectionTemplates: string;
    sectionWorkspace: string;
    sectionTasks: string;
    sectionTeams: string;
    sectionProjects: string;
    moreCount: string;
    emptyTitle: string;
    emptyDesc: string;
    footerHint: string;
    actionSendNow: string;
    actionFillEdit: string;
    actionApprove: string;
    actionInspect: string;
    actionDiff: string;
    actionVerify: string;
    actionStop: string;
    actionResume: string;
    actionRetry: string;
    actionOpenIde: string;
    actionOpenTerminal: string;
    actionProjectSettings: string;
    actionOpenTeam: string;
  };
}

/**
 * Recursively computes all valid dot-separated leaf keys of a nested dictionary.
 */
export type DotPath<T, Prefix extends string = ""> = T extends string
  ? Prefix
  : {
      [K in keyof T & string]: DotPath<
        T[K],
        Prefix extends "" ? K : `${Prefix}.${K}`
      >;
    }[keyof T & string];

export type TranslationKey = DotPath<TranslationDict>;

/**
 * Looks up the leaf type at a dot-separated path.
 */
export type LeafValueAt<T, P extends string> =
  P extends `${infer Head}.${infer Rest}`
    ? Head extends keyof T
      ? LeafValueAt<T[Head], Rest>
      : never
    : P extends keyof T
      ? T[P]
      : never;

/**
 * Extracts all `{var}` placeholder names from a template string literal.
 */
export type ExtractPlaceholders<S extends string> =
  S extends `${string}{${infer Param}}${infer Rest}`
    ? Param | ExtractPlaceholders<Rest>
    : never;

/**
 * Maps a template string literal to its required interpolation object shape.
 */
export type VarsForTemplate<S extends string> =
  [ExtractPlaceholders<S>] extends [never]
    ? Record<string, never>
    : Record<ExtractPlaceholders<S>, string | number>;

export type InterpolationValues = Record<
  string,
  string | number | boolean | null | undefined
>;

type IsUnion<T, U = T> = T extends unknown
  ? [U] extends [T]
    ? false
    : true
  : never;

/**
 * Strongly typed translate function:
 * - Literal keys with `{var}` placeholders enforce passing every placeholder key.
 * - Literal keys without placeholders make `vars` optional.
 * - Dynamic `TranslationKey` variables accept optional `InterpolationValues`.
 */
export interface TranslateFn<TSchema extends TranslationDict = TranslationDict> {
  <K extends TranslationKey>(
    key: K,
    ...args: IsUnion<K> extends true
      ? [vars?: InterpolationValues]
      : LeafValueAt<TSchema, K> extends infer TVal
        ? TVal extends string
          ? [ExtractPlaceholders<TVal>] extends [never]
            ? [vars?: InterpolationValues]
            : [vars: Record<ExtractPlaceholders<TVal>, string | number>]
          : [vars?: InterpolationValues]
        : [vars?: InterpolationValues]
  ): string;
}

export interface I18nContextValue<
  TSchema extends TranslationDict = TranslationDict,
> {
  locale: Locale;
  setLocale: (locale: Locale | string) => void;
  t: TranslateFn<TSchema>;
  formatRelativeTime: (timestampMs: number, overrideLocale?: Locale) => string;
  locales: readonly LocaleOption[];
}
