import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import { ThemeProvider } from "../theme";
import {
  AutonomySettingsSection,
  clampOrchestratorHops,
  clampVerifyRetries,
} from "../components/settings/AutonomySettingsSection";
import { ProjectAutonomySection } from "../components/settings/ProjectAutonomySection";
import { PreferencesTab } from "../components/settings/PreferencesTab";
import { appStoreActions, DEFAULT_SETTINGS } from "../store/appStore";
import type { Project, ProjectRunbook } from "../types";

const SAMPLE_PROJECT: Project = {
  id: "proj-autonomy-1",
  name: "agent-teams",
  path: "/workspace/agent-teams",
  description: "Chief of Staff console",
  defaultMode: "turbo",
  initScript: null,
  defaultInstructions: "",
  verifyCommand: "pnpm test && cargo test",
  deliveryPolicy: "create_draft_pr",
  autonomyOverride: "hands_free",
  createdAt: 1_700_000_000_000,
};

const SAMPLE_RUNBOOKS: ProjectRunbook[] = [
  {
    id: "rb-1",
    projectId: SAMPLE_PROJECT.id,
    name: "Release Desktop v0.2",
    description: "Sync versions, verify gate, dry-run, then tag release",
    prepareSteps: [
      { name: "Bump version", command: "node scripts/bump.mjs", description: "" },
      { name: "Dry run", command: "pnpm run release:local:dry-run", description: "" },
    ],
    commitStep: {
      name: "Create Tag & Publish",
      command: "pnpm run release:local -- --create-tag",
      description: "Publishes signed release",
      irreversible: true,
    },
    authorizedByUser: true,
    authorizedAt: 1_700_000_001_000,
    sourcePath: ".baton/runbooks.json",
    createdAt: 1_700_000_000_000,
    updatedAt: 1_700_000_001_000,
  },
  {
    id: "rb-2",
    projectId: SAMPLE_PROJECT.id,
    name: "Deploy Production",
    description: "Pending user authorization",
    prepareSteps: [],
    commitStep: {
      name: "Deploy",
      command: "./scripts/deploy-prod.sh",
      description: "",
      irreversible: true,
    },
    authorizedByUser: false,
    authorizedAt: null,
    sourcePath: ".baton/runbooks.json",
    createdAt: 1_700_000_000_000,
    updatedAt: 1_700_000_000_000,
  },
];

describe("AutonomySettingsSection & clamping helpers", () => {
  it("clamps verify retries (0..5) and orchestrator hops (1..12) safely", () => {
    expect(clampVerifyRetries(-3)).toBe(0);
    expect(clampVerifyRetries(0)).toBe(0);
    expect(clampVerifyRetries(2.6)).toBe(3);
    expect(clampVerifyRetries(99)).toBe(5);
    expect(clampVerifyRetries(Number.NaN)).toBe(2);

    expect(clampOrchestratorHops(0)).toBe(1);
    expect(clampOrchestratorHops(-5)).toBe(1);
    expect(clampOrchestratorHops(6)).toBe(6);
    expect(clampOrchestratorHops(50)).toBe(12);
    expect(clampOrchestratorHops(Number.NaN)).toBe(5);
  });

  it("renders global autonomy levels, retry/hop inputs, and stalled-tool toggle in both locales and densities", () => {
    const htmlZh = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "zh-CN",
        children: React.createElement(AutonomySettingsSection, {
          defaultAutonomyLevel: "milestone",
          maxAutoVerifyRetries: 2,
          maxAutoOrchestratorHops: 5,
          autoSettleStalledTools: true,
          density: "full",
          onChangeAutonomyLevel: () => {},
          onChangeMaxAutoVerifyRetries: () => {},
          onChangeMaxAutoOrchestratorHops: () => {},
          onChangeAutoSettleStalledTools: () => {},
        }),
      })
    );

    expect(htmlZh).toContain('data-density="full"');
    expect(htmlZh).toContain("步步确认");
    expect(htmlZh).toContain("里程碑");
    expect(htmlZh).toContain("自动收尾");
    expect(htmlZh).toContain("孤儿后台命令安全自动收尾");
    expect(htmlZh).toContain('aria-checked="true"');
    // Zero internal MCP tool / JSON field leaks
    expect(htmlZh).not.toContain("default_autonomy_level");
    expect(htmlZh).not.toContain("max_auto_verify_retries");

    const htmlEnCompact = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(AutonomySettingsSection, {
          defaultAutonomyLevel: "hands_free",
          maxAutoVerifyRetries: 3,
          maxAutoOrchestratorHops: 8,
          autoSettleStalledTools: false,
          density: "compact",
          onChangeAutonomyLevel: () => {},
          onChangeMaxAutoVerifyRetries: () => {},
          onChangeMaxAutoOrchestratorHops: () => {},
          onChangeAutoSettleStalledTools: () => {},
        }),
      })
    );

    expect(htmlEnCompact).toContain('data-density="compact"');
    expect(htmlEnCompact).toContain("Supervised");
    expect(htmlEnCompact).toContain("Milestone");
    expect(htmlEnCompact).toContain("Hands-Free");
    expect(htmlEnCompact).toContain(
      "Permission governs inside sandbox; Autonomy governs across stages"
    );
  });
});

describe("ProjectAutonomySection & PreferencesTab reuse", () => {
  it("renders verify command, auto-detect, delivery policy, autonomy override, and runbook authorize/run controls", () => {
    const html = renderToStaticMarkup(
      React.createElement(I18nProvider, {
        initialLocale: "en-US",
        children: React.createElement(ProjectAutonomySection, {
          project: SAMPLE_PROJECT,
          globalAutonomyLevel: "milestone",
          density: "compact",
          initialRunbooks: SAMPLE_RUNBOOKS,
        }),
      })
    );

    expect(html).toContain('data-density="compact"');
    expect(html).toContain('value="pnpm test &amp;&amp; cargo test"');
    expect(html).toContain("Auto-Detect");
    expect(html).toContain("Create Draft PR after verification");
    expect(html).toContain("Inherit global (Milestone)");
    expect(html).toContain("Release Desktop v0.2");
    expect(html).toContain("Authorized");
    expect(html).toContain("Revoke");
    expect(html).toContain("Deploy Production");
    expect(html).toContain("Pending Authorization");
    expect(html).toContain("Authorize");
    // Unauthorized runbook row must disable its Run button
    const rb2Slice = html.slice(html.indexOf('data-testid="runbook-row-rb-2"'));
    expect(rb2Slice).toContain("disabled");
  });

  it("reuses AutonomySettingsSection and ProjectAutonomySection inside PreferencesTab", () => {
    appStoreActions.setProjects([SAMPLE_PROJECT]);
    try {
      const html = renderToStaticMarkup(
        React.createElement(ThemeProvider, {
          children: React.createElement(I18nProvider, {
            initialLocale: "zh-CN",
            children: React.createElement(PreferencesTab, {
              form: { ...DEFAULT_SETTINGS, defaultAutonomyLevel: "milestone" },
              onPatchForm: () => {},
            }),
          }),
        })
      );

      expect(html).toContain('data-testid="autonomy-settings-section"');
      expect(html).toContain('data-testid="project-autonomy-section"');
      expect(html).toContain("编排自治策略");
      expect(html).toContain("项目门禁与交付策略");
    } finally {
      appStoreActions.resetStore();
    }
  });
});
