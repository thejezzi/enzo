// @vitest-environment happy-dom
import { createRoot, type Root } from "react-dom/client";
import { act } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vite-plus/test";
import { ServerExecToggle } from "./ServerExecToggle";

const mocks = vi.hoisted(() => ({
  show: vi.fn<(workspaceId: string, tab?: string) => void>(),
  // Mutable so each test shapes what useServerExecutionSettings reports
  serverExec: { value: { runOnServer: false, runnerUrl: "http://127.0.0.1:24080" } as unknown },
}));

vi.mock("../hooks/useServerExecutionSettings", () => ({
  setServerExecutionSettings: vi.fn(),
  useServerExecutionSettings: () => ({ value: mocks.serverExec.value }),
}));
vi.mock("./core/IconButton", () => ({ IconButton: () => <button data-testid="toggle" /> }));
vi.mock("@yaakapp-internal/ui", () => ({
  Tooltip: ({ children }: { children: React.ReactNode }) => <>{children}</>,
}));
vi.mock("./WorkspaceSettingsDialog", () => ({ WorkspaceSettingsDialog: { show: mocks.show } }));

let container: HTMLElement;
let root: Root;

beforeEach(() => {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  root.unmount();
  container.remove();
  mocks.show.mockClear();
});

function render() {
  act(() => root.render(<ServerExecToggle workspaceId="wk_test" />));
}

test("shows a sign-in link when running on server without a token, opening the settings tab", () => {
  mocks.serverExec.value = { runOnServer: true, runnerUrl: "http://127.0.0.1:24080" };
  render();
  const link = container.querySelector("button:not([data-testid])");
  expect(link?.textContent).toEqual("Sign in");
  act(() => link?.dispatchEvent(new MouseEvent("click", { bubbles: true })));
  expect(mocks.show).toHaveBeenCalledWith("wk_test", "settings");
});

test("shows no sign-in link when signed in", () => {
  mocks.serverExec.value = {
    runOnServer: true,
    runnerUrl: "http://127.0.0.1:24080",
    runnerToken: "tok",
  };
  render();
  expect(container.querySelector("button:not([data-testid])")).toBeNull();
});

test("shows no sign-in link when server execution is off", () => {
  mocks.serverExec.value = { runOnServer: false, runnerUrl: "http://127.0.0.1:24080" };
  render();
  expect(container.querySelector("button:not([data-testid])")).toBeNull();
});
