export type Locale = "zh-CN" | "en-US";

export interface LocaleOption {
  value: Locale;
  label: string;
  nativeLabel: string;
  shortLabel: string;
}

export interface SlashCommandCopy {
  label: string;
  desc: string;
  template: string;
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
    errorBoundary: {
      defaultTitle: string;
      defaultMessage: string;
      retryRender: string;
      mermaidFailed: string;
      mermaidRendering: string;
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
      emptyTitle: string;
      emptyDesc: string;
      activeCount: string;
      scanRepos: string;
      pickFolder: string;
      viewDiff: string;
      openIde: string;
      openTerminal: string;
      removeProject: string;
    };
    compact: {
      expand: string;
      expandTitle: string;
      collapseTitle: string;
    };
    settings: {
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
      archived: string;
      archiveTaskTitle: string;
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
    attachImageTitle: string;
    newSession: string;
    newSessionTitle: string;
    shortcutHint: string;
    stopTurnTitle: string;
    sendTitle: string;
    paletteSlashHeader: string;
    paletteMentionHeader: string;
    paletteKeyHint: string;
    badgeProject: string;
    badgeTask: string;
    attachments: {
      unsupportedImage: string;
      maxLimit: string;
      removeImage: string;
      processing: string;
      addMore: string;
      lightboxHint: string;
    };
    slash: {
      add: SlashCommandCopy;
      config: SlashCommandCopy;
      status: SlashCommandCopy;
      fix: SlashCommandCopy;
      plan: SlashCommandCopy;
      review: SlashCommandCopy;
      merge: SlashCommandCopy;
      clean: SlashCommandCopy;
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
    deleteTaskTitle: string;
    quoteToMaster: string;
    quoteDiffHint: string;
    switchCliTitle: string;
    handoffContinue: string;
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
    };
  };

  diffDrawer: {
    title: string;
    workspaceChanges: string;
    latestCommitHead: string;
    changedFiles: string;
    allChanges: string;
    notGitRepo: string;
    noChanges: string;
    noDiffContent: string;
    wrapLines: string;
    wrapLinesTitle: string;
    unifiedView: string;
    splitView: string;
    copyPath: string;
    copyPathTitle: string;
    copyDiff: string;
    copyDiffTitle: string;
    truncatedNotice: string;
    binaryFile: string;
    emptyOrRenamed: string;
    branchLabel: string;
    commitLabel: string;
    quoteProjectDiff: string;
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
      viewDiff: string;
      openIde: string;
      openTerminal: string;
    };
    settings: {
      title: string;
      subtitle: string;
      workerMode: string;
      masterModel: string;
      workerModel: string;
      provider: string;
      language: string;
      ideCommand: string;
      stallTimeout: string;
      notifications: string;
      enabled: string;
      disabled: string;
      openFullSettings: string;
    };
    diff: {
      title: string;
      subtitle: string;
      branch: string;
      openFullDiff: string;
      noChanges: string;
      moreFiles: string;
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
    gitLog: {
      title: string;
      subtitle: string;
      empty: string;
      viewCommitDiff: string;
      copyHash: string;
      authorAndTime: string;
    };
  };

  settings: {
    title: string;
    syncBanner: string;
    tabs: {
      engines: string;
      preferences: string;
      diagnostics: string;
    };
    language: {
      label: string;
      desc: string;
      zhCN: string;
      enUS: string;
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
      acceptEdits: string;
      plan: string;
      turboShort: string;
      turboDesc: string;
      autoShort: string;
      autoDesc: string;
      acceptEditsShort: string;
      acceptEditsDesc: string;
      planShort: string;
      planDesc: string;
    };
    models: {
      sectionTitle: string;
      refresh: string;
      masterLabel: string;
      masterDefault: string;
      workerLabel: string;
      workerDefault: string;
      searchOrCustomPlaceholder: string;
      useCustomModel: string;
      effortDefault: string;
      effortTooltip: string;
    };
    notifications: {
      label: string;
      desc: string;
    };
    stallTimeout: {
      label: string;
      unit: string;
    };
    concurrency: {
      label: string;
      hint: string;
    };
    ide: {
      label: string;
      placeholder: string;
    };
    diagnostics: {
      logFile: string;
      sectionTitle: string;
      totalRuns: string;
      totalTokens: string;
      avgDuration: string;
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
    disband: string;
    disbandConfirmTitle: string;
    disbandConfirmDesc: string;
    mentionHint: string;
    openBoard: string;
    tabActive: string;
    tabDisbanded: string;
    emptyActive: string;
    emptyDisbanded: string;
    searchPlaceholder: string;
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
