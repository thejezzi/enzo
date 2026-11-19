import { describe, expect, test, vi } from "vite-plus/test";
import {
  applyPathPlaceholders,
  buildRemoteBody,
  buildRemoteUrl,
  buildRemoteUrlForGraphqlGet,
  ensureTerminalEvent,
  executionEventDetail,
  executionEventsToHttpResponse,
  stripJsonComments,
  type ExecutionEvent,
} from "./serverExecution";

// The pure mapping/building functions under test live beside host-bound imports
// (platform, appInfo); stub them so the module graph stays testable.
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

const SEED = {
  responseId: "rs_test1",
  workspaceId: "wr_test",
  requestId: "rq_test",
  url: "http://api.test/users",
  now: "2026-01-01T00:00:00.000",
};

function ev(partial: Partial<ExecutionEvent> & { kind: string; seq: number }): ExecutionEvent {
  return {
    execution_id: "exec-1",
    timestamp_ms: partial.seq * 10,
    ...partial,
  } as ExecutionEvent;
}

describe("executionEventsToHttpResponse", () => {
  test("maps a happy execution to a closed response with decoded body", () => {
    const events = [
      ev({ seq: 1, kind: "started", location: { Remote: { runner: "pharago-server" } } }),
      ev({ seq: 2, kind: "request_headers", headers: [["accept", "application/json"]] }),
      ev({
        seq: 3,
        kind: "response_headers",
        status: 201,
        headers: [["content-type", "application/json"]],
      }),
      // payload_json is a JSON-encoded string of the body (double encoded)
      ev({ seq: 4, kind: "response_message", payload_json: JSON.stringify('{"ok":true}') }),
      ev({ seq: 5, kind: "completed", duration_ms: 42 }),
    ];

    const res = executionEventsToHttpResponse(events, SEED);

    expect(res.model).toBe("http_response");
    expect(res.id).toBe("rs_test1");
    expect(res.workspaceId).toBe("wr_test");
    expect(res.requestId).toBe("rq_test");
    expect(res.status).toBe(201);
    expect(res.state).toBe("closed");
    expect(res.error).toBeNull();
    expect(res.elapsed).toBe(42);
    expect(res.elapsedHeaders).toBe(20);
    expect(res.headers).toEqual([{ name: "content-type", value: "application/json" }]);
    expect(res.requestHeaders).toEqual([{ name: "accept", value: "application/json" }]);
    expect(res.url).toBe("http://api.test/users");
    // Body is the decoded string, UTF-8 encoded
    expect(res.contentLength).toBe(new TextEncoder().encode('{"ok":true}').length);
  });

  test("maps a failed execution to an errored response with status 0", () => {
    const events = [
      ev({ seq: 1, kind: "started", location: "Local" }),
      ev({ seq: 2, kind: "failed", message: "connection refused" }),
    ];
    const res = executionEventsToHttpResponse(events, SEED);
    expect(res.status).toBe(0);
    expect(res.error).toBe("connection refused");
    expect(res.state).toBe("closed");
    expect(res.headers).toEqual([]);
    expect(res.contentLength).toBe(0);
  });

  test("concatenates multiple response_message chunks", () => {
    const events = [
      ev({ seq: 1, kind: "started", location: "Local" }),
      ev({ seq: 2, kind: "response_headers", status: 200 }),
      ev({ seq: 3, kind: "response_message", payload_json: JSON.stringify("ab") }),
      ev({ seq: 4, kind: "response_message", payload_json: JSON.stringify("cd") }),
      ev({ seq: 5, kind: "completed", duration_ms: 5 }),
    ];
    const res = executionEventsToHttpResponse(events, SEED);
    expect(res.contentLength).toBe(4);
  });

  test("survives an unknown execution id (single failed event, seq 0)", () => {
    const res = executionEventsToHttpResponse(
      [ev({ seq: 0, kind: "failed", message: "unknown execution id" })],
      SEED,
    );
    expect(res.error).toBe("unknown execution id");
    expect(res.status).toBe(0);
  });
});

describe("buildRemoteUrl", () => {
  test("replaces path placeholders and appends remaining params as query", () => {
    const url = buildRemoteUrl("http://api.test/users/:id/posts", [
      { name: ":id", value: "17", id: "1" },
      { name: "limit", value: "5", id: "2" },
    ]);
    expect(url).toBe("http://api.test/users/17/posts?limit=5");
  });

  test("encodes query values and keeps fragments", () => {
    const url = buildRemoteUrl("http://api.test/search#top", [
      { name: "q", value: "a b&c", id: "1" },
    ]);
    expect(url).toBe(`http://api.test/search?q=${encodeURIComponent("a b&c")}#top`);
  });

  test("adds a protocol when missing", () => {
    const url = buildRemoteUrl("api.test/x", []);
    expect(url).toBe("http://api.test/x");
  });

  test("applyPathPlaceholders leaves unknown placeholders untouched", () => {
    const { url, remaining } = applyPathPlaceholders("http://api.test/:missing/:known", [
      { name: ":known", value: "1", id: "1" },
    ]);
    expect(url).toBe("http://api.test/:missing/1");
    expect(remaining).toEqual([]);
  });
});

describe("buildRemoteBody", () => {
  test("serializes urlencoded form pairs and sets content type", () => {
    const headers = [{ name: "Accept", value: "*/*" }];
    const { bodyText, headers: out } = buildRemoteBody(
      "POST",
      "application/x-www-form-urlencoded",
      {
        form: [
          { name: "a b", value: "1&2", enabled: true },
          { name: "off", value: "x", enabled: false },
        ],
      },
      headers,
    );
    expect(bodyText).toBe(`a%20b=1%262`);
    expect(out.find((h) => h.name === "Content-Type")?.value).toBe(
      "application/x-www-form-urlencoded",
    );
    expect(out.find((h) => h.name === "Accept")).toEqual({ name: "Accept", value: "*/*" });
  });

  test("builds a JSON graphql body for POST", () => {
    const { bodyText } = buildRemoteBody(
      "POST",
      "graphql",
      {
        query: "{ me }",
        variables: '{"x": 1}',
        operationName: "Me",
      },
      [],
    );
    const parsed = JSON.parse(bodyText ?? "{}") as Record<string, unknown>;
    expect(parsed.query).toBe("{ me }");
    expect(parsed.variables).toEqual({ x: 1 });
    expect(parsed.operationName).toBe("Me");
  });

  test("graphql GET has no body", () => {
    const { bodyText } = buildRemoteBody("GET", "graphql", { query: "{ me }" }, []);
    expect(bodyText).toBeNull();
  });

  test("rejects binary and multipart bodies", () => {
    expect(() => buildRemoteBody("POST", "binary", {}, [])).toThrow();
    expect(() => buildRemoteBody("POST", "multipart/form-data", {}, [])).toThrow();
  });

  test("returns text bodies and null for none", () => {
    expect(buildRemoteBody("POST", "application/json", { text: "{}" }, []).bodyText).toBe("{}");
    expect(buildRemoteBody("POST", null, { text: "{}" }, []).bodyText).toBeNull();
    expect(buildRemoteBody("POST", "application/json", {}, []).bodyText).toBeNull();
  });
});

describe("stripJsonComments", () => {
  test("strips line and block comments but not inside strings", () => {
    const text = '{\n  // comment\n  "url": "http://x//y", /* block */ "a": 1\n}';
    expect(stripJsonComments(text)).toBe('{\n  \n  "url": "http://x//y",  "a": 1\n}');
  });

  test("keeps escaped quotes intact", () => {
    expect(stripJsonComments('{"s": "a\\"//b"}')).toBe('{"s": "a\\"//b"}');
  });
});

describe("graphql GET url", () => {
  test("appends query/variables/operationName and strips duplicates", () => {
    const url = buildRemoteUrlForGraphqlGet("http://api.test/graphql?query=OLD", {
      query: "{ me }",
      variables: "",
      operationName: "Me",
    });
    expect(url).toBe(
      `http://api.test/graphql?query=${encodeURIComponent("{ me }")}&operationName=Me`,
    );
  });
});

describe("ensureTerminalEvent", () => {
  test("appends a synthetic failed event when the stream closed early", () => {
    const events = [
      ev({ seq: 1, kind: "started", location: { Remote: { runner: "r1" } } }),
      ev({ seq: 2, kind: "response_headers", status: 200 }),
    ];
    const out = ensureTerminalEvent(events);
    const synthetic = out[2];
    expect(out).toHaveLength(3);
    expect(synthetic?.kind).toBe("failed");
    expect(synthetic?.message).toBe("Runner closed the event stream before completion");
    expect(synthetic?.seq).toBe(3);
    expect(synthetic?.execution_id).toBe("exec-1");
  });

  test("leaves complete streams untouched", () => {
    const events = [
      ev({ seq: 1, kind: "started", location: "Local" }),
      ev({ seq: 2, kind: "completed", duration_ms: 1 }),
    ];
    expect(ensureTerminalEvent(events)).toBe(events);
    expect(ensureTerminalEvent([ev({ seq: 1, kind: "failed", message: "x" })])).toHaveLength(1);
    expect(ensureTerminalEvent([ev({ seq: 1, kind: "cancelled" })])).toHaveLength(1);
  });

  test("an early-closed stream maps to an errored response, not status 200", () => {
    const res = executionEventsToHttpResponse(
      ensureTerminalEvent([ev({ seq: 1, kind: "started", location: "Local" })]),
      SEED,
    );
    expect(res.error).toBe("Runner closed the event stream before completion");
    expect(res.status).toBe(0);
    expect(res.state).toBe("closed");
  });
});

describe("executeRemoteHttpRequest runner URL validation", () => {
  test("rejects a runner URL without http(s) scheme with a clear message", async () => {
    const { executeRemoteHttpRequest } = await import("./serverExecution");
    await expect(
      executeRemoteHttpRequest({
        request: { id: "rq_1", workspaceId: "wr_test" } as never,
        runnerUrl: "ftp://runner.example",
        environmentId: null,
      }),
    ).rejects.toThrow("Runner-URL muss mit http:// oder https:// beginnen");
  });

  test("rejects a malformed runner URL", async () => {
    const { executeRemoteHttpRequest } = await import("./serverExecution");
    await expect(
      executeRemoteHttpRequest({
        request: { id: "rq_1", workspaceId: "wr_test" } as never,
        runnerUrl: "not a url at all",
        environmentId: null,
      }),
    ).rejects.toThrow("Runner-URL ist ungültig");
  });
});

describe("executionEventDetail", () => {
  test("summarizes each kind", () => {
    expect(
      executionEventDetail(ev({ seq: 1, kind: "started", location: { Remote: { runner: "r1" } } })),
    ).toBe("runner: r1");
    expect(executionEventDetail(ev({ seq: 1, kind: "started", location: "Local" }))).toBe("local");
    expect(
      executionEventDetail(ev({ seq: 2, kind: "request_headers", headers: [["a", "b"]] })),
    ).toBe("a: b");
    expect(executionEventDetail(ev({ seq: 3, kind: "response_headers", status: 200 }))).toBe(
      "status 200",
    );
    expect(
      executionEventDetail(
        ev({ seq: 4, kind: "response_message", payload_json: JSON.stringify("xy") }),
      ),
    ).toBe("2 bytes");
    expect(executionEventDetail(ev({ seq: 5, kind: "completed", duration_ms: 9 }))).toBe("9 ms");
    expect(executionEventDetail(ev({ seq: 6, kind: "failed", message: "boom" }))).toBe("boom");
    expect(executionEventDetail(ev({ seq: 7, kind: "cancelled" }))).toBe("");
  });
});
