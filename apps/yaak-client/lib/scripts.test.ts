import { describe, expect, test, vi } from "vite-plus/test";

// scripts.ts imports ./rpc, which pulls in the Tauri platform singleton at
// import time; these tests only exercise the pure helpers.
vi.mock("./rpc", () => ({ rpc: vi.fn(async () => ({})) }));

const { GLOBAL_SCRIPTS_SLOT, mergeRunResults, sanitizeScripts, scriptsStorageKey } =
  await import("./scripts");
import type { PharagoScript } from "./scripts";

describe("scriptsStorageKey", () => {
  test("keys the global slot and workspace slots apart", () => {
    expect(scriptsStorageKey(GLOBAL_SCRIPTS_SLOT)).toEqual("pharago_scripts::global");
    expect(scriptsStorageKey("wk_1")).toEqual("pharago_scripts::wk_1");
  });
});

describe("sanitizeScripts", () => {
  test("keeps well-formed scripts and drops malformed entries", () => {
    const scripts = sanitizeScripts([
      { id: "s1", name: "Epoch", enabled: true, code: "x = 1" },
      { id: "s2", name: "", enabled: false, code: "" },
      { id: "", name: "no id", code: "x" },
      { name: "no id field", code: "x" },
      null,
      "junk",
      { id: "s3", code: "x" }, // missing name/enabled get defaults
    ]);
    expect(scripts).toEqual([
      { id: "s1", name: "Epoch", enabled: true, code: "x = 1" },
      { id: "s2", name: "Untitled script", enabled: false, code: "" },
      { id: "s3", name: "Untitled script", enabled: false, code: "x" },
    ]);
  });

  test("non-array input becomes an empty list", () => {
    expect(sanitizeScripts(null)).toEqual([]);
    expect(sanitizeScripts("nope")).toEqual([]);
    expect(sanitizeScripts({ id: "s1" })).toEqual([]);
  });
});

describe("mergeRunResults", () => {
  const epoch: PharagoScript = { id: "s1", name: "Epoch", enabled: true, code: "" };

  test("merges annotations and sections and prefixes console with the script name", () => {
    const merged = mergeRunResults([
      {
        script: epoch,
        result: {
          contributionsJson: JSON.stringify({
            annotations: [{ path: "created_at", text: "iso", tone: "info" }],
            sections: [{ title: "S", lines: ["a"], severity: "info" }],
          }),
          console: ["hello", "world"],
          error: null,
          durationMs: 3,
        },
      },
      {
        script: { id: "s2", name: "Other", enabled: true, code: "" },
        result: {
          contributionsJson: JSON.stringify({
            annotations: [{ path: "x", text: "y", tone: "warning" }],
            sections: [],
          }),
          console: [],
          error: null,
          durationMs: 4,
        },
      },
    ]);
    expect(merged.contributions.annotations).toHaveLength(2);
    expect(merged.contributions.sections.map((s) => s.title)).toEqual(["S"]);
    expect(merged.console).toEqual(["[Epoch] hello", "[Epoch] world"]);
    expect(merged.errors).toEqual([]);
    expect(merged.durationMs).toEqual(7);
  });

  test("a failing script contributes an error and no contributions", () => {
    const merged = mergeRunResults([
      {
        script: epoch,
        result: {
          contributionsJson: "{}",
          console: ["before boom"],
          error: "runtime: boom",
          durationMs: 1,
        },
      },
    ]);
    expect(merged.errors).toEqual(["Epoch: runtime: boom"]);
    expect(merged.contributions.annotations).toEqual([]);
    expect(merged.console).toEqual(["[Epoch] before boom"]);
  });

  test("malformed contributions JSON is ignored, not thrown", () => {
    const merged = mergeRunResults([
      {
        script: epoch,
        result: { contributionsJson: "not json{", console: [], error: null, durationMs: 0 },
      },
    ]);
    expect(merged.contributions.annotations).toEqual([]);
    expect(merged.errors).toEqual([]);
  });
});
