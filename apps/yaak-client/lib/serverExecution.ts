import type {
  GrpcConnection,
  GrpcEvent,
  GrpcRequest,
  HttpUrlParameter,
  HttpResponse,
  HttpResponseHeader,
  HttpRequest,
} from "@yaakapp-internal/models";
import {
  createWorkspaceModel,
  foldersAtom,
  mergeModelsInStore,
  workspacesAtom,
} from "@yaakapp-internal/models";
import { generateId } from "@yaakapp-internal/lib/generateId";
import { atom } from "jotai";
import { appInfo } from "./appInfo";
import { defaultHeaders } from "./defaultHeaders";
import { jotaiStore } from "./jotai";
import { rpc } from "./rpc";
import { renderTemplate } from "../hooks/useRenderTemplate";
import { showToast } from "./toast";

/**
 * Client integration for the pharago remote execution runner (B1).
 *
 * The webview itself POSTs to the runner (`POST /execute`), opens the event
 * WebSocket (`GET /execute/:id/events`), and maps the collected
 * ExecutionEvents into a regular HttpResponse that flows through the existing
 * store/DB pipeline. Chosen frontend-only to avoid regenerating the RPC
 * schema; the runner has permissive CORS for exactly this purpose.
 *
 * Known limits (B1): authentication plugins and cookie jars are not applied,
 * binary and multipart bodies are rejected.
 */

/** Per-workspace settings for "Run on server", persisted as a KeyValue. */
export interface ServerExecSettings {
  runOnServer: boolean;
  runnerUrl: string;
  /** Bearer token for runners that require auth (sent as header + ?token= on the event WS). */
  runnerToken?: string;
  /** The runner user a browser sign-in authenticated (set together with runnerToken). */
  runnerUser?: { id: string; email: string; role: string };
}

export const DEFAULT_SERVER_EXEC_SETTINGS: ServerExecSettings = {
  runOnServer: false,
  runnerUrl: "http://127.0.0.1:24080",
};

/** KeyValue storage key suffixes; the workspace id is appended. */
export function serverExecSettingsKey(workspaceId: string): string[] {
  return ["pharago_server_exec", workspaceId];
}

/** Events of the most recent server executions, keyed by response id (in-memory only). */
export const serverExecutionEventsAtom = atom<Record<string, ExecutionEvent[]>>({});

/** One event on the runner's WebSocket wire (serde-flattened ExecutionEvent). */
export interface ExecutionEvent {
  execution_id: string;
  seq: number;
  timestamp_ms: number;
  kind: string;
  location?: unknown;
  headers?: [string, string][];
  status?: number;
  payload_json?: string;
  duration_ms?: number;
  message?: string;
  items?: [string, string][];
}

/** Mirrors `yaak_database::generate_prefixed_id("rs")`. */
function generateResponseId(): string {
  return `rs_${generateId()}`;
}

/** NaiveDateTime-shaped timestamp (no timezone suffix) as the backend writes them. */
function nowNaive(): string {
  return new Date().toISOString().replace(/Z$/, "");
}

function toBase64(bytes: Uint8Array): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(binary);
}

// ---------------------------------------------------------------------------
// Pure mapping: events → response
// ---------------------------------------------------------------------------

export interface HttpResponseSeed {
  responseId: string;
  workspaceId: string;
  requestId: string;
  url: string;
  /** RFC3339 without timezone suffix (NaiveDateTime shape) */
  now: string;
}

/**
 * Maps the runner's ExecutionEvents into an HttpResponse for the existing
 * response display flow. `bodyPath` is intentionally absent: the caller
 * persists the body bytes itself and adds the path before upserting.
 */
export function executionEventsToHttpResponse(
  events: ExecutionEvent[],
  seed: HttpResponseSeed,
): HttpResponse {
  const first = events[0];
  const started = first?.timestamp_ms ?? 0;
  const requestHeaders = events.filter((e) => e.kind === "request_headers");
  const responseHeaders = events.filter((e) => e.kind === "response_headers");
  const messages = events.filter((e) => e.kind === "response_message");
  const completed = events.find((e) => e.kind === "completed");
  const failed = events.find((e) => e.kind === "failed");

  // payload_json is a JSON-encoded string of the (possibly lossy-UTF8) body
  let bodyText = "";
  for (const m of messages) {
    try {
      bodyText += typeof m.payload_json === "string" ? JSON.parse(m.payload_json) : "";
    } catch {
      // Undecodable chunk: keep what we have rather than dropping the body
    }
  }
  const bodyBytes = new TextEncoder().encode(bodyText);

  const headers: HttpResponseHeader[] = (responseHeaders[0]?.headers ?? []).map(
    ([name, value]) => ({
      name,
      value,
    }),
  );
  const lastHeaderEvent = responseHeaders[responseHeaders.length - 1];

  return {
    model: "http_response",
    id: seed.responseId,
    createdAt: seed.now,
    updatedAt: seed.now,
    workspaceId: seed.workspaceId,
    requestId: seed.requestId,
    contentLength: bodyBytes.length,
    contentLengthCompressed: null,
    elapsed: completed?.duration_ms ?? (lastHeaderEvent?.timestamp_ms ?? started) - started,
    elapsedHeaders: (lastHeaderEvent?.timestamp_ms ?? started) - started,
    elapsedDns: 0,
    error: failed?.message ?? null,
    headers,
    remoteAddr: null,
    requestContentLength: null,
    requestHeaders: (requestHeaders[0]?.headers ?? []).map(([name, value]) => ({ name, value })),
    status: responseHeaders[0]?.status ?? (failed ? 0 : 200),
    statusReason: null,
    state: "closed",
    url: seed.url,
    version: null,
  };
}

/** Short human-readable detail for one event, for the Server Events timeline. */
export function executionEventDetail(event: ExecutionEvent): string {
  switch (event.kind) {
    case "started": {
      const location = event.location as { Remote?: { runner?: string } } | undefined;
      const runner = location?.Remote?.runner;
      return runner ? `runner: ${runner}` : "local";
    }
    case "request_headers":
      return (event.headers ?? []).map(([n, v]) => `${n}: ${v}`).join(" · ");
    case "response_headers":
      return `status ${event.status}`;
    case "response_message": {
      let len = 0;
      try {
        len = new TextEncoder().encode(JSON.parse(event.payload_json ?? '""') as string).length;
      } catch {
        // unparseable chunk: report zero size
      }
      return `${len} bytes`;
    }
    case "trailers":
      return `${(event.items ?? []).length} trailers`;
    case "completed":
      return `${event.duration_ms ?? 0} ms`;
    case "failed":
      return event.message ?? "";
    default:
      return "";
  }
}

// ---------------------------------------------------------------------------
// Pure request building (mirrors yaak-http's build_url/build_body semantics)
// ---------------------------------------------------------------------------

function ensureProto(url: string): string {
  const trimmed = url.trim();
  return /^https?:\/\//i.test(trimmed) ? trimmed : `http://${trimmed}`;
}

/** Replaces `:name` path placeholders from urlParameters; consumed params are removed. */
export function applyPathPlaceholders(
  url: string,
  params: HttpUrlParameter[],
): { url: string; remaining: HttpUrlParameter[] } {
  const used = new Set<number>();
  const replaced = ensureProto(url).replace(
    /(^|\/)(:[^/?#:]+)/g,
    (match, sep: string, name: string) => {
      const idx = params.findIndex((p) => p.enabled !== false && p.name === name);
      if (idx < 0) return match;
      used.add(idx);
      return sep + params[idx]!.value;
    },
  );
  return {
    url: replaced,
    remaining: params.filter((p, i) => !used.has(i) && p.enabled !== false && p.name.trim() !== ""),
  };
}

function appendQueryParams(url: string, params: [string, string][]): string {
  if (params.length === 0) return url;
  const query = params
    .map(([n, v]) => `${encodeURIComponent(n)}=${encodeURIComponent(v)}`)
    .join("&");
  const hashIdx = url.indexOf("#");
  const fragment = hashIdx >= 0 ? url.slice(hashIdx) : "";
  const base = hashIdx >= 0 ? url.slice(0, hashIdx) : url;
  if (base.includes("?") && base.split("?")[1]?.trim()) return `${base}&${query}${fragment}`;
  return `${base}${base.includes("?") ? "" : "?"}${query}${fragment}`;
}

function stripQueryParams(url: string, names: string[]): string {
  const hashIdx = url.indexOf("#");
  const fragment = hashIdx >= 0 ? url.slice(hashIdx) : "";
  const base = hashIdx >= 0 ? url.slice(0, hashIdx) : url;
  const qIdx = base.indexOf("?");
  if (qIdx < 0) return url;
  const kept = base
    .slice(qIdx + 1)
    .split("&")
    .filter((pair) => {
      const key = decodeURIComponent(pair.split("=")[0] ?? "");
      return !names.includes(key);
    });
  return kept.length === 0
    ? base.slice(0, qIdx) + fragment
    : `${base.slice(0, qIdx)}?${kept.join("&")}${fragment}`;
}

export function buildRemoteUrl(url: string, params: HttpUrlParameter[]): string {
  const { url: placeholderFree, remaining } = applyPathPlaceholders(url, params);
  return appendQueryParams(
    placeholderFree,
    remaining.map((p) => [p.name, p.value] as [string, string]),
  );
}

/** Strips line and block comments outside JSON strings (best effort, mirrors maybe_strip_json_comments). */
export function stripJsonComments(text: string): string {
  let out = "";
  let inString = false;
  let escaped = false;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i]!;
    if (inString) {
      out += ch;
      if (escaped) escaped = false;
      else if (ch === "\\") escaped = true;
      else if (ch === '"') inString = false;
      continue;
    }
    if (ch === '"') {
      inString = true;
      out += ch;
    } else if (ch === "/" && text[i + 1] === "/") {
      while (i < text.length && text[i] !== "\n") i++;
      if (i < text.length) out += "\n";
    } else if (ch === "/" && text[i + 1] === "*") {
      i += 2;
      while (i < text.length && !(text[i] === "*" && text[i + 1] === "/")) i++;
      i++;
    } else {
      out += ch;
    }
  }
  return out;
}

function getStr(map: Record<string, unknown>, key: string): string {
  const v = map[key];
  return typeof v === "string" ? v : "";
}

/**
 * Builds the remote body text (or null) from a request's body map, mirroring
 * yaak-http's build_body. Adds/overrides the Content-Type header where the
 * engine would. Throws for body types the remote runner cannot carry (B1).
 */
export function buildRemoteBody(
  method: string,
  bodyType: string | null,
  body: Record<string, unknown>,
  headers: HttpResponseHeader[],
): { bodyText: string | null; headers: HttpResponseHeader[] } {
  const setContentType = (ct: string) => {
    const existing = headers.find((h) => h.name.toLowerCase() === "content-type");
    if (existing) existing.value = ct;
    else headers.push({ name: "Content-Type", value: ct });
  };

  if (bodyType == null) return { bodyText: null, headers };
  if (bodyType === "binary") {
    throw new Error("Binary bodies are not supported for remote execution yet");
  }
  if (bodyType === "multipart/form-data") {
    throw new Error("Multipart bodies are not supported for remote execution yet");
  }

  if (bodyType === "graphql") {
    if (method.toLowerCase() === "get") return { bodyText: null, headers };
    const payload: Record<string, unknown> = {
      query: getStr(body, "query"),
    };
    const variables = stripJsonComments(getStr(body, "variables")).trim();
    if (variables) {
      try {
        payload.variables = JSON.parse(variables);
      } catch {
        payload.variables = variables;
      }
    }
    const operationName = getStr(body, "operationName");
    if (operationName.trim()) payload.operationName = operationName;
    setContentType("application/json");
    return { bodyText: JSON.stringify(payload), headers };
  }

  if (bodyType === "application/x-www-form-urlencoded") {
    const form = Array.isArray(body.form) ? body.form : [];
    const text = form
      .filter(
        (p): p is { name: string; value: string } =>
          p != null &&
          typeof p === "object" &&
          (p as { enabled?: boolean }).enabled !== false &&
          typeof (p as { name?: unknown }).name === "string" &&
          (p as { name: string }).name.trim() !== "",
      )
      .map((p) => `${encodeURIComponent(p.name)}=${encodeURIComponent(p.value ?? "")}`)
      .join("&");
    setContentType("application/x-www-form-urlencoded");
    return { bodyText: text, headers };
  }

  if (typeof body.text === "string") {
    let text = body.text;
    if (text.length > 0 && bodyType === "application/json" && body.sendJsonComments !== true) {
      text = stripJsonComments(text);
    }
    return { bodyText: text.length > 0 ? text : null, headers };
  }

  return { bodyText: null, headers };
}

/** GraphQL GET requests carry query/variables/operationName as query parameters. */
export function buildRemoteUrlForGraphqlGet(url: string, body: Record<string, unknown>): string {
  const params: [string, string][] = [["query", getStr(body, "query")]];
  const variables = stripJsonComments(getStr(body, "variables"));
  if (variables.trim()) params.push(["variables", variables]);
  const operationName = getStr(body, "operationName");
  if (operationName.trim()) params.push(["operationName", operationName]);
  return appendQueryParams(stripQueryParams(url, ["query", "variables", "operationName"]), params);
}

// ---------------------------------------------------------------------------
// Inherited headers (shared logic with useInheritedHeaders)
// ---------------------------------------------------------------------------

type HeaderSource = {
  model: string;
  id: string;
  headers?: HttpRequest["headers"];
  folderId?: string | null;
  workspaceId?: string;
};

/** Folder/workspace headers inherited by a request, most specific last. */
export function computeInheritedHeaders(
  parents: HeaderSource[],
  baseModel: HeaderSource,
): HttpRequest["headers"] {
  const next = (child: HeaderSource): HttpRequest["headers"] => {
    // Short-circuit at workspace level - return global defaults + workspace headers
    if (child.model === "workspace") {
      return [...defaultHeaders, ...(child.headers ?? [])];
    }
    const parent = parents.find((p) => {
      if (child.folderId) return p.id === child.folderId;
      return p.id === child.workspaceId;
    });
    if (parent == null) return [];
    return [...next(parent), ...(parent.headers ?? [])];
  };
  const all = next(baseModel);
  const byName = new Map<string, HttpRequest["headers"][number]>();
  for (const h of all) byName.set(h.name.toLowerCase(), h);
  return [...byName.values()];
}

// ---------------------------------------------------------------------------
// Executor
// ---------------------------------------------------------------------------

/**
 * Sends a request through the remote runner and returns the persisted
 * HttpResponse. Throws on transport or runner errors (surfaced as a toast by
 * the send mutation).
 */
/** Validates and normalizes the runner base URL (trailing slash stripped). */
export function parseRunnerBase(runnerUrl: string): URL {
  const base = runnerUrl.trim().replace(/\/+$/, "");
  const parsedRunner = safeParseUrl(base);
  if (parsedRunner == null) {
    throw new Error(`Runner-URL ist ungültig: "${base}"`);
  }
  if (parsedRunner.protocol !== "http:" && parsedRunner.protocol !== "https:") {
    throw new Error("Runner-URL muss mit http:// oder https:// beginnen");
  }
  return parsedRunner;
}

/** Opens the runner's event WebSocket and collects frames until it closes (after the terminal event). */
async function drainExecutionEvents(
  base: URL,
  executionId: string,
  runnerToken: string | undefined,
): Promise<ExecutionEvent[]> {
  const wsUrl = new URL(`/execute/${executionId}/events`, base);
  wsUrl.protocol = base.protocol === "https:" ? "wss:" : "ws:";
  // The desktop client's WebSocket cannot set headers, so auth rides on the query param.
  if (runnerToken) wsUrl.searchParams.set("token", runnerToken);
  return new Promise<ExecutionEvent[]>((resolve, reject) => {
    const ws = new WebSocket(wsUrl.toString());
    const collected: ExecutionEvent[] = [];
    ws.onmessage = (m) => {
      try {
        collected.push(JSON.parse(m.data as string) as ExecutionEvent);
      } catch {
        // Skip malformed frames; the terminal close still resolves
      }
    };
    ws.onclose = () => resolve(ensureTerminalEvent(collected));
    ws.onerror = () => {
      try {
        ws.close();
      } catch {
        // Already closing
      }
      reject(new Error("Failed to stream events from the runner"));
    };
  });
}

export async function executeRemoteHttpRequest({
  request,
  runnerUrl,
  runnerToken,
  environmentId,
}: {
  request: HttpRequest;
  runnerUrl: string;
  runnerToken?: string;
  environmentId: string | null;
}): Promise<HttpResponse> {
  const base = parseRunnerBase(runnerUrl);
  const workspaceId = request.workspaceId;
  const render = (template: string) =>
    renderTemplate({ template, workspaceId, environmentId, purpose: "send", ignoreError: false });

  // Render templates in every field the runner will see
  const inherited = computeInheritedHeaders(
    [...jotaiStore.get(foldersAtom), ...jotaiStore.get(workspacesAtom)],
    request,
  );
  const rawHeaderPairs = [...inherited, ...request.headers]
    .filter((h) => h.enabled !== false && h.name.trim() !== "")
    .map(async (h) => [h.name, await render(h.value)] as [string, string]);

  const method = (await render(request.method)).trim() || "GET";
  const rawUrl = await render(request.url);
  const urlParams = await Promise.all(
    request.urlParameters
      .filter((p) => p.enabled !== false && p.name.trim() !== "")
      .map(async (p) => ({ ...p, name: await render(p.name), value: await render(p.value) })),
  );

  // Fold cookie rows RFC-6265-style, like the local engine
  const headerPairs: [string, string][] = [];
  for (const [name, value] of await Promise.all(rawHeaderPairs)) {
    if (name.toLowerCase() === "cookie") {
      const existing = headerPairs.find(([n]) => n.toLowerCase() === "cookie");
      if (existing) {
        existing[1] = `${existing[1]}; ${value}`;
        continue;
      }
    }
    headerPairs.push([name, value]);
  }

  let url = buildRemoteUrl(rawUrl, urlParams);
  const headers = headerPairs.map(([name, value]) => ({ name, value }));
  const { bodyText, headers: headersWithContentType } = buildRemoteBody(
    method,
    request.bodyType,
    request.body,
    headers,
  );
  if (method.toLowerCase() === "get" && request.bodyType === "graphql") {
    url = buildRemoteUrlForGraphqlGet(url, request.body);
  }

  const spec = {
    url,
    method,
    headers: headersWithContentType.map((h) => [h.name, h.value] as [string, string]),
    body: bodyText,
  };

  // Kick off the execution
  const res = await fetch(`${base}/execute`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      ...(runnerToken ? { Authorization: `Bearer ${runnerToken}` } : {}),
    },
    body: JSON.stringify({ Http: spec }),
  });
  if (!res.ok) {
    const text = await res.text().catch(() => "");
    throw new Error(`Runner rejected the execution (${res.status}): ${text || res.statusText}`);
  }
  const { executionId } = (await res.json()) as { executionId: string };

  const events = await drainExecutionEvents(base, executionId, runnerToken);

  const response = executionEventsToHttpResponse(events, {
    responseId: generateResponseId(),
    workspaceId,
    requestId: request.id,
    url,
    now: nowNaive(),
  });

  // Persist the body where the backend expects response bodies, so the Body
  // tab reads it like any local response. shortcut: this fails if no local
  // response was ever written (dir missing) — the response still shows
  // status/headers, upgrade when a host exposes a blob write.
  let bodyPath: string | undefined;
  if (response.contentLength != null && response.contentLength > 0) {
    const bytes = new TextEncoder().encode(decodeBodyFromEvents(events));
    const filepath = `${appInfo.appDataDir.replace(/[\\/]+$/, "")}/responses/${response.id}`;
    try {
      await rpc("cmd_save_base64_to_binary", { filepath, data: toBase64(bytes) });
      bodyPath = filepath;
    } catch (err) {
      console.warn("Failed to store remote response body", err);
      showToast({
        id: `server-exec-body-${response.id}`,
        color: "warning",
        message: "Response body could not be stored locally",
      });
    }
  }

  await createWorkspaceModel<HttpResponse>({
    ...response,
    bodyPath,
  } as Partial<HttpResponse> & Pick<HttpResponse, "model" | "workspaceId">);

  jotaiStore.set(serverExecutionEventsAtom, (prev) => ({
    ...prev,
    [response.id]: events,
  }));

  return response;
}

// ---------------------------------------------------------------------------
// gRPC: spec building (mirrors execution_core::GrpcRequestSpec)
// ---------------------------------------------------------------------------

/** Wire shape of `{"Grpc": ...}` on POST /execute — mirrors execution_core::GrpcRequestSpec. */
export interface GrpcRequestSpec {
  endpoint: string;
  service: string;
  method: string;
  metadata: [string, string][];
  message_json: string | null;
  deadline_ms: number | null;
}

/**
 * Builds the remote gRPC spec from already-rendered request fields. An empty
 * message becomes null so the runner defaults to `{}`; GrpcRequest has no
 * timeout setting, so deadline_ms stays unset (runner default applies).
 */
export function buildGrpcRequestSpec(input: {
  endpoint: string;
  service: string;
  method: string;
  metadata: [string, string][];
  message: string;
  deadlineMs?: number | null;
}): GrpcRequestSpec {
  return {
    endpoint: input.endpoint,
    service: input.service,
    method: input.method,
    metadata: input.metadata,
    message_json: input.message !== "" ? input.message : null,
    deadline_ms: input.deadlineMs ?? null,
  };
}

// ---------------------------------------------------------------------------
// gRPC: pure mapping: events → GrpcConnection + GrpcEvents
// ---------------------------------------------------------------------------

export interface GrpcModelsSeed {
  connectionId: string;
  workspaceId: string;
  requestId: string;
  url: string;
  service: string;
  method: string;
  /** RFC3339 without timezone suffix (NaiveDateTime shape) */
  now: string;
}

/** Mirrors the local gRPC event semantics (tonic Code::Ok / Code::Unknown). */
const GRPC_STATUS_OK = 0;
const GRPC_STATUS_UNKNOWN = 2;

type NewGrpcEvent = Omit<
  GrpcEvent,
  "model" | "id" | "createdAt" | "updatedAt" | "workspaceId" | "requestId" | "connectionId"
>;

function toMap(pairs: [string, string][] | undefined): Record<string, string> {
  return Object.fromEntries(pairs ?? []);
}

/** payload_json is a JSON-encoded string; undecodable chunks pass through lossy. */
function decodePayloadJson(payload_json: string | undefined): string {
  if (typeof payload_json !== "string") return "";
  try {
    return JSON.parse(payload_json) as string;
  } catch {
    return payload_json;
  }
}

/**
 * Maps the runner's ExecutionEvents into a closed GrpcConnection plus its
 * GrpcEvents, shaped like the local engine writes them so the existing gRPC
 * response pane renders both paths identically.
 */
export function executionEventsToGrpcModels(
  events: ExecutionEvent[],
  seed: GrpcModelsSeed,
): { connection: GrpcConnection; events: GrpcEvent[] } {
  const failed = events.find((e) => e.kind === "failed");
  const completed = events.find((e) => e.kind === "completed");
  const trailers = events.filter((e) => e.kind === "trailers").at(-1)?.items ?? [];
  const trailersMap = toMap(trailers);

  const out: GrpcEvent[] = [];
  // Per-event createdAt from the runner's timestamp: ties (e.g. all seed.now)
  // make the DB's order_by created_at load order undefined after a reload.
  const naiveFromMs = (ts: number) => new Date(ts).toISOString().replace(/Z$/, "");
  const mk = (e: ExecutionEvent | undefined, partial: NewGrpcEvent): GrpcEvent => ({
    model: "grpc_event",
    id: `ge_${generateId()}`,
    createdAt: e ? naiveFromMs(e.timestamp_ms) : seed.now,
    updatedAt: e ? naiveFromMs(e.timestamp_ms) : seed.now,
    workspaceId: seed.workspaceId,
    requestId: seed.requestId,
    connectionId: seed.connectionId,
    ...partial,
  });

  for (const e of events) {
    if (e.kind === "request_headers") {
      out.push(
        mk(e, {
          eventType: "connection_start",
          content: `Connecting to ${seed.url}`,
          error: null,
          metadata: toMap(e.headers),
          status: null,
        }),
      );
    } else if (e.kind === "request_message") {
      out.push(
        mk(e, {
          eventType: "client_message",
          content: decodePayloadJson(e.payload_json),
          error: null,
          metadata: {},
          status: null,
        }),
      );
    } else if (e.kind === "response_headers") {
      out.push(
        mk(e, {
          eventType: "info",
          content: "Received response",
          error: null,
          metadata: toMap(e.headers),
          status: null,
        }),
      );
    } else if (e.kind === "response_message") {
      out.push(
        mk(e, {
          eventType: "server_message",
          content: decodePayloadJson(e.payload_json),
          error: null,
          metadata: {},
          status: null,
        }),
      );
    }
  }
  if (failed != null) {
    out.push(
      mk(failed, {
        eventType: "connection_end",
        content: "Request failed",
        error: failed.message ?? null,
        metadata: trailersMap,
        status: GRPC_STATUS_UNKNOWN,
      }),
    );
  } else {
    out.push(
      mk(completed ?? events[events.length - 1], {
        eventType: "connection_end",
        content: "Connection complete",
        error: null,
        metadata: trailersMap,
        status: GRPC_STATUS_OK,
      }),
    );
  }

  const connection: GrpcConnection = {
    model: "grpc_connection",
    id: seed.connectionId,
    createdAt: seed.now,
    updatedAt: seed.now,
    workspaceId: seed.workspaceId,
    requestId: seed.requestId,
    elapsed: completed?.duration_ms ?? 0,
    error: failed?.message ?? null,
    method: seed.method,
    service: seed.service,
    status: failed != null ? GRPC_STATUS_UNKNOWN : GRPC_STATUS_OK,
    state: "closed",
    trailers: trailersMap,
    url: seed.url,
  };
  return { connection, events: out };
}

// ---------------------------------------------------------------------------
// gRPC executor
// ---------------------------------------------------------------------------

/**
 * Sends a gRPC request through the remote runner and persists a
 * GrpcConnection + GrpcEvents (the local engine's response shape). Throws on
 * transport or runner errors (surfaced as a banner by the go mutation).
 * shortcut: reflection only (no proto files are uploaded) and auth plugins /
 * cookie jars are not applied remotely — upgrade with B3.
 */
export async function executeRemoteGrpcRequest({
  request,
  runnerUrl,
  runnerToken,
  environmentId,
}: {
  request: GrpcRequest;
  runnerUrl: string;
  runnerToken?: string;
  environmentId: string | null;
}): Promise<void> {
  const base = parseRunnerBase(runnerUrl);
  const workspaceId = request.workspaceId;
  const render = (template: string) =>
    renderTemplate({ template, workspaceId, environmentId, purpose: "send", ignoreError: false });

  const inherited = computeInheritedHeaders(
    [...jotaiStore.get(foldersAtom), ...jotaiStore.get(workspacesAtom)],
    request,
  );
  const metadata: [string, string][] = await Promise.all(
    [...inherited, ...request.metadata]
      .filter((h) => h.enabled !== false && h.name.trim() !== "")
      .map(async (h) => [await render(h.name), await render(h.value)] as [string, string]),
  );

  const spec = buildGrpcRequestSpec({
    endpoint: await render(request.url),
    service: await render(request.service ?? ""),
    method: await render(request.method ?? ""),
    metadata,
    message: (await render(request.message)).trim(),
  });

  const res = await fetch(`${base}/execute`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      ...(runnerToken ? { Authorization: `Bearer ${runnerToken}` } : {}),
    },
    body: JSON.stringify({ Grpc: spec }),
  });
  if (!res.ok) {
    const text = await res.text().catch(() => "");
    throw new Error(`Runner rejected the execution (${res.status}): ${text || res.statusText}`);
  }
  const { executionId } = (await res.json()) as { executionId: string };

  const events = await drainExecutionEvents(base, executionId, runnerToken);

  const { connection, events: grpcEvents } = executionEventsToGrpcModels(events, {
    connectionId: `gc_${generateId()}`,
    workspaceId,
    requestId: request.id,
    url: spec.endpoint,
    service: spec.service,
    method: spec.method,
    now: nowNaive(),
  });

  await createWorkspaceModel<GrpcConnection>(
    connection as Partial<GrpcConnection> & Pick<GrpcConnection, "model" | "workspaceId">,
  );
  for (const e of grpcEvents) {
    await createWorkspaceModel<GrpcEvent>(
      e as Partial<GrpcEvent> & Pick<GrpcEvent, "model" | "workspaceId">,
    );
  }
  // Apply locally right away so the response pane renders without waiting for
  // the async model echo (the echo re-applying later is a no-op).
  mergeModelsInStore("grpc_connection", [connection]);
  mergeModelsInStore("grpc_event", grpcEvents);

  jotaiStore.set(serverExecutionEventsAtom, (prev) => ({
    ...prev,
    [connection.id]: events,
  }));
}

/** Terminal event kinds on the wire (snake_case). */
const TERMINAL_KINDS = ["completed", "failed", "cancelled"];

/**
 * Ensures the collected events end in a terminal event. When the runner closed
 * the stream before completed/failed/cancelled, appends a synthetic failed
 * event so the response surfaces an error instead of a phantom status 200.
 */
export function ensureTerminalEvent(events: ExecutionEvent[]): ExecutionEvent[] {
  if (events.some((e) => TERMINAL_KINDS.includes(e.kind))) return events;
  const last = events[events.length - 1];
  return [
    ...events,
    {
      execution_id: last?.execution_id ?? "",
      seq: (last?.seq ?? 0) + 1,
      timestamp_ms: Date.now(),
      kind: "failed",
      message: "Runner closed the event stream before completion",
    },
  ];
}

function safeParseUrl(url: string): URL | null {
  try {
    return new URL(url);
  } catch {
    return null;
  }
}

/** Re-decodes the response body from the events (shared with the mapper). */
function decodeBodyFromEvents(events: ExecutionEvent[]): string {
  let bodyText = "";
  for (const m of events.filter((e) => e.kind === "response_message")) {
    try {
      bodyText += typeof m.payload_json === "string" ? JSON.parse(m.payload_json) : "";
    } catch {
      // Undecodable chunk: keep what we have
    }
  }
  return bodyText;
}
