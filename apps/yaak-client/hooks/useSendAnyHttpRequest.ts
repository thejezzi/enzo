import type { HttpResponse } from "@yaakapp-internal/models";
import { flushAllModelWrites, getModel } from "@yaakapp-internal/models";
import { confirmWebProxy } from "../lib/confirmWebProxy";
import { executeRemoteHttpRequest } from "../lib/serverExecution";
import { rpc } from "../lib/rpc";
import { getServerExecutionSettings } from "./useServerExecutionSettings";
import { getActiveCookieJar } from "./useActiveCookieJar";
import { getActiveEnvironment } from "./useActiveEnvironment";
import { createFastMutation, useFastMutation } from "./useFastMutation";

async function sendAnyHttpRequestById(id: string | null): Promise<HttpResponse | null> {
  if (id == null) {
    return null;
  }

  if (!(await confirmWebProxy())) {
    return null;
  }

  await flushAllModelWrites();

  const request = getModel("http_request", id);
  const settings = request != null ? getServerExecutionSettings(request.workspaceId) : null;
  if (request != null && settings?.runOnServer) {
    return executeRemoteHttpRequest({
      request,
      runnerUrl: settings.runnerUrl,
      runnerToken: settings.runnerToken,
      environmentId: getActiveEnvironment()?.id ?? null,
    });
  }

  return rpc("cmd_send_http_request", {
    requestId: id,
    environmentId: getActiveEnvironment()?.id,
    cookieJarId: getActiveCookieJar()?.id,
  });
}

export function useSendAnyHttpRequest() {
  return useFastMutation<HttpResponse | null, string, string | null>({
    mutationKey: ["send_any_request"],
    mutationFn: sendAnyHttpRequestById,
  });
}

export const sendAnyHttpRequest = createFastMutation<HttpResponse | null, string, string | null>({
  mutationKey: ["send_any_request"],
  mutationFn: sendAnyHttpRequestById,
});
