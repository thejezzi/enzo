// @vitest-environment happy-dom
import { createRoot, type Root } from "react-dom/client";
import { act } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vite-plus/test";
import { useScriptRuns } from "./ScriptContributions";
import type { HttpResponseView } from "@yaakapp-internal/ui";

const mocks = vi.hoisted(() => {
  const workspaceScripts = [{ id: "s1", name: "Epoch", enabled: true, code: "-- epoch script" }];
  return {
    rpc: vi.fn(async (..._args: unknown[]) => ({})),
    workspaceScripts,
  };
});

vi.mock("../../lib/rpc", () => ({ rpc: (...args: unknown[]) => mocks.rpc(...args) }));
vi.mock("../../hooks/useKeyValue", () => ({
  // Key-aware: the same scripts must not appear in both slots.
  useKeyValue: ({ key }: { key: string }) => ({
    value: key.endsWith("::wk_1") ? mocks.workspaceScripts : [],
    set: vi.fn(),
  }),
}));
vi.mock("../../hooks/useActiveWorkspace", () => ({ activeWorkspaceAtom: {} }));

vi.mock("@yaakapp-internal/ui/mimeType", () => ({
  isJsonBody: (contentType: string | null) => contentType?.includes("json") === true,
}));

const RESPONSE: HttpResponseView = {
  id: "resp_1",
  requestId: "req_1",
  state: "closed",
  status: 200,
  contentType: "application/json",
} as unknown as HttpResponseView;

let container: HTMLElement;
let root: Root;
let observed: { runs: unknown; running: boolean } = { runs: null, running: false };

function Harness({ response, bodyText }: { response: HttpResponseView | null; bodyText: string }) {
  const state = useScriptRuns("wk_1", response, bodyText);
  observed = state;
  return null;
}

beforeEach(() => {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  observed = { runs: null, running: false };
  mocks.rpc.mockClear();
  mocks.rpc.mockImplementation(async () => ({
    contributionsJson: JSON.stringify({
      annotations: [{ path: "created_at", text: "iso", tone: "info" }],
      sections: [],
    }),
    console: ["printed"],
    error: null,
    durationMs: 7,
  }));
  vi.useFakeTimers();
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.useRealTimers();
});

function render(props: { response: HttpResponseView | null; bodyText: string }) {
  act(() => root.render(<Harness {...props} />));
}

test("debounces silent edits before calling script_run", async () => {
  render({ response: RESPONSE, bodyText: '{"a":1}' });
  expect(mocks.rpc).not.toHaveBeenCalled();

  await act(async () => {
    await vi.advanceTimersByTimeAsync(299);
  });
  expect(mocks.rpc).not.toHaveBeenCalled();

  await act(async () => {
    await vi.advanceTimersByTimeAsync(2);
  });
  expect(mocks.rpc).toHaveBeenCalledTimes(1);
  const call = mocks.rpc.mock.calls[0] as unknown as [string, Record<string, string>];
  const [cmd, payload] = call;
  expect(cmd).toEqual("script_run");
  expect(payload.hook).toEqual("on_render_response");
  expect(payload.scriptText).toEqual("-- epoch script");
  const context = JSON.parse(payload.contextJson!);
  expect(context.status).toEqual(200);
  expect(context.content_type).toEqual("application/json");
  expect(context.body_text).toEqual('{"a":1}');
});

test("publishes merged contributions after the run", async () => {
  render({ response: RESPONSE, bodyText: "{}" });
  await act(async () => {
    await vi.advanceTimersByTimeAsync(350);
  });
  const runs = observed.runs as {
    contributions: { annotations: unknown[] };
    console: string[];
    durationMs: number;
  };
  expect(runs.contributions.annotations).toHaveLength(1);
  expect(runs.console).toEqual(["[Epoch] printed"]);
  expect(runs.durationMs).toEqual(7);
  expect(observed.running).toBe(false);
});

test("does not run without a response or while it is still open", () => {
  render({ response: null, bodyText: "{}" });
  expect(mocks.rpc).not.toHaveBeenCalled();
  render({ response: { ...RESPONSE, state: "initialized" }, bodyText: "{}" });
  expect(mocks.rpc).not.toHaveBeenCalled();
});
