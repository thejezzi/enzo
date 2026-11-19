import {
  DEFAULT_SERVER_EXEC_SETTINGS,
  serverExecSettingsKey,
  type ServerExecSettings,
} from "../lib/serverExecution";
import { extractKeyValueOrFallback, getKeyValueRaw, setKeyValue } from "../lib/keyValueStore";
import { useKeyValue } from "./useKeyValue";

/**
 * Per-workspace "Run on server" settings (toggle + runner URL), stored as a
 * local (non-synced) KeyValue so no DB migration is needed.
 */
export function useServerExecutionSettings(workspaceId: string | null) {
  return useKeyValue<ServerExecSettings>({
    namespace: "no_sync",
    key: serverExecSettingsKey(workspaceId ?? "n/a"),
    fallback: DEFAULT_SERVER_EXEC_SETTINGS,
  });
}

/** Non-hook read for the send path, which runs outside React. */
export function getServerExecutionSettings(workspaceId: string): ServerExecSettings {
  const raw = getKeyValueRaw({
    namespace: "no_sync",
    key: serverExecSettingsKey(workspaceId),
  });
  // Sanitize: a partial/legacy value must not lose the runner URL fallback
  const value = extractKeyValueOrFallback<Partial<ServerExecSettings>>(raw, {});
  return {
    runOnServer: value.runOnServer === true,
    runnerUrl:
      typeof value.runnerUrl === "string" && value.runnerUrl.trim() !== ""
        ? value.runnerUrl
        : DEFAULT_SERVER_EXEC_SETTINGS.runnerUrl,
    runnerToken:
      typeof value.runnerToken === "string" && value.runnerToken !== ""
        ? value.runnerToken
        : undefined,
  };
}

export function setServerExecutionSettings(workspaceId: string, value: ServerExecSettings) {
  return setKeyValue<ServerExecSettings>({
    namespace: "no_sync",
    key: serverExecSettingsKey(workspaceId),
    value,
  });
}
