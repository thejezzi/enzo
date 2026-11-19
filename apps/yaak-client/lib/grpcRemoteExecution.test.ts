import { describe, expect, test, vi } from "vite-plus/test";
import {
  buildGrpcRequestSpec,
  executionEventsToGrpcModels,
  type ExecutionEvent,
  type GrpcModelsSeed,
} from "./serverExecution";

// The pure mapping/building functions under test live beside host-bound imports
// (platform, appInfo); stub them so the module graph stays testable.
vi.mock("@yaakapp-internal/platform", () => ({ platform: {} }));
vi.mock("@yaakapp-internal/models", () => ({
  createWorkspaceModel: vi.fn(),
  foldersAtom: {},
  mergeModelsInStore: vi.fn(),
  workspacesAtom: {},
}));
vi.mock("./appInfo", () => ({ appInfo: { appDataDir: "/tmp/app" } }));
vi.mock("./defaultHeaders", () => ({ defaultHeaders: [] }));
vi.mock("./rpc", () => ({ rpc: vi.fn() }));
vi.mock("./toast", () => ({ showToast: vi.fn() }));
vi.mock("../hooks/useRenderTemplate", () => ({ renderTemplate: vi.fn() }));

const SEED: GrpcModelsSeed = {
  connectionId: "gc_test1",
  workspaceId: "wr_test",
  requestId: "rq_test",
  url: "localhost:50051",
  service: "greeter.Greeter",
  method: "SayHello",
  now: "2026-01-01T00:00:00.000",
};

function ev(partial: Partial<ExecutionEvent> & { kind: string; seq: number }): ExecutionEvent {
  return {
    execution_id: "exec-1",
    timestamp_ms: partial.seq * 10,
    ...partial,
  } as ExecutionEvent;
}

describe("buildGrpcRequestSpec", () => {
  test("builds the full wire spec incl. metadata, message and deadline", () => {
    const spec = buildGrpcRequestSpec({
      endpoint: "localhost:50051",
      service: "greeter.Greeter",
      method: "SayHello",
      metadata: [
        ["authorization", "Bearer t"],
        ["x-test", "1"],
      ],
      message: '{"name":"Ada"}',
      deadlineMs: 1500,
    });
    expect(spec).toEqual({
      endpoint: "localhost:50051",
      service: "greeter.Greeter",
      method: "SayHello",
      metadata: [
        ["authorization", "Bearer t"],
        ["x-test", "1"],
      ],
      message_json: '{"name":"Ada"}',
      deadline_ms: 1500,
    });
  });

  test("empty message becomes null (runner defaults to {}) and deadline defaults to null", () => {
    const spec = buildGrpcRequestSpec({
      endpoint: "localhost:50051",
      service: "s",
      method: "m",
      metadata: [],
      message: "",
    });
    expect(spec.message_json).toBeNull();
    expect(spec.deadline_ms).toBeNull();
  });
});

describe("executionEventsToGrpcModels", () => {
  test("maps a unary execution: messages, trailers, closed OK connection", () => {
    const events = [
      ev({ seq: 1, kind: "started", location: { Remote: { runner: "pharago-server" } } }),
      ev({ seq: 2, kind: "request_headers", headers: [["x-test", "1"]] }),
      ev({ seq: 3, kind: "request_message", payload_json: JSON.stringify('{"name":"Ada"}') }),
      ev({ seq: 4, kind: "response_headers", status: 200, headers: [] }),
      ev({ seq: 5, kind: "response_message", payload_json: JSON.stringify('{"reply":"hi"}') }),
      ev({ seq: 6, kind: "trailers", items: [["grpc-status", "0"]] }),
      ev({ seq: 7, kind: "completed", duration_ms: 42 }),
    ];

    const { connection, events: grpcEvents } = executionEventsToGrpcModels(events, SEED);

    expect(connection).toMatchObject({
      model: "grpc_connection",
      id: "gc_test1",
      workspaceId: "wr_test",
      requestId: "rq_test",
      url: "localhost:50051",
      service: "greeter.Greeter",
      method: "SayHello",
      state: "closed",
      status: 0,
      error: null,
      elapsed: 42,
      trailers: { "grpc-status": "0" },
    });

    const types = grpcEvents.map((e) => e.eventType);
    expect(types).toEqual([
      "connection_start",
      "client_message",
      "info",
      "server_message",
      "connection_end",
    ]);
    // connection_start mirrors the local engine (lib.rs): request metadata + "Connecting to <url>"
    expect(grpcEvents[0]).toMatchObject({
      eventType: "connection_start",
      content: "Connecting to localhost:50051",
      metadata: { "x-test": "1" },
    });
    expect(grpcEvents[1]).toMatchObject({ content: '{"name":"Ada"}', status: null });
    expect(grpcEvents[3]).toMatchObject({ content: '{"reply":"hi"}' });
    // connection_end mirrors the local engine: OK status, trailers as metadata
    expect(grpcEvents[4]).toMatchObject({
      eventType: "connection_end",
      content: "Connection complete",
      status: 0,
      error: null,
      metadata: { "grpc-status": "0" },
    });
    // All events belong to the connection
    expect(grpcEvents.every((e) => e.connectionId === "gc_test1")).toBe(true);
    expect(grpcEvents.every((e) => e.model === "grpc_event")).toBe(true);
  });

  test("maps server streaming: one server_message per response_message", () => {
    const events = [
      ev({ seq: 1, kind: "started", location: "Local" }),
      ev({ seq: 2, kind: "request_message", payload_json: JSON.stringify("{}") }),
      ev({ seq: 3, kind: "response_headers", status: 200 }),
      ev({ seq: 4, kind: "response_message", payload_json: JSON.stringify("one") }),
      ev({ seq: 5, kind: "response_message", payload_json: JSON.stringify("two") }),
      ev({ seq: 6, kind: "trailers", items: [] }),
      ev({ seq: 7, kind: "completed", duration_ms: 5 }),
    ];

    const { events: grpcEvents } = executionEventsToGrpcModels(events, SEED);
    const serverMessages = grpcEvents.filter((e) => e.eventType === "server_message");
    expect(serverMessages.map((e) => e.content)).toEqual(["one", "two"]);
    expect(grpcEvents.at(-1)?.eventType).toBe("connection_end");
  });

  test("maps failed to an errored connection and a failed connection_end", () => {
    const events = [
      ev({ seq: 1, kind: "started", location: "Local" }),
      ev({ seq: 2, kind: "failed", message: "gRPC error 14: connection refused" }),
    ];

    const { connection, events: grpcEvents } = executionEventsToGrpcModels(events, SEED);
    expect(connection.state).toBe("closed");
    expect(connection.error).toBe("gRPC error 14: connection refused");
    expect(connection.status).toBe(2);
    expect(connection.elapsed).toBe(0);

    const end = grpcEvents.at(-1)!;
    expect(end.eventType).toBe("connection_end");
    expect(end.error).toBe("gRPC error 14: connection refused");
    expect(end.status).toBe(2);
    expect(end.content).toBe("Request failed");
  });

  test("derives per-event createdAt from timestamp_ms so reload order is stable", () => {
    const events = [
      ev({ seq: 1, kind: "request_headers", headers: [] }),
      ev({ seq: 2, kind: "request_message", payload_json: JSON.stringify("{}") }),
      ev({ seq: 3, kind: "completed", duration_ms: 1 }),
    ];

    const { connection, events: grpcEvents } = executionEventsToGrpcModels(events, SEED);
    const createdAts = grpcEvents.map((e) => e.createdAt);
    expect(createdAts).toEqual([...createdAts].sort());
    // Ascending timestamp_ms maps to ascending NaiveDateTime strings, not seed.now
    expect(new Set(createdAts).size).toBe(3);
    expect(createdAts[0]).toBe("1970-01-01T00:00:00.010");
    // The connection itself keeps the seed timestamp
    expect(connection.createdAt).toBe(SEED.now);
  });
});
