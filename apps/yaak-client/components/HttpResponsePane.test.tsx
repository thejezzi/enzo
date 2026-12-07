// @vitest-environment happy-dom
import { createRoot, type Root } from "react-dom/client";
import { act } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vite-plus/test";
import { HttpResponsePane } from "./HttpResponsePane";

const mocks = vi.hoisted(() => {
  return {
    pinned: { activeResponse: null as unknown, responses: [] },
    bodyText: '{"a":1}' as string | null,
  };
});

vi.mock("../hooks/usePinnedHttpResponse", () => ({
  usePinnedHttpResponse: () => ({
    activeResponse: mocks.pinned.activeResponse,
    setPinnedResponseId: vi.fn(),
    responses: mocks.pinned.responses,
  }),
}));
vi.mock("../hooks/useResponseViewMode", () => ({
  useResponseViewMode: () => ["pretty", vi.fn()],
}));
vi.mock("../hooks/useTimelineViewMode", () => ({
  useTimelineViewMode: () => ["timeline", vi.fn()],
}));
vi.mock("../hooks/useCancelHttpResponse", () => ({
  useCancelHttpResponse: () => ({ mutate: vi.fn() }),
}));
vi.mock("../hooks/useCopyHttpResponse", () => ({
  useCopyHttpResponse: () => ({ mutate: vi.fn() }),
}));
vi.mock("../hooks/useSaveResponse", () => ({
  useSaveResponse: () => ({ mutate: vi.fn() }),
}));
vi.mock("../hooks/useRecentFilters", () => ({
  useRecentFilters: () => ({
    recentFilters: [],
    addFilter: vi.fn(),
    removeFilter: vi.fn(),
    togglePin: vi.fn(),
    clearFilters: vi.fn(),
  }),
}));
vi.mock("../hooks/useHttpResponseEvents", () => ({
  useHttpResponseEvents: () => ({ data: null }),
}));
vi.mock("../hooks/useServerExecutionEvents", () => ({
  useServerExecutionEvents: () => [],
}));
vi.mock("../hooks/useHttpBodyLoaders", () => ({
  useRequestBodyLoader: () => null,
  useResponseBodyLoader: () => ({ getText: async () => mocks.bodyText }),
}));
vi.mock("../lib/httpViews", () => ({
  httpResponseToView: (response: unknown) =>
    response == null ? null : { id: "resp_1", state: "closed", status: 200 },
}));
vi.mock("../lib/model_util", () => ({ getCookieCounts: () => ({ sent: 0, received: 0 }) }));
vi.mock("../hooks/useActiveWorkspace", () => ({
  activeWorkspaceAtom: {},
  activeWorkspaceIdAtom: {},
}));
vi.mock("jotai", () => ({ useAtomValue: () => ({ id: "wk_1", name: "WS" }) }));
vi.mock("@yaakapp-internal/ui", () => ({
  CountBadge: () => <span />,
  HttpResponsePaneView: ({ statusLineRight }: { statusLineRight?: React.ReactNode }) => (
    <div data-testid="pane-view">{statusLineRight}</div>
  ),
  Icon: () => <span />,
  Tooltip: ({ children }: { children: React.ReactNode }) => <>{children}</>,
  useBodyTextNullable: () => mocks.bodyText,
  VStack: ({ children }: { children: React.ReactNode }) => <>{children}</>,
}));
vi.mock("./responseViewers/ScriptContributions", () => ({
  ScriptContributions: () => null,
  useScriptRuns: () => ({ runs: null, running: false }),
  useScriptsWorkspace: () => ({ workspaceId: "wk_1", workspaceName: "WS" }),
}));
vi.mock("./responseViewers/ScriptsPanel", () => ({ ScriptsPanel: () => <div /> }));
vi.mock("./RecentHttpResponsesDropdown", () => ({
  RecentHttpResponsesDropdown: () => <div data-testid="recent" />,
}));
vi.mock("./responseViewers/RecentFiltersDropdown", () => ({
  RecentFiltersDropdown: () => <div />,
}));
vi.mock("../lib/rpc", () => ({ rpc: vi.fn(async () => ({})) }));
// The platform singleton initializes Tauri at import time; nothing here calls it.
vi.mock("@yaakapp-internal/platform", () => ({ platform: { rpc: vi.fn() } }));
vi.mock("./core/HotkeyList", () => ({ HotkeyList: () => <div /> }));
vi.mock("./core/IconButton", () => ({ IconButton: () => <div /> }));
vi.mock("./CopyButton", () => ({ CopyButton: () => <div /> }));

let container: HTMLElement;
let root: Root;

beforeEach(() => {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  mocks.pinned.activeResponse = null;
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

function render() {
  act(() => root.render(<HttpResponsePane activeRequestId="req_1" />));
}

test("shows the Scripts toggle only with an active response", () => {
  render();
  expect(container.textContent).not.toContain("Scripts");

  mocks.pinned.activeResponse = { id: "resp_1", state: "closed", status: 200 };
  render();
  expect(container.textContent).toContain("Scripts");
  expect(container.querySelector("[data-testid='recent']")).not.toBeNull();
});
