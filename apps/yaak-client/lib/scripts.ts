import { rpc } from "./rpc";

/**
 * pharago Scripts (v1): scripts are small Lua plugins the user edits live.
 * They only return *declarative contributions* (annotations + sections) which
 * the host renders into the existing UI — scripts never touch the DOM and
 * values are never replaced.
 */

export interface PharagoScript {
  id: string;
  name: string;
  enabled: boolean;
  code: string;
}

/** Scripts bound to no workspace in particular. */
export const GLOBAL_SCRIPTS_SLOT = "global";

/** The script contribution types the `on_render_response` hook returns. */
export interface ScriptAnnotation {
  path: string;
  text: string;
  tone: string;
}

export interface ScriptSection {
  title: string;
  lines: string[];
  severity: string;
}

export interface ScriptContributions {
  annotations: ScriptAnnotation[];
  sections: ScriptSection[];
}

/** Per-workspace (or "Global") script list, stored as a local no_sync KeyValue
 * like ServerExecSettings — no sync schema changes. */
export function scriptsStorageKey(slot: string): string {
  return `pharago_scripts::${slot}`;
}

/** Drops malformed persisted entries instead of letting them reach the UI. */
export function sanitizeScripts(value: unknown): PharagoScript[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((entry): PharagoScript[] => {
    if (entry == null || typeof entry !== "object") return [];
    const { id, name, enabled, code } = entry as Record<string, unknown>;
    if (typeof id !== "string" || id === "" || typeof code !== "string") return [];
    return [
      {
        id,
        name: typeof name === "string" && name.trim() !== "" ? name : "Untitled script",
        enabled: enabled === true,
        code,
      },
    ];
  });
}

/** The seed a new script starts from: a minimal on_render_response skeleton. */
export const NEW_SCRIPT_SKELETON = `-- pharago Script — runs on every response.
-- Return { annotations = [{path, text, tone}], sections = [{title, lines, severity}] }
-- or nothing. Values in the response body are never replaced.
pharago.hooks.on_render_response = function(response)
  print('status: ' .. tostring(response.status))
  return {
    annotations = {},
    sections = {},
  }
end
`;

/** Merged outcome of running several scripts over one response. */
export interface MergedScriptRuns {
  contributions: ScriptContributions;
  /** One entry per script, in run order: console lines prefixed with the name. */
  console: string[];
  /** One entry per failing script. */
  errors: string[];
  durationMs: number;
}

export function mergeRunResults(
  runs: { script: PharagoScript; result: ScriptRunResultLike }[],
): MergedScriptRuns {
  const contributions: ScriptContributions = { annotations: [], sections: [] };
  const console: string[] = [];
  const errors: string[] = [];
  let durationMs = 0;
  for (const { script, result } of runs) {
    durationMs += result.durationMs ?? 0;
    for (const line of result.console ?? []) {
      console.push(`[${script.name}] ${line}`);
    }
    if (result.error != null && result.error !== "") {
      errors.push(`${script.name}: ${result.error}`);
      continue;
    }
    let parsed: ScriptContributions | null = null;
    try {
      parsed = JSON.parse(result.contributionsJson ?? "{}") as ScriptContributions;
    } catch {
      parsed = null;
    }
    if (parsed != null) {
      contributions.annotations.push(...(parsed.annotations ?? []));
      contributions.sections.push(...(parsed.sections ?? []));
    }
  }
  return { contributions, console, errors, durationMs };
}

/** Structural subset of the generated ScriptRunResult wire type. */
export interface ScriptRunResultLike {
  contributionsJson: string;
  console: string[];
  error: string | null;
  durationMs: number;
}

/** Runs the `on_render_response` hook of one script against a response context. */
export async function runOnRenderResponse(
  scriptText: string,
  context: { status: number; contentType: string | null; bodyText: string | null },
): Promise<ScriptRunResultLike> {
  return rpc<ScriptRunResultLike>("script_run", {
    hook: "on_render_response",
    contextJson: JSON.stringify({
      status: context.status,
      content_type: context.contentType ?? "",
      body_text: context.bodyText ?? "",
    }),
    scriptText,
  });
}
