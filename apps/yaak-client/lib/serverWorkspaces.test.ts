import { afterEach, beforeEach, describe, expect, test, vi } from "vite-plus/test";
import {
  addMember,
  createServerWorkspace,
  listMembers,
  listServerWorkspaces,
  removeMember,
  ServerApiError,
  workspaceRoleColor,
} from "./serverWorkspaces";

// serverExecution (for parseRunnerBase) pulls in host-bound modules; stub them
// so the module graph stays testable.
vi.mock("@yaakapp-internal/platform", () => ({ platform: {} }));
vi.mock("@yaakapp-internal/models", () => ({
  createWorkspaceModel: vi.fn(),
  foldersAtom: {},
  workspacesAtom: {},
}));
vi.mock("./appInfo", () => ({ appInfo: { appDataDir: "/tmp/app" } }));
vi.mock("./defaultHeaders", () => ({ defaultHeaders: [] }));
vi.mock("./rpc", () => ({ rpc: vi.fn() }));
vi.mock("./toast", () => ({ showToast: vi.fn() }));
vi.mock("../hooks/useRenderTemplate", () => ({ renderTemplate: vi.fn() }));

const fetchMock = vi.fn<(url: string, init?: RequestInit) => Promise<Response>>();

beforeEach(() => {
  vi.stubGlobal("fetch", fetchMock);
});

afterEach(() => {
  vi.unstubAllGlobals();
});

const OPTS = { runnerUrl: "http://127.0.0.1:24080", runnerToken: "tok_1" };

describe("listServerWorkspaces", () => {
  test("GETs /workspaces with bearer auth and the base URL's trailing slashes stripped", async () => {
    fetchMock.mockResolvedValue(
      Response.json([
        { id: "ws_1", name: "Core", role: "admin" },
        { id: "ws_2", name: "Edge", role: "viewer" },
      ]),
    );

    const list = await listServerWorkspaces({ ...OPTS, runnerUrl: "http://127.0.0.1:24080///" });

    expect(list).toEqual([
      { id: "ws_1", name: "Core", role: "admin" },
      { id: "ws_2", name: "Edge", role: "viewer" },
    ]);
    expect(fetchMock).toHaveBeenCalledWith(
      "http://127.0.0.1:24080/workspaces",
      expect.objectContaining({ method: "GET" }),
    );
    const init = fetchMock.mock.calls[0]?.[1];
    expect((init?.headers as Record<string, string>).Authorization).toBe("Bearer tok_1");
  });

  test("omits the Authorization header when no token is given", async () => {
    fetchMock.mockResolvedValue(Response.json([]));
    await listServerWorkspaces({ runnerUrl: OPTS.runnerUrl });
    const init = fetchMock.mock.calls[0]?.[1];
    expect((init?.headers as Record<string, string>).Authorization).toBeUndefined();
  });

  test("maps a 401 to a ServerApiError with status and body text", async () => {
    fetchMock.mockResolvedValue(new Response("token expired", { status: 401 }));

    const err = await listServerWorkspaces(OPTS).catch((e) => e);

    expect(err).toBeInstanceOf(ServerApiError);
    expect(err.status).toBe(401);
    expect(err.body).toBe("token expired");
    expect(err.message).toContain("401");
    expect(err.message).toContain("token expired");
  });

  test("maps a 403 to a ServerApiError with status and body text", async () => {
    fetchMock.mockResolvedValue(new Response("workspace membership required", { status: 403 }));

    const err = await listMembers({ ...OPTS, workspaceId: "ws_x" }).catch((e) => e);

    expect(err).toBeInstanceOf(ServerApiError);
    expect(err.status).toBe(403);
    expect(err.message).toContain("workspace membership required");
  });

  test("maps network failure to a ServerApiError with status 0", async () => {
    fetchMock.mockRejectedValue(new TypeError("fetch failed"));

    const err = await listServerWorkspaces(OPTS).catch((e) => e);

    expect(err).toBeInstanceOf(ServerApiError);
    expect(err.status).toBe(0);
    expect(err.message).toContain("unreachable");
  });

  test("rejects non-http(s) runner URLs before calling fetch", async () => {
    const err = await listServerWorkspaces({ ...OPTS, runnerUrl: "ftp://runner" }).catch((e) => e);

    expect(err).toBeInstanceOf(ServerApiError);
    expect(err.status).toBe(0);
    expect(fetchMock).not.toHaveBeenCalled();
  });
});

describe("createServerWorkspace", () => {
  test("POSTs the name and reports the creator as workspace admin", async () => {
    fetchMock.mockResolvedValue(Response.json({ id: "ws_new", name: "Team X" }));

    const ws = await createServerWorkspace({ ...OPTS, name: "Team X" });

    expect(ws).toEqual({ id: "ws_new", name: "Team X", role: "admin" });
    const [url, init] = fetchMock.mock.calls[0] ?? [];
    expect(url).toBe("http://127.0.0.1:24080/workspaces");
    expect(init?.method).toBe("POST");
    expect(init?.body).toBe(JSON.stringify({ name: "Team X" }));
  });

  test("propagates 400 validation errors with the server's message", async () => {
    fetchMock.mockResolvedValue(new Response("workspace name must not be empty", { status: 400 }));

    const err = await createServerWorkspace({ ...OPTS, name: "  " }).catch((e) => e);

    expect(err).toBeInstanceOf(ServerApiError);
    expect(err.status).toBe(400);
    expect(err.message).toContain("must not be empty");
  });
});

describe("members", () => {
  test("listMembers GETs the workspace's members", async () => {
    fetchMock.mockResolvedValue(
      Response.json([{ id: "us_1", sub: "s1", email: "a@b.c", name: null, role: "editor" }]),
    );

    const members = await listMembers({ ...OPTS, workspaceId: "ws_1" });

    expect(members).toEqual([
      { id: "us_1", sub: "s1", email: "a@b.c", name: null, role: "editor" },
    ]);
    expect(fetchMock).toHaveBeenCalledWith(
      "http://127.0.0.1:24080/workspaces/ws_1/members",
      expect.objectContaining({ method: "GET" }),
    );
  });

  test("addMember POSTs email+role and maps user_id to id", async () => {
    fetchMock.mockResolvedValue(Response.json({ user_id: "us_2", email: "b@c.d", role: "runner" }));

    const member = await addMember({
      ...OPTS,
      workspaceId: "ws_1",
      email: "b@c.d",
      role: "runner",
    });

    expect(member).toEqual({ id: "us_2", email: "b@c.d", name: null, role: "runner" });
    const [url, init] = fetchMock.mock.calls[0] ?? [];
    expect(url).toBe("http://127.0.0.1:24080/workspaces/ws_1/members");
    expect(init?.method).toBe("POST");
    expect(init?.body).toBe(JSON.stringify({ email: "b@c.d", role: "runner" }));
  });

  test("removeMember DELETEs the membership and tolerates 204", async () => {
    fetchMock.mockResolvedValue(new Response(null, { status: 204 }));

    await expect(
      removeMember({ ...OPTS, workspaceId: "ws_1", userId: "us_2" }),
    ).resolves.toBeUndefined();

    const [url, init] = fetchMock.mock.calls[0] ?? [];
    expect(url).toBe("http://127.0.0.1:24080/workspaces/ws_1/members/us_2");
    expect(init?.method).toBe("DELETE");
  });

  test("encodes workspace and user ids into the path", async () => {
    fetchMock.mockResolvedValue(new Response(null, { status: 204 }));

    await removeMember({ ...OPTS, workspaceId: "ws a/b", userId: "us ?1" });

    expect(fetchMock.mock.calls[0]?.[0]).toBe(
      "http://127.0.0.1:24080/workspaces/ws%20a%2Fb/members/us%20%3F1",
    );
  });
});

test("workspaceRoleColor tints each role distinctly", () => {
  expect(workspaceRoleColor("admin")).toBe("primary");
  expect(workspaceRoleColor("editor")).toBe("success");
  expect(workspaceRoleColor("runner")).toBe("info");
  expect(workspaceRoleColor("viewer")).toBe("default");
});
