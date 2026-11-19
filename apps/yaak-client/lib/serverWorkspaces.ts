import { parseRunnerBase } from "./serverExecution";

/**
 * Client for the pharago runner's workspace/team API (W1 decision: local
 * workspaces stay the data store — server workspaces are only visible and
 * manageable here, never switched to and never synced).
 *
 * Roles mirror `Role` in crates-server/pharago-auth (serde lowercase):
 * admin | editor | runner | viewer.
 */

export type WorkspaceRole = "admin" | "editor" | "runner" | "viewer";

export interface ServerWorkspace {
  id: string;
  name: string;
  /** The caller's role in this workspace. */
  role: WorkspaceRole;
}

export interface ServerWorkspaceMember {
  id: string;
  email: string | null;
  name: string | null;
  role: WorkspaceRole;
}

interface RunnerCallOptions {
  runnerUrl: string;
  runnerToken?: string;
}

/** Runner API error carrying the HTTP status and response body text. */
export class ServerApiError extends Error {
  readonly status: number;
  readonly body: string;

  constructor(message: string, status: number, body: string) {
    super(message);
    this.name = "ServerApiError";
    this.status = status;
    this.body = body;
  }
}

function authHeaders(runnerToken: string | undefined, body: unknown): HeadersInit {
  return {
    ...(body != null ? { "Content-Type": "application/json" } : {}),
    ...(runnerToken ? { Authorization: `Bearer ${runnerToken}` } : {}),
  };
}

async function send(url: string, init: RequestInit, label: string): Promise<Response> {
  let res: Response;
  try {
    res = await fetch(url, init);
  } catch (err) {
    throw new ServerApiError(
      `Runner unreachable for ${label}: ${err instanceof Error ? err.message : String(err)}`,
      0,
      "",
    );
  }
  if (!res.ok) {
    const text = await res.text().catch(() => "");
    throw new ServerApiError(
      `Runner returned ${res.status} for ${label}: ${text || res.statusText}`,
      res.status,
      text,
    );
  }
  return res;
}

/** The one URL check every call runs: parseRunnerBase allows http(s) only. */
function runnerBase(runnerUrl: string): URL {
  let base: URL;
  try {
    base = parseRunnerBase(runnerUrl);
  } catch (err) {
    throw new ServerApiError(err instanceof Error ? err.message : String(err), 0, "");
  }
  if (base.protocol !== "http:" && base.protocol !== "https:") {
    throw new ServerApiError(
      `Refusing non-http(s) runner URL: ${base.protocol}//${base.host}`,
      0,
      "",
    );
  }
  return base;
}

export async function listServerWorkspaces(opts: RunnerCallOptions): Promise<ServerWorkspace[]> {
  const base = runnerBase(opts.runnerUrl);
  const res = await send(
    `${base.origin}/workspaces`,
    {
      method: "GET",
      headers: authHeaders(opts.runnerToken, undefined),
    },
    "GET /workspaces",
  );
  return (await res.json()) as ServerWorkspace[];
}

/** POST /workspaces — the creator becomes workspace admin, so role is always "admin". */
export async function createServerWorkspace(
  opts: RunnerCallOptions & { name: string },
): Promise<ServerWorkspace> {
  const base = runnerBase(opts.runnerUrl);
  const body = JSON.stringify({ name: opts.name });
  const res = await send(
    `${base.origin}/workspaces`,
    {
      method: "POST",
      headers: authHeaders(opts.runnerToken, body),
      body,
    },
    "POST /workspaces",
  );
  const created = (await res.json()) as { id: string; name: string };
  return { ...created, role: "admin" };
}

export async function listMembers(
  opts: RunnerCallOptions & { workspaceId: string },
): Promise<ServerWorkspaceMember[]> {
  const base = runnerBase(opts.runnerUrl);
  const res = await send(
    `${base.origin}/workspaces/${encodeURIComponent(opts.workspaceId)}/members`,
    {
      method: "GET",
      headers: authHeaders(opts.runnerToken, undefined),
    },
    "GET /workspaces/:id/members",
  );
  return (await res.json()) as ServerWorkspaceMember[];
}

export async function addMember(
  opts: RunnerCallOptions & { workspaceId: string; email: string; role: WorkspaceRole },
): Promise<ServerWorkspaceMember> {
  const base = runnerBase(opts.runnerUrl);
  const body = JSON.stringify({ email: opts.email, role: opts.role });
  const res = await send(
    `${base.origin}/workspaces/${encodeURIComponent(opts.workspaceId)}/members`,
    {
      method: "POST",
      headers: authHeaders(opts.runnerToken, body),
      body,
    },
    "POST /workspaces/:id/members",
  );
  const added = (await res.json()) as { user_id: string; email: string; role: WorkspaceRole };
  return { id: added.user_id, email: added.email, name: null, role: added.role };
}

export async function removeMember(
  opts: RunnerCallOptions & { workspaceId: string; userId: string },
): Promise<void> {
  const base = runnerBase(opts.runnerUrl);
  await send(
    `${base.origin}/workspaces/${encodeURIComponent(opts.workspaceId)}/members/${encodeURIComponent(opts.userId)}`,
    { method: "DELETE", headers: authHeaders(opts.runnerToken, undefined) },
    "DELETE /workspaces/:id/members/:userId",
  );
}

/** Badge tint per role, shared by the settings dialog and the workspace switcher. */
export function workspaceRoleColor(role: WorkspaceRole) {
  switch (role) {
    case "admin":
      return "primary";
    case "editor":
      return "success";
    case "runner":
      return "info";
    case "viewer":
      return "default";
  }
}
