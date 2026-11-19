import { Tooltip } from "@yaakapp-internal/ui";
import { Fragment } from "react";
import {
  useServerExecutionSettings,
  setServerExecutionSettings,
} from "../hooks/useServerExecutionSettings";
import { fireAndForget } from "../lib/fireAndForget";
import { IconButton } from "./core/IconButton";
import { WorkspaceSettingsDialog } from "./WorkspaceSettingsDialog";

/** Toggle "Run on server" for the active request's workspace, shown next to the send button. */
export function ServerExecToggle({ workspaceId }: { workspaceId: string }) {
  const { value: settings } = useServerExecutionSettings(workspaceId);
  const on = settings?.runOnServer === true;
  // Signed-out server execution sends unauthenticated requests, so nudge toward sign-in
  const needsSignIn = on && settings?.runnerToken == null;

  return (
    <Fragment>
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
      {needsSignIn && (
        <Tooltip
          tabIndex={-1}
          content="Server requests are unauthenticated — sign in to the runner"
        >
          <button
            className="text-xs text-text-subtle hover:text-text"
            onClick={() => WorkspaceSettingsDialog.show(workspaceId, "settings")}
          >
            Sign in
          </button>
        </Tooltip>
      )}
    </Fragment>
  );
}
