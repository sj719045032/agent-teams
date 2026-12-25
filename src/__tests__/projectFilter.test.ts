import { describe, expect, it } from "vitest";
import type { Project } from "../types";
import { filterProjects } from "../utils/projectFilter";

const sampleProjects: Project[] = [
  {
    id: "p1",
    name: "agent-teams",
    path: "/Users/dev/workspace/agent-teams",
    description: "Multi-agent chief-of-staff desktop app",
    defaultMode: "accept-edits",
    initScript: "",
    defaultInstructions: "",
    createdAt: 1,
  },
  {
    id: "p2",
    name: "BillingService",
    path: "/srv/repos/stripe-billing-api",
    description: "Invoice & webhook processor",
    defaultMode: "plan",
    initScript: "",
    defaultInstructions: "",
    createdAt: 2,
  },
  {
    id: "p3",
    name: "docs-site",
    path: "/Users/dev/notes/public-docs",
    description: "",
    defaultMode: "auto",
    initScript: "",
    defaultInstructions: "",
    createdAt: 3,
  },
];

describe("filterProjects", () => {
  it("returns all projects when query is empty or whitespace", () => {
    expect(filterProjects(sampleProjects, "")).toEqual(sampleProjects);
    expect(filterProjects(sampleProjects, "   ")).toEqual(sampleProjects);
  });

  it("matches case-insensitively on project name", () => {
    expect(filterProjects(sampleProjects, "BILLING").map((p) => p.id)).toEqual([
      "p2",
    ]);
  });

  it("matches case-insensitively on project path", () => {
    expect(filterProjects(sampleProjects, "stripe-billing").map((p) => p.id)).toEqual([
      "p2",
    ]);
    expect(filterProjects(sampleProjects, "/USERS/DEV/").map((p) => p.id)).toEqual([
      "p1",
      "p3",
    ]);
  });

  it("matches case-insensitively on optional description", () => {
    expect(filterProjects(sampleProjects, "Chief-Of-Staff").map((p) => p.id)).toEqual([
      "p1",
    ]);
  });

  it("returns empty array when nothing matches", () => {
    expect(filterProjects(sampleProjects, "nonexistent-repo")).toEqual([]);
  });
});
