// @vitest-environment happy-dom
import type { Workspace, WorkspaceMeta } from "@yaakapp-internal/models";
import { workspaceMetasAtom } from "@yaakapp-internal/models";
import { getDefaultStore, type PrimitiveAtom } from "jotai";
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, test, vi } from "vite-plus/test";
import { WorkspaceSettingsDialog } from "./WorkspaceSettingsDialog";

const mocks = vi.hoisted(() => ({
  rpc: vi.fn<(cmd: string, payload: unknown) => Promise<unknown>>(),
  mergeModelsInStore: vi.fn(),
  deleteModelWithConfirm: vi.fn<(model: unknown) => Promise<boolean>>(),
  setServerExecutionSettings: vi.fn<(workspaceId: string, value: unknown) => Promise<void>>(),
  showToast: vi.fn(),
  listServerWorkspaces: vi.fn<(opts: unknown) => Promise<unknown[]>>(),
  createServerWorkspace: vi.fn<(opts: unknown) => Promise<unknown>>(),
  listMembers: vi.fn<(opts: unknown) => Promise<unknown[]>>(),
  addMember: vi.fn<(opts: unknown) => Promise<unknown>>(),
  removeMember: vi.fn<(opts: unknown) => Promise<void>>(),
  // Mutable so tests can shape what useServerExecutionSettings reports
  serverExec: { value: { runOnServer: false, runnerUrl: "http://127.0.0.1:24080" } as unknown },
  workspace: {
    id: "wk_test",
    model: "workspace",
    name: "Broken",
    settingDnsOverrides: [],
  } as unknown as Workspace,
  workspaceMeta: {
    id: "wm_test",
    model: "workspace_meta",
    workspaceId: "wk_test",
    settingSyncDir: "/sync/broken",
    encryptionKey: null,
  } as WorkspaceMeta,
}));
const { workspace, workspaceMeta } = mocks;

vi.mock("@yaakapp-internal/models", async () => {
  const { atom } = await import("jotai");
  return {
    workspacesAtom: atom([mocks.workspace]),
    // Starts empty in each test: the workspace failed to load, so the store has no meta for it
    workspaceMetasAtom: atom<WorkspaceMeta[]>([]),
    mergeModelsInStore: mocks.mergeModelsInStore,
    patchModel: vi.fn(),
  };
});
vi.mock("@yaakapp-internal/ui", () => ({
  Banner: ({ children }: { children: ReactNode }) => <div role="alert">{children}</div>,
  Checkbox: ({ title }: { title: ReactNode }) => <label>{title}</label>,
  CountBadge: () => null,
  HStack: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  Icon: () => null,
  InlineCode: ({ children }: { children: ReactNode }) => <code>{children}</code>,
}));
vi.mock("../hooks/useAuthTab", () => ({ useAuthTab: () => [] }));
vi.mock("../hooks/useHeadersTab", () => ({ useHeadersTab: () => [] }));
vi.mock("../hooks/useInheritedHeaders", () => ({ useInheritedHeaders: () => [] }));
vi.mock("../hooks/useServerExecutionSettings", () => ({
  setServerExecutionSettings: mocks.setServerExecutionSettings,
  useServerExecutionSettings: () => ({ value: mocks.serverExec.value }),
}));
vi.mock("../lib/toast", () => ({ showToast: mocks.showToast, showErrorToast: vi.fn() }));
vi.mock("../lib/serverWorkspaces", () => ({
  listServerWorkspaces: mocks.listServerWorkspaces,
  createServerWorkspace: mocks.createServerWorkspace,
  listMembers: mocks.listMembers,
  addMember: mocks.addMember,
  removeMember: mocks.removeMember,
  // Distinct per role is enough; tests only check the badge text
  workspaceRoleColor: (role: string) => role,
}));
vi.mock("../lib/deleteModelWithConfirm", () => ({
  deleteModelWithConfirm: mocks.deleteModelWithConfirm,
}));
vi.mock("../lib/dialog", () => ({ showDialog: vi.fn() }));
vi.mock("../lib/router", () => ({ router: { navigate: vi.fn() } }));
vi.mock("../lib/rpc", () => ({ rpc: mocks.rpc }));
vi.mock("./CopyIconButton", () => ({ CopyIconButton: () => null }));
vi.mock("./core/Button", () => ({
  Button: ({ children, onClick }: { children: ReactNode; onClick: () => void }) => (
    <button type="button" onClick={onClick}>
      {children}
    </button>
  ),
}));
vi.mock("./core/PlainInput", () => ({
  PlainInput: ({
    label,
    defaultValue,
    onChange,
  }: {
    label: string;
    defaultValue: string;
    onChange?: (value: string) => void;
  }) => (
    <input
      aria-label={label}
      defaultValue={defaultValue}
      onChange={(e) => onChange?.((e.target as HTMLInputElement).value)}
    />
  ),
}));
vi.mock("./core/Select", () => ({
  Select: ({
    label,
    value,
    options,
    onChange,
  }: {
    label: string;
    value: string;
    options: { label: string; value: string }[];
    onChange: (value: string) => void;
  }) => (
    <select aria-label={label} value={value} onChange={(e) => onChange(e.target.value)}>
      {options.map((o) => (
        <option key={o.value} value={o.value}>
          {o.label}
        </option>
      ))}
    </select>
  ),
}));
vi.mock("./core/SettingRow", () => ({
  SettingsList: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  SettingsSection: ({ children }: { children: ReactNode }) => <div>{children}</div>,
}));
// Render every tab at once so the test can see all of them
vi.mock("./core/Tabs/Tabs", () => ({
  Tabs: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  TabContent: ({ children, value }: { children: ReactNode; value: string }) => (
    <div data-tab={value}>{children}</div>
  ),
}));
vi.mock("./DnsOverridesEditor", () => ({ DnsOverridesEditor: () => null }));
vi.mock("./HeadersEditor", () => ({ HeadersEditor: () => null }));
vi.mock("./HttpAuthenticationEditor", () => ({ HttpAuthenticationEditor: () => null }));
vi.mock("./MarkdownEditor", () => ({ MarkdownEditor: () => null }));
vi.mock("./ModelSettingsEditor", () => ({ ModelSettingsEditor: () => null }));
vi.mock("./SyncToFilesystemSetting", () => ({
  SyncToFilesystemSetting: ({ value }: { value: { filePath: string | null } }) => (
    <div data-testid="sync-setting">{value.filePath}</div>
  ),
}));
vi.mock("./WorkspaceEncryptionSetting", () => ({
  WorkspaceEncryptionSetting: () => <div data-testid="encryption-setting" />,
}));

let root: Root;
let host: HTMLDivElement;
beforeEach(() => {
  vi.clearAllMocks();
  // Sign-out posts fire-and-forget to the runner; keep that off the network
  vi.stubGlobal(
    "fetch",
    vi.fn(() => Promise.resolve(new Response(null, { status: 200 }))),
  );
  // Behave like the real store: merged models land in the atom the dialog reads
  const store = getDefaultStore();
  const metasAtom = workspaceMetasAtom as unknown as PrimitiveAtom<WorkspaceMeta[]>;
  store.set(metasAtom, []);
  mocks.mergeModelsInStore.mockImplementation((_model: string, models: WorkspaceMeta[]) =>
    store.set(metasAtom, (prev) => [...prev, ...models]),
  );
  // Team-tab defaults: quiet, empty server workspace list
  mocks.listServerWorkspaces.mockResolvedValue([]);
  mocks.listMembers.mockResolvedValue([]);
  // Team-tab tests don't care about the meta load; meta-focused tests override this
  mocks.rpc.mockResolvedValue(workspaceMeta);
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});

async function render() {
  await act(async () =>
    root.render(<WorkspaceSettingsDialog workspaceId="wk_test" hide={() => {}} />),
  );
}

function tab(value: string) {
  const el = host.querySelector(`[data-tab="${value}"]`);
  if (el == null) throw new Error(`No ${value} tab`);
  return el;
}

function deleteButton() {
  return Array.from(host.querySelectorAll("button")).find(
    (b) => b.textContent === "Delete Workspace",
  );
}

test("a workspace with no meta in the store still offers Delete", async () => {
  mocks.rpc.mockReturnValue(new Promise(() => {}));
  mocks.deleteModelWithConfirm.mockResolvedValue(false);
  await render();

  expect(host.textContent).not.toContain("not found");
  const button = deleteButton();
  expect(button).toBeDefined();

  await act(async () => button?.click());
  expect(mocks.deleteModelWithConfirm).toHaveBeenCalledWith(workspace, { confirmName: "Broken" });
});

test("a missing meta is fetched, put in the store, and its settings rendered", async () => {
  mocks.rpc.mockResolvedValue(workspaceMeta);
  await render();

  expect(mocks.rpc).toHaveBeenCalledWith("cmd_get_workspace_meta", { workspaceId: "wk_test" });
  expect(mocks.mergeModelsInStore).toHaveBeenCalledWith("workspace_meta", [workspaceMeta]);

  const settings = tab("settings");
  expect(settings.querySelector('[data-testid="sync-setting"]')?.textContent).toBe("/sync/broken");
  expect(settings.querySelector('[data-testid="encryption-setting"]')).not.toBeNull();
  expect(host.querySelector('[role="alert"]')).toBeNull();
});

test("a meta that cannot be loaded shows the error only where sync and encryption go", async () => {
  mocks.rpc.mockRejectedValue("database is locked");
  await render();

  // The error is the one banner, inside the Settings tab, in place of sync and encryption
  const banners = host.querySelectorAll('[role="alert"]');
  expect(banners).toHaveLength(1);
  expect(tab("settings").contains(banners[0] ?? null)).toBe(true);
  expect(banners[0]?.textContent).toContain("database is locked");
  expect(host.querySelector('[data-testid="sync-setting"]')).toBeNull();
  expect(host.querySelector('[data-testid="encryption-setting"]')).toBeNull();
  expect(mocks.mergeModelsInStore).not.toHaveBeenCalled();

  // The workspace's own settings and Delete still render
  const general = tab("general");
  expect(general.querySelector<HTMLInputElement>('input[aria-label="Name"]')?.value).toBe("Broken");
  expect(general.contains(deleteButton() ?? null)).toBe(true);
});

function buttonByText(text: string) {
  return Array.from(host.querySelectorAll("button")).find((b) => b.textContent === text);
}

const LOGIN_RESULT = {
  token: "tok_new",
  expiresAt: null,
  user: { id: "us_1", email: "a@b.c", role: "admin" },
};

test("without a runner token, browser sign-in stores token and user", async () => {
  mocks.serverExec.value = { runOnServer: false, runnerUrl: "http://runner:1" };
  mocks.rpc.mockResolvedValue(LOGIN_RESULT);
  mocks.setServerExecutionSettings.mockResolvedValue(undefined);
  await render();

  const button = buttonByText("Sign in with browser");
  expect(button).toBeDefined();
  expect(host.textContent).not.toContain("Signed in as");

  await act(async () => button?.click());

  expect(mocks.rpc).toHaveBeenCalledWith("cmd_pharago_login", { runnerUrl: "http://runner:1" });
  expect(mocks.setServerExecutionSettings).toHaveBeenCalledWith("wk_test", {
    runOnServer: false,
    runnerUrl: "http://runner:1",
    runnerToken: "tok_new",
    runnerUser: LOGIN_RESULT.user,
  });
  expect(mocks.showToast).toHaveBeenCalledWith(
    expect.objectContaining({ color: "success", message: "Signed in as a@b.c" }),
  );
});

test("a failed browser sign-in shows a danger toast and stores nothing", async () => {
  mocks.serverExec.value = { runOnServer: false, runnerUrl: "http://runner:1" };
  mocks.rpc.mockRejectedValue("timed out");
  await render();

  await act(async () => buttonByText("Sign in with browser")?.click());

  expect(mocks.setServerExecutionSettings).not.toHaveBeenCalled();
  expect(mocks.showToast).toHaveBeenCalledWith(expect.objectContaining({ color: "danger" }));
});

test("a signed-in runner user is shown and sign-out clears token and user", async () => {
  mocks.serverExec.value = {
    runOnServer: true,
    runnerUrl: "http://runner:1",
    runnerToken: "tok_old",
    runnerUser: { id: "us_1", email: "a@b.c", role: "admin" },
  };
  mocks.setServerExecutionSettings.mockResolvedValue(undefined);
  await render();

  expect(tab("settings").textContent).toContain("Signed in as a@b.c (admin)");
  expect(buttonByText("Sign in with browser")).toBeUndefined();
  // The manual token fallback stays available alongside the signed-in state
  expect(tab("settings").querySelector('input[aria-label="Runner token"]')).not.toBeNull();

  await act(async () => buttonByText("Sign out")?.click());

  expect(mocks.setServerExecutionSettings).toHaveBeenCalledWith("wk_test", {
    runOnServer: true,
    runnerUrl: "http://runner:1",
    runnerToken: undefined,
    runnerUser: undefined,
  });
});

test("a manually set runner token without a user hides the sign-in row but keeps the field", async () => {
  mocks.serverExec.value = {
    runOnServer: false,
    runnerUrl: "http://runner:1",
    runnerToken: "tok_manual",
  };
  await render();

  expect(buttonByText("Sign in with browser")).toBeUndefined();
  expect(host.textContent).not.toContain("Signed in as");
  expect(tab("settings").querySelector('input[aria-label="Runner token"]')).not.toBeNull();
});

// ---------------------------------------------------------------------------
// Team tab (server workspaces)
// ---------------------------------------------------------------------------

// React's value tracker records direct .value writes, so set values through
// the native prototype setter before dispatching, or onChange never fires.
function nativeValue<T extends HTMLInputElement | HTMLSelectElement>(el: T, value: string): void {
  const proto =
    el instanceof HTMLSelectElement ? HTMLSelectElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, "value")?.set?.call(el, value);
}

async function setInput(team: Element, label: string, value: string) {
  const input = team.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);
  if (input == null) throw new Error(`No input ${label}`);
  await act(async () => {
    nativeValue(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

test("without a runner token the Team tab points to the sign-in and never calls the runner", async () => {
  mocks.serverExec.value = { runOnServer: false, runnerUrl: "http://runner:1" };
  await render();

  const team = tab("team");
  expect(team.textContent).toContain("Sign in with the browser");
  expect(buttonByText("Go to sign-in")).toBeDefined();
  expect(mocks.listServerWorkspaces).not.toHaveBeenCalled();
});

test("with a token the Team tab lists server workspaces with role badges", async () => {
  mocks.serverExec.value = {
    runOnServer: false,
    runnerUrl: "http://runner:1",
    runnerToken: "tok_1",
  };
  mocks.listServerWorkspaces.mockResolvedValue([
    { id: "sw_1", name: "Core", role: "admin" },
    { id: "sw_2", name: "Edge", role: "viewer" },
  ]);
  await render();

  const team = tab("team");
  expect(mocks.listServerWorkspaces).toHaveBeenCalledWith({
    runnerUrl: "http://runner:1",
    runnerToken: "tok_1",
  });
  expect(team.textContent).toContain("Core");
  expect(team.textContent).toContain("Edge");
  expect(team.textContent).toContain("admin");
  expect(team.textContent).toContain("viewer");
});

test("an empty server workspace list shows the empty state, a failure the error", async () => {
  mocks.serverExec.value = {
    runOnServer: false,
    runnerUrl: "http://runner:1",
    runnerToken: "tok_1",
  };
  mocks.listServerWorkspaces.mockResolvedValue([]);
  await render();
  expect(tab("team").textContent).toContain("No workspaces yet");
});

test("a failing server workspace list shows the error inline", async () => {
  mocks.serverExec.value = {
    runOnServer: false,
    runnerUrl: "http://runner:1",
    runnerToken: "tok_1",
  };
  mocks.listServerWorkspaces.mockRejectedValue(new Error("401: token expired"));
  await render();

  const banner = tab("team").querySelector('[role="alert"]');
  expect(banner?.textContent).toContain("token expired");
});

test("the Team tab creates a workspace and reloads the list", async () => {
  mocks.serverExec.value = {
    runOnServer: false,
    runnerUrl: "http://runner:1",
    runnerToken: "tok_1",
  };
  mocks.createServerWorkspace.mockResolvedValue({ id: "sw_new", name: "Team X", role: "admin" });
  await render();
  const team = tab("team");

  await setInput(team, "New workspace name", "Team X");
  await act(async () => buttonByText("Create workspace")?.click());

  expect(mocks.createServerWorkspace).toHaveBeenCalledWith({
    runnerUrl: "http://runner:1",
    runnerToken: "tok_1",
    name: "Team X",
  });
  expect(mocks.showToast).toHaveBeenCalledWith(
    expect.objectContaining({ color: "success", message: "Created workspace Team X" }),
  );
  // The initial load plus one reload after the create
  expect(mocks.listServerWorkspaces).toHaveBeenCalledTimes(2);
});

test("a failed create shows a danger toast with the server's message", async () => {
  mocks.serverExec.value = {
    runOnServer: false,
    runnerUrl: "http://runner:1",
    runnerToken: "tok_1",
  };
  mocks.createServerWorkspace.mockRejectedValue(new Error("400: workspace name must not be empty"));
  await render();
  const team = tab("team");

  await setInput(team, "New workspace name", "Bad");
  await act(async () => buttonByText("Create workspace")?.click());

  expect(mocks.showToast).toHaveBeenCalledWith(
    expect.objectContaining({
      color: "danger",
      message: expect.stringContaining("workspace name must not be empty"),
    }),
  );
});

async function expandWorkspace(name: string) {
  const header = Array.from(host.querySelectorAll("button")).find((b) =>
    b.textContent?.includes(name),
  );
  if (header == null) throw new Error(`No workspace row ${name}`);
  await act(async () => header.click());
}

test("as workspace admin, members are listed, added, and removed", async () => {
  mocks.serverExec.value = {
    runOnServer: false,
    runnerUrl: "http://runner:1",
    runnerToken: "tok_1",
  };
  mocks.listServerWorkspaces.mockResolvedValue([{ id: "sw_1", name: "Core", role: "admin" }]);
  mocks.listMembers.mockResolvedValue([{ id: "us_1", email: "a@b.c", name: null, role: "editor" }]);
  mocks.addMember.mockResolvedValue({ id: "us_2", email: "b@c.d", name: null, role: "runner" });
  await render();

  await expandWorkspace("Core");
  expect(mocks.listMembers).toHaveBeenCalledWith({
    runnerUrl: "http://runner:1",
    runnerToken: "tok_1",
    workspaceId: "sw_1",
  });
  const team = tab("team");
  expect(team.textContent).toContain("a@b.c");
  expect(team.textContent).toContain("editor");

  await setInput(team, "Member email", "b@c.d");
  const roleSelect = team.querySelector<HTMLSelectElement>('select[aria-label="Member role"]');
  if (roleSelect) {
    await act(async () => {
      nativeValue(roleSelect, "runner");
      roleSelect.dispatchEvent(new Event("change", { bubbles: true }));
    });
  }
  await act(async () => buttonByText("Add member")?.click());

  expect(mocks.addMember).toHaveBeenCalledWith({
    runnerUrl: "http://runner:1",
    runnerToken: "tok_1",
    workspaceId: "sw_1",
    email: "b@c.d",
    role: "runner",
  });
  expect(mocks.showToast).toHaveBeenCalledWith(
    expect.objectContaining({ color: "success", message: "Added b@c.d as runner" }),
  );

  await act(async () => buttonByText("Remove")?.click());
  expect(mocks.removeMember).toHaveBeenCalledWith({
    runnerUrl: "http://runner:1",
    runnerToken: "tok_1",
    workspaceId: "sw_1",
    userId: "us_1",
  });
});

test("a non-admin sees members but no add form and no remove buttons", async () => {
  mocks.serverExec.value = {
    runOnServer: false,
    runnerUrl: "http://runner:1",
    runnerToken: "tok_1",
  };
  mocks.listServerWorkspaces.mockResolvedValue([{ id: "sw_2", name: "Edge", role: "viewer" }]);
  mocks.listMembers.mockResolvedValue([{ id: "us_1", email: "a@b.c", name: null, role: "editor" }]);
  await render();

  await expandWorkspace("Edge");

  const team = tab("team");
  expect(team.textContent).toContain("a@b.c");
  expect(buttonByText("Add member")).toBeUndefined();
  expect(buttonByText("Remove")).toBeUndefined();
  expect(mocks.addMember).not.toHaveBeenCalled();
});
