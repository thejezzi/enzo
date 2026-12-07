import { LazyCodeEditor } from "@yaakapp-internal/ui";
import classNames from "classnames";
import { useMemo, useState } from "react";
import {
  GLOBAL_SCRIPTS_SLOT,
  NEW_SCRIPT_SKELETON,
  scriptsStorageKey,
  sanitizeScripts,
  type MergedScriptRuns,
  type PharagoScript,
} from "../../lib/scripts";
import { useKeyValue } from "../../hooks/useKeyValue";
import { Button } from "@yaakapp-internal/ui";
import { Icon } from "@yaakapp-internal/ui";

/**
 * The pharago Scripts drawer: script list per workspace + a Global slot,
 * a live editor, run status, console output and inline errors. Opening it is
 * the host's only job — the scripts themselves just return data.
 */
export function ScriptsPanel({
  workspaceId,
  workspaceName,
  runs,
  running,
  className,
  style,
}: {
  workspaceId: string;
  workspaceName: string;
  runs: MergedScriptRuns | null;
  running: boolean;
  className?: string;
  style?: React.CSSProperties;
}) {
  const [slot, setSlot] = useState<string>(workspaceId);
  const kv = useKeyValue<PharagoScript[]>({
    namespace: "no_sync",
    key: scriptsStorageKey(slot),
    fallback: [],
  });
  const scripts = useMemo(() => sanitizeScripts(kv.value), [kv.value]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const selected = scripts.find((s) => s.id === selectedId) ?? scripts[0] ?? null;

  const setScripts = (next: PharagoScript[]) => void kv.set(next);

  const addScript = () => {
    const script: PharagoScript = {
      id: `script_${Date.now()}`,
      name: `Script ${scripts.length + 1}`,
      enabled: true,
      code: NEW_SCRIPT_SKELETON,
    };
    setScripts([...scripts, script]);
    setSelectedId(script.id);
  };

  const updateScript = (id: string, patch: Partial<PharagoScript>) => {
    setScripts(scripts.map((s) => (s.id === id ? { ...s, ...patch } : s)));
  };

  const removeScript = (id: string) => {
    setScripts(scripts.filter((s) => s.id !== id));
    if (selected?.id === id) setSelectedId(null);
  };

  return (
    <div
      className={classNames(
        "flex flex-col min-h-0 border-t border-border-subtle bg-surface",
        className,
      )}
      style={style}
    >
      <div className="flex items-center gap-1.5 px-3 py-1.5 shrink-0">
        <span className="text-text-subtle font-mono text-sm">Scripts</span>
        <select
          aria-label="Scripts slot"
          className="border border-border rounded px-1 py-0.5 bg-transparent text-sm"
          value={slot}
          onChange={(e) => {
            setSlot(e.target.value);
            setSelectedId(null);
          }}
        >
          <option value={workspaceId}>{workspaceName || "Workspace"}</option>
          <option value={GLOBAL_SCRIPTS_SLOT}>Global</option>
        </select>
        <Button size="2xs" variant="border" onClick={addScript}>
          New Script
        </Button>
        <span className="ml-auto text-xs text-text-subtle font-mono">
          {running
            ? "Running…"
            : runs != null
              ? `${runs.durationMs} ms · ${runs.contributions.annotations.length} annotations · ${runs.contributions.sections.length} sections`
              : "No runs yet"}
        </span>
      </div>

      <div className="flex flex-1 min-h-0">
        <div className="w-48 shrink-0 overflow-auto border-r border-border-subtle px-2 py-1">
          {scripts.length === 0 && (
            <div className="text-xs text-text-subtle px-1 py-2">No scripts in this slot yet.</div>
          )}
          {scripts.map((script) => (
            <div key={script.id} className="flex items-center gap-1 py-0.5">
              <input
                type="checkbox"
                aria-label={`Enable ${script.name}`}
                checked={script.enabled}
                onChange={(e) => updateScript(script.id, { enabled: e.target.checked })}
              />
              <button
                type="button"
                className={classNames(
                  "flex-1 truncate text-left text-sm px-1 rounded",
                  selected?.id === script.id ? "bg-bg-accent" : "hover:bg-bg-accent-hover",
                )}
                onClick={() => setSelectedId(script.id)}
              >
                {script.name}
              </button>
              <button
                type="button"
                aria-label={`Delete ${script.name}`}
                className="text-text-subtle hover:text-danger px-0.5"
                onClick={() => removeScript(script.id)}
              >
                <Icon icon="trash" size="xs" />
              </button>
            </div>
          ))}
        </div>

        <div className="flex-1 min-w-0 flex flex-col">
          {selected == null ? (
            <div className="p-3 text-sm text-text-subtle">Select a script or create a new one.</div>
          ) : (
            <>
              <div className="px-3 pt-1 pb-1 flex items-center gap-2">
                <input
                  aria-label="Script name"
                  className="border border-border rounded px-1.5 py-0.5 bg-transparent text-sm w-48"
                  value={selected.name}
                  onChange={(e) => updateScript(selected.id, { name: e.target.value })}
                />
              </div>
              <div className="flex-1 min-h-0 overflow-hidden border-y border-border-subtle">
                <LazyCodeEditor
                  key={selected.id}
                  defaultValue={selected.code}
                  stateKey={`script.${selected.id}`}
                  onChange={(code) => updateScript(selected.id, { code })}
                  className="h-full"
                  placeholder="-- pharago script"
                />
              </div>
              {runs != null && runs.errors.length > 0 && (
                <div className="px-3 py-1 text-sm text-danger font-mono border-b border-border-subtle">
                  {runs.errors.map((e) => (
                    <div key={e}>{e}</div>
                  ))}
                </div>
              )}
              <div className="max-h-32 overflow-auto px-3 py-1 font-mono text-xs text-text-subtle">
                {runs?.console.length ? (
                  runs.console.map((line, i) => <div key={i}>{line}</div>)
                ) : (
                  <div className="italic">Console output appears here (print …)</div>
                )}
              </div>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
