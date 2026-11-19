import type { ExecutionEvent } from "../lib/serverExecution";
import { executionEventDetail } from "../lib/serverExecution";
import { InlineCode, VStack } from "@yaakapp-internal/ui";

/** Minimal timeline of the ExecutionEvents a remote (server) send produced. */
export function ServerEventsTimeline({ events }: { events: ExecutionEvent[] }) {
  const started = events[0]?.timestamp_ms ?? 0;
  const completed = events.find((e) => e.kind === "completed");
  const totalMs = completed?.timestamp_ms ?? events[events.length - 1]?.timestamp_ms ?? started;
  const failed = events.find((e) => e.kind === "failed");

  return (
    <VStack alignItems="start" space={2} className="p-3 overflow-y-auto h-full text-sm">
      <div className="text-text-subtle">
        {events.length} events · {Math.max(0, totalMs - started)} ms until{" "}
        {failed != null ? <InlineCode className="text-danger!">failed</InlineCode> : "completion"}
      </div>
      <table className="w-full text-left">
        <thead className="text-text-subtle">
          <tr>
            <th className="pr-3 font-normal">seq</th>
            <th className="pr-3 font-normal">event</th>
            <th className="pr-3 font-normal">+ms</th>
            <th className="font-normal">detail</th>
          </tr>
        </thead>
        <tbody>
          {events.map((e) => (
            <tr key={e.seq} className="border-t border-border-subtle">
              <td className="pr-3 py-1 font-mono text-xs">{e.seq}</td>
              <td className="pr-3 py-1">
                <InlineCode>{e.kind}</InlineCode>
              </td>
              <td className="pr-3 py-1 font-mono text-xs">{e.timestamp_ms - started}</td>
              <td className="py-1 font-mono text-xs break-all">{executionEventDetail(e)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </VStack>
  );
}
