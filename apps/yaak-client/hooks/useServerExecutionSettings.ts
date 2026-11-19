import {
  DEFAULT_SERVER_EXEC_SETTINGS,
  serverExecSettingsKey,
  type ServerExecSettings,
} from "../lib/serverExecution";
import { extractKeyValueOrFallback, getKeyValueRaw, setKeyValue } from "../lib/keyValueStore";
import { useKeyValue } from "./useKeyValue";

/** A runner user is only usable when every field is a non-empty string. */
function validRunnerUser(value: unknown): ServerExecSettings["runnerUser"] {
  if (value == null || typeof value !== "object") return undefined;
  const { id, email, role } = value as Record<string, unknown>;
  const str = (v: unknown): v is string => typeof v === "string" && v !== "";
  return str(id) && str(email) && str(role) ? { id, email, role } : undefined;
}

/** Drops malformed persisted values instead of letting them reach the UI or send path. */
export function sanitizeServerExecSettings(
  value: Partial<ServerExecSettings> | null | undefined,
): ServerExecSettings {
  return {
    runOnServer: value?.runOnServer === true,
    runnerUrl:
      typeof value?.runnerUrl === "string" && value.runnerUrl.trim() !== ""
        ? value.runnerUrl
        : DEFAULT_SERVER_EXEC_SETTINGS.runnerUrl,
    runnerToken:
      typeof value?.runnerToken === "string" && value.runnerToken !== ""
        ? value.runnerToken
        : undefined,
    runnerUser: validRunnerUser(value?.runnerUser),
  };
}

/**
 * Per-workspace "Run on server" settings (toggle + runner URL), stored as a
 * local (non-synced) KeyValue so no DB migration is needed.
 */
export function useServerExecutionSettings(workspaceId: string | null) {
  const kv = useKeyValue<ServerExecSettings>({
    namespace: "no_sync",
    key: serverExecSettingsKey(workspaceId ?? "n/a"),
    fallback: DEFAULT_SERVER_EXEC_SETTINGS,
  });
  return { ...kv, value: kv.value == null ? kv.value : sanitizeServerExecSettings(kv.value) };
}

/** Non-hook read for the send path, which runs outside React. */
export function getServerExecutionSettings(workspaceId: string): ServerExecSettings {
  const raw = getKeyValueRaw({
    namespace: "no_sync",
    key: serverExecSettingsKey(workspaceId),
  });
  // Sanitize: a partial/legacy value must not lose the runner URL fallback
  const value = extractKeyValueOrFallback<Partial<ServerExecSettings>>(raw, {});
  return sanitizeServerExecSettings(value);
}

export function setServerExecutionSettings(workspaceId: string, value: ServerExecSettings) {
  return setKeyValue<ServerExecSettings>({
    namespace: "no_sync",
    key: serverExecSettingsKey(workspaceId),
    value,
  });
}
