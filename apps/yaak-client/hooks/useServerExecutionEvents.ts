import type { ExecutionEvent } from "../lib/serverExecution";
import { serverExecutionEventsAtom } from "../lib/serverExecution";
import { useAtomValue } from "jotai";
import { useMemo } from "react";

/** Events of the most recent remote execution that produced this response (in-memory only). */
export function useServerExecutionEvents(responseId: string | null): ExecutionEvent[] {
  const byResponse = useAtomValue(serverExecutionEventsAtom);
  return useMemo(
    () => (responseId == null ? [] : (byResponse[responseId] ?? [])),
    [byResponse, responseId],
  );
}
