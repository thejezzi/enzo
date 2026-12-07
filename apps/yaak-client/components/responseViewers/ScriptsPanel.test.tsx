// @vitest-environment happy-dom
import { createRoot, type Root } from "react-dom/client";
import { act } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vite-plus/test";
import { ScriptsPanel } from "./ScriptsPanel";
import type { MergedScriptRuns, PharagoScript } from "../../lib/scripts";

// lib/scripts imports ./rpc, which pulls in the Tauri platform singleton at
// import time; the panel tests don't run scripts themselves.
vi.mock("../../lib/rpc", () => ({ rpc: vi.fn(async () => ({})) }));

const mocks = vi.hoisted(() => {
  const state: { value: PharagoScript[]; lastKey: string | null; set: ReturnType<typeof vi.fn> } = {
    value: [],
    lastKey: null,
    set: vi.fn(async () => {}),
  };
  return { state };
});

vi.mock("../../hooks/useKeyValue", () => ({
  useKeyValue: ({ key }: { key: string }) => {
    mocks.state.lastKey = key;
    return { value: mocks.state.value, set: mocks.state.set };
  },
}));

vi.mock("@yaakapp-internal/ui", () => ({
  LazyCodeEditor: ({
    defaultValue,
    onChange,
  }: {
    defaultValue: string;
    onChange?: (v: string) => void;
  }) => (
    <textarea
      aria-label="script editor"
      defaultValue={defaultValue}
      onChange={(e) => onChange?.(e.target.value)}
    />
  ),
  Button: ({ children, onClick }: { children: React.ReactNode; onClick?: () => void }) => (
    <button type="button" onClick={onClick}>
      {children}
    </button>
  ),
  Icon: () => <span />,
}));

const SCRIPT: PharagoScript = { id: "s1", name: "Epoch", enabled: true, code: "-- code" };

function runsOf(overrides: Partial<MergedScriptRuns> = {}): MergedScriptRuns {
  return {
    contributions: { annotations: [], sections: [] },
    console: ["[Epoch] hello"],
    errors: ["Epoch: boom"],
    durationMs: 12,
    ...overrides,
  };
}

let container: HTMLElement;
let root: Root;

beforeEach(() => {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  mocks.state.value = [SCRIPT];
  mocks.state.lastKey = null;
  mocks.state.set.mockClear();
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

function render(props: Partial<Parameters<typeof ScriptsPanel>[0]> = {}) {
  act(() =>
    root.render(
      <ScriptsPanel
        workspaceId="wk_1"
        workspaceName="Test WS"
        runs={null}
        running={false}
        {...props}
      />,
    ),
  );
}

test("persists scripts in the no_sync KV under the workspace slot", () => {
  render();
  expect(mocks.state.lastKey).toEqual("pharago_scripts::wk_1");
});

test("switching to the Global slot reloads the global key", () => {
  render();
  const select = container.querySelector<HTMLSelectElement>("select[aria-label='Scripts slot']")!;
  act(() => select.dispatchEvent(new Event("change", { bubbles: true })));
  // jsdom-style value change: set value then dispatch
  act(() => {
    select.value = "global";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(mocks.state.lastKey).toEqual("pharago_scripts::global");
});

test("New Script persists a skeleton script", () => {
  render();
  const add = [...container.querySelectorAll("button")].find(
    (b) => b.textContent === "New Script",
  )!;
  act(() => add.dispatchEvent(new MouseEvent("click", { bubbles: true })));
  expect(mocks.state.set).toHaveBeenCalledTimes(1);
  const next = (mocks.state.set.mock.calls[0]![0] ?? []) as PharagoScript[];
  expect(next).toHaveLength(2);
  expect(next[1]?.name).toEqual("Script 2");
  expect(next[1]?.enabled).toBe(true);
  expect(next[1]?.code).toContain("on_render_response");
});

test("the enable checkbox persists enabled=false", () => {
  render();
  const checkbox = container.querySelector<HTMLInputElement>("input[type='checkbox']")!;
  expect(checkbox.checked).toBe(true);
  act(() => checkbox.click());
  const next = (mocks.state.set.mock.calls[0]![0] ?? []) as PharagoScript[];
  expect(next[0]?.enabled).toBe(false);
});

test("the delete button persists the list without the script", () => {
  render();
  const del = container.querySelector<HTMLButtonElement>("button[aria-label='Delete Epoch']")!;
  act(() => del.dispatchEvent(new MouseEvent("click", { bubbles: true })));
  const next = (mocks.state.set.mock.calls[0]![0] ?? []) as PharagoScript[];
  expect(next).toEqual([]);
});

test("shows the run status, console output and inline errors", () => {
  render({ runs: runsOf(), running: false });
  expect(container.textContent).toContain("12 ms");
  expect(container.textContent).toContain("[Epoch] hello");
  expect(container.textContent).toContain("Epoch: boom");
});

test("shows Running… while a run is in flight", () => {
  render({ runs: runsOf(), running: true });
  expect(container.textContent).toContain("Running…");
});
