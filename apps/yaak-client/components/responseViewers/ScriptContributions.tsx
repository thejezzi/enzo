import { isJsonBody } from "@yaakapp-internal/ui/mimeType";
import classNames from "classnames";
import { useEffect, useMemo, useRef, useState } from "react";
import { activeWorkspaceAtom } from "../../hooks/useActiveWorkspace";
import { useAtomValue } from "jotai";
import {
  mergeRunResults,
  runOnRenderResponse,
  sanitizeScripts,
  scriptsStorageKey,
  type MergedScriptRuns,
  type PharagoScript,
} from "../../lib/scripts";
import { useKeyValue } from "../../hooks/useKeyValue";
import type { HttpResponseView } from "@yaakapp-internal/ui";

const RUN_DEBOUNCE_MS = 300;

/** The enabled scripts of both slots (workspace first, then Global). */
function useEnabledScripts(workspaceId: string | null): PharagoScript[] {
  const workspace = useKeyValue<PharagoScript[]>({
    namespace: "no_sync",
    key: scriptsStorageKey(workspaceId ?? "n/a"),
    fallback: [],
  });
  const global = useKeyValue<PharagoScript[]>({
    namespace: "no_sync",
    key: scriptsStorageKey("global"),
    fallback: [],
  });
  return useMemo(() => {
    const enabled = (value: unknown) => sanitizeScripts(value).filter((s) => s.enabled);
    return [...enabled(workspace.value), ...enabled(global.value)];
  }, [workspace.value, global.value]);
}

/**
 * Runs `on_render_response` for every enabled script whenever the response or
 * a script changes — debounced so silent typing in the editor stays cheap.
 */
export function useScriptRuns(
  workspaceId: string | null,
  response: HttpResponseView | null,
  bodyText: string | null,
): { runs: MergedScriptRuns | null; running: boolean } {
  const scripts = useEnabledScripts(workspaceId);
  const [state, setState] = useState<{ runs: MergedScriptRuns | null; running: boolean }>({
    runs: null,
    running: false,
  });
  const runIdRef = useRef(0);

  // The scripts' content signature: rerun only when code/enabled actually change
  const scriptsSignature = useMemo(
    () => JSON.stringify(scripts.map((s) => [s.id, s.enabled, s.code])),
    [scripts],
  );

  useEffect(() => {
    if (response == null || response.state !== "closed" || scripts.length === 0) {
      setState({ runs: null, running: false });
      return;
    }
    const currentRun = ++runIdRef.current;
    setState((prev) => ({ runs: prev.runs, running: true }));
    const timer = setTimeout(async () => {
      const results = await Promise.all(
        scripts.map(async (script) => ({
          script,
          result: await runOnRenderResponse(script.code, {
            status: response.status,
            contentType: response.contentType,
            bodyText,
          }),
        })),
      );
      if (runIdRef.current !== currentRun) return; // a newer run superseded this one
      setState({ runs: mergeRunResults(results), running: false });
    }, RUN_DEBOUNCE_MS);
    return () => clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- signature covers script content
  }, [scriptsSignature, response?.id, response?.state, bodyText]);

  return state;
}

const TONE_CLASSES: Record<string, string> = {
  info: "text-info border-info",
  success: "text-success border-success",
  warning: "text-warning border-warning",
  danger: "text-danger border-danger",
};

function toneClass(tone: string | undefined, fallback: string): string {
  return (tone != null && TONE_CLASSES[tone]) || fallback;
}

/**
 * Renders script contributions under the response body: sections as cards,
 * annotations as a chip bar ("path: raw → text"). Values are never replaced —
 * this is display-only. Annotation paths only make sense on JSON bodies, so
 * the chip bar is gated by the same isJsonBody heuristic that used to gate
 * the old Lua view.
 */
export function ScriptContributions({
  runs,
  response,
  bodyText,
}: {
  runs: MergedScriptRuns | null;
  response: HttpResponseView;
  bodyText: string | null;
}) {
  if (runs == null) return null;
  const { contributions } = runs;
  if (contributions.annotations.length === 0 && contributions.sections.length === 0) {
    return null;
  }
  const showAnnotations =
    contributions.annotations.length > 0 && isJsonBody(response.contentType ?? null, bodyText);
  return (
    <div className="shrink-0 px-3 pb-2 flex flex-col gap-1.5">
      {contributions.sections.map((section, i) => (
        <div
          key={i}
          className={classNames(
            "border rounded px-2 py-1.5 text-sm",
            toneClass(section.severity, "text-text-subtle border-border-subtle"),
          )}
        >
          <div className="font-medium">{section.title}</div>
          {section.lines.map((line, j) => (
            <div key={j} className="font-mono text-xs whitespace-pre-wrap">
              {line}
            </div>
          ))}
        </div>
      ))}
      {showAnnotations && (
        <div className="flex flex-wrap gap-1">
          {contributions.annotations.map((annotation, i) => (
            <span
              key={i}
              title={annotation.path}
              className={classNames(
                "inline-flex items-center gap-1 border rounded px-1.5 py-0.5 font-mono text-xs",
                toneClass(annotation.tone, "text-info border-info"),
              )}
            >
              <span className="text-text-subtle">{annotation.path}:</span>
              {annotation.text}
            </span>
          ))}
        </div>
      )}
    </div>
  );
}

/** The header-row toggle for the Scripts drawer. */
export function useScriptsWorkspace() {
  const workspace = useAtomValue(activeWorkspaceAtom);
  return { workspaceId: workspace?.id ?? null, workspaceName: workspace?.name ?? "" };
}
