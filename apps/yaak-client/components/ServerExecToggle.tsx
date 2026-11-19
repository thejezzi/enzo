import { IconButton } from "./core/IconButton";
import {
  useServerExecutionSettings,
  setServerExecutionSettings,
} from "../hooks/useServerExecutionSettings";
import { fireAndForget } from "../lib/fireAndForget";

/** Toggle "Run on server" for the active request's workspace, shown next to the send button. */
export function ServerExecToggle({ workspaceId }: { workspaceId: string }) {
  const { value: settings } = useServerExecutionSettings(workspaceId);
  const on = settings?.runOnServer === true;

  return (
    <IconButton
      icon="rocket"
      size="sm"
      iconSize="sm"
      title={on ? "Running on server — click to run locally" : "Run on server (pharago runner)"}
      color={on ? "primary" : "default"}
      onClick={() => {
        if (settings == null) return;
        fireAndForget(setServerExecutionSettings(workspaceId, { ...settings, runOnServer: !on }));
      }}
    />
  );
}
