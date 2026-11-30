import { describe, expect, it } from "vitest";
import { applyFilter, countByState, enginesIn, filterFromSearch, filterToSearch, sortSessions } from "./filters";
import type { Session } from "./types";

const s = (id: string, state: Session["state"], engine: Session["engine"], createdMs: number): Session => ({
  id,
  team: "t",
  pool: "p",
  engine,
  protocol: "playwright",
  state,
  createdMs,
  artifacts: [],
});

const list = [
  s("a", "done", "chromium", 1),
  s("b", "running", "firefox", 2),
  s("c", "failed", "android", 3),
  s("d", "queued", "chromium", 4),
  s("e", "running", "chromium", 5),
];

describe("filters", () => {
  it("reads and writes the URL query", () => {
    expect(filterFromSearch("?state=running&engine=ios")).toEqual({ state: "running", engine: "ios" });
    expect(filterFromSearch("?state=bogus")).toEqual({ state: "all", engine: "all" });
    expect(filterFromSearch("")).toEqual({ state: "all", engine: "all" });
    expect(filterToSearch({ state: "failed", engine: "all" })).toBe("?state=failed");
    expect(filterToSearch({ state: "all", engine: "all" })).toBe("");
  });

  it("round-trips", () => {
    const f = { state: "queued", engine: "webkit" } as const;
    expect(filterFromSearch(filterToSearch(f))).toEqual(f);
  });

  it("filters by state and engine together", () => {
    expect(applyFilter(list, { state: "all", engine: "all" })).toHaveLength(5);
    expect(applyFilter(list, { state: "running", engine: "all" }).map((x) => x.id)).toEqual(["b", "e"]);
    expect(applyFilter(list, { state: "running", engine: "chromium" }).map((x) => x.id)).toEqual(["e"]);
    expect(applyFilter(list, { state: "all", engine: "ios" })).toEqual([]);
  });

  it("puts live sessions first, newest first within a group", () => {
    expect(sortSessions(list).map((x) => x.id)).toEqual(["e", "b", "d", "c", "a"]);
  });

  it("does not mutate the input when sorting", () => {
    const copy = [...list];
    sortSessions(list);
    expect(list).toEqual(copy);
  });

  it("counts by state and lists engines in a stable order", () => {
    expect(countByState(list)).toEqual({ queued: 1, running: 2, finishing: 0, done: 1, failed: 1 });
    expect(enginesIn(list)).toEqual(["chromium", "firefox", "android"]);
  });
});
