import { beforeEach, describe, expect, test, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  getKeyValueRaw: vi.fn<() => unknown>(),
}));

// The module under test pulls in lib/serverExecution's host-bound graph; stub
// it like serverExecution.test.ts does so the module stays loadable.
vi.mock("@yaakapp-internal/platform", () => ({ platform: {} }));
vi.mock("@yaakapp-internal/models", () => ({
  createWorkspaceModel: vi.fn(),
  foldersAtom: {},
  workspacesAtom: {},
}));
vi.mock("../lib/appInfo", () => ({ appInfo: { appDataDir: "/tmp/app" } }));
vi.mock("../lib/defaultHeaders", () => ({ defaultHeaders: [] }));
vi.mock("../lib/rpc", () => ({ rpc: vi.fn() }));
vi.mock("../lib/toast", () => ({ showToast: vi.fn() }));
vi.mock("../hooks/useRenderTemplate", () => ({ renderTemplate: vi.fn() }));
vi.mock("./useKeyValue", () => ({ useKeyValue: () => ({ value: undefined }) }));
vi.mock("../lib/keyValueStore", () => ({
  // Same shape as the real helper: parse the stored JSON or fall back
  extractKeyValueOrFallback: (kv: { value: string } | null, fallback: unknown) => {
    if (kv == null) return fallback;
    try {
      return JSON.parse(kv.value);
    } catch {
      return fallback;
    }
  },
  getKeyValueRaw: mocks.getKeyValueRaw,
  setKeyValue: vi.fn(),
}));

import {
  getServerExecutionSettings,
  sanitizeServerExecSettings,
} from "./useServerExecutionSettings";

const VALID_USER = { id: "us_1", email: "a@b.c", role: "admin" };

beforeEach(() => {
  mocks.getKeyValueRaw.mockReset();
});

describe("sanitizeServerExecSettings", () => {
  test("keeps a well-formed runnerUser", () => {
    const sanitized = sanitizeServerExecSettings({
      runOnServer: true,
      runnerUrl: "http://runner:1",
      runnerToken: "tok",
      runnerUser: VALID_USER,
    });
    expect(sanitized.runnerUser).toEqual(VALID_USER);
    expect(sanitized.runnerToken).toBe("tok");
    expect(sanitized.runOnServer).toBe(true);
  });

  test("drops malformed runnerUser shapes", () => {
    for (const bad of [
      undefined,
      null,
      "us_1",
      {},
      { id: "us_1", email: "a@b.c" }, // missing role
      { id: "", email: "a@b.c", role: "admin" }, // empty id
    ]) {
      expect(sanitizeServerExecSettings({ runnerUser: bad as never }).runnerUser).toBeUndefined();
    }
  });

  test("runnerToken logic is unchanged and runnerUrl falls back", () => {
    const sanitized = sanitizeServerExecSettings({ runnerUrl: "  ", runnerToken: "" });
    expect(sanitized.runnerUrl).toBe("http://127.0.0.1:24080");
    expect(sanitized.runnerToken).toBeUndefined();
    expect(sanitizeServerExecSettings({}).runOnServer).toBe(false);
  });
});

describe("getServerExecutionSettings", () => {
  test("sanitizes what is persisted in the KeyValue", () => {
    mocks.getKeyValueRaw.mockReturnValue({
      value: JSON.stringify({ runnerUrl: "http://runner:2", runnerUser: { id: "x" } }),
    });
    const settings = getServerExecutionSettings("wr_1");
    expect(settings.runnerUrl).toBe("http://runner:2");
    expect(settings.runnerUser).toBeUndefined();
  });

  test("falls back to defaults when nothing is stored", () => {
    mocks.getKeyValueRaw.mockReturnValue(null);
    const settings = getServerExecutionSettings("wr_1");
    expect(settings).toEqual({
      runOnServer: false,
      runnerUrl: "http://127.0.0.1:24080",
      runnerToken: undefined,
      runnerUser: undefined,
    });
  });
});
