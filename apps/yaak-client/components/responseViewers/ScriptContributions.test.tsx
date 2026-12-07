// @vitest-environment happy-dom
import { createRoot, type Root } from "react-dom/client";
import { act } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vite-plus/test";
import { ScriptContributions } from "./ScriptContributions";
import type { HttpResponseView } from "@yaakapp-internal/ui";
import type { MergedScriptRuns } from "../../lib/scripts";

vi.mock("../../lib/rpc", () => ({ rpc: vi.fn(async () => ({})) }));
// useKeyValue pulls @yaakapp-internal/models → the Tauri platform singleton;
// these tests don't read persisted scripts.
vi.mock("../../hooks/useKeyValue", () => ({ useKeyValue: () => ({ value: [], set: vi.fn() }) }));
// useActiveWorkspace pulls @yaakapp-internal/models → the Tauri platform
// singleton; these tests don't touch the workspace atom.
vi.mock("../../hooks/useActiveWorkspace", () => ({ activeWorkspaceAtom: {} }));

vi.mock("@yaakapp-internal/ui/mimeType", () => ({
  // Real heuristic, frozen to the 6e098ef2 contract: JSON gate for the chip bar
  isJsonBody: (contentType: string | null, bodyText: string | null) =>
    contentType?.includes("json") === true || (bodyText ?? "").trimStart().startsWith("{"),
}));

const RESPONSE: HttpResponseView = {
  id: "resp_1",
  ownerId: "req_1",
  requestId: "req_1",
  state: "closed",
  status: 200,
  statusReason: "OK",
  contentType: "application/json",
  contentLength: 10,
  requestContentLength: 0,
  requestHeaders: [],
  cookieHeaders: [],
  headers: [],
  url: "http://test",
  startedAt: 0,
  elapsedMs: 1,
  elapsedHeadersMs: null,
  error: null,
} as unknown as HttpResponseView;

function runsOf(overrides: Partial<MergedScriptRuns> = {}): MergedScriptRuns {
  return {
    contributions: {
      annotations: [{ path: "created_at", text: "2024-11-19T14:20:00Z", tone: "info" }],
      sections: [
        { title: "Epoch fields (1)", lines: ["annotated 1", "never replaced"], severity: "info" },
      ],
    },
    console: [],
    errors: [],
    durationMs: 5,
    ...overrides,
  };
}

let container: HTMLElement;
let root: Root;

beforeEach(() => {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

function render(
  runs: MergedScriptRuns | null,
  bodyText: string | null,
  response: HttpResponseView = RESPONSE,
) {
  act(() =>
    root.render(<ScriptContributions runs={runs} response={response} bodyText={bodyText} />),
  );
}

test("sections render as cards with title and lines", () => {
  render(runsOf(), '{"created_at":1732026000}');
  expect(container.textContent).toContain("Epoch fields (1)");
  expect(container.textContent).toContain("annotated 1");
  expect(container.textContent).toContain("never replaced");
});

test("annotations render as a path:text chip bar on JSON bodies", () => {
  render(runsOf(), '{"created_at":1732026000}');
  const chips = [...container.querySelectorAll("span[title]")];
  expect(chips).toHaveLength(1);
  expect(chips[0]?.getAttribute("title")).toEqual("created_at");
  expect(chips[0]?.textContent).toContain("created_at:");
  expect(chips[0]?.textContent).toContain("2024-11-19T14:20:00Z");
});

test("the annotation bar is hidden when the body is not JSON (sections stay)", () => {
  render(runsOf(), "hello world", { ...RESPONSE, contentType: "text/plain" });
  expect(container.querySelectorAll("span[title]")).toHaveLength(0);
  expect(container.textContent).toContain("Epoch fields (1)");
});

test("severity colors the section card", () => {
  render(
    runsOf({
      contributions: {
        annotations: [],
        sections: [{ title: "Warn", lines: [], severity: "warning" }],
      },
    }),
    null,
  );
  const warnCard = [...container.querySelectorAll("div.rounded")].find((el) =>
    el.textContent?.includes("Warn"),
  )!;
  expect(warnCard.className).toContain("text-warning");
});

test("renders nothing when the run produced no contributions", () => {
  render(runsOf({ contributions: { annotations: [], sections: [] } }), "{}");
  expect(container.textContent).toEqual("");
  render(null, "{}");
  expect(container.textContent).toEqual("");
});
