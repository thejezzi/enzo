import { useMutation, useQuery } from "@tanstack/react-query";
import { platform } from "@yaakapp-internal/platform";
import type { GrpcConnection, GrpcRequest } from "@yaakapp-internal/models";
import { flushAllModelWrites } from "@yaakapp-internal/models";
import { executeRemoteGrpcRequest } from "../lib/serverExecution";
import { jotaiStore } from "../lib/jotai";
import { minPromiseMillis } from "../lib/minPromiseMillis";
import { rpc } from "../lib/rpc";
import { getServerExecutionSettings } from "./useServerExecutionSettings";
import { activeEnvironmentIdAtom, useActiveEnvironment } from "./useActiveEnvironment";
import { useDebouncedValue } from "@yaakapp-internal/ui";

export interface ReflectResponseService {
  name: string;
  methods: { name: string; schema: string; serverStreaming: boolean; clientStreaming: boolean }[];
}

export function useGrpc(
  req: GrpcRequest | null,
  conn: GrpcConnection | null,
  protoFiles: string[],
) {
  const requestId = req?.id ?? "n/a";
  const environment = useActiveEnvironment();

  const go = useMutation<void, string>({
    mutationKey: ["grpc_go", conn?.id],
    mutationFn: async () => {
      if (req != null) {
        const settings = getServerExecutionSettings(req.workspaceId);
        if (settings.runOnServer) {
          await flushAllModelWrites(); // Same guarantee as the local path
          return executeRemoteGrpcRequest({
            request: req,
            runnerUrl: settings.runnerUrl,
            runnerToken: settings.runnerToken,
            environmentId: environment?.id ?? null,
          });
        }
      }
      await flushAllModelWrites(); // The backend reads the request from the DB
      return rpc<void>("cmd_grpc_go", {
        requestId,
        environmentId: environment?.id,
        protoFiles,
      });
    },
  });

  const send = useMutation({
    mutationKey: ["grpc_send", conn?.id],
    mutationFn: ({ message }: { message: string }) =>
      platform.emit(`grpc_client_msg_${conn?.id ?? "none"}`, { Message: message }),
  });

  const cancel = useMutation({
    mutationKey: ["grpc_cancel", conn?.id ?? "n/a"],
    mutationFn: () => platform.emit(`grpc_client_msg_${conn?.id ?? "none"}`, "Cancel"),
  });

  const commit = useMutation({
    mutationKey: ["grpc_commit", conn?.id ?? "n/a"],
    mutationFn: () => platform.emit(`grpc_client_msg_${conn?.id ?? "none"}`, "Commit"),
  });

  const debouncedUrl = useDebouncedValue<string>(req?.url ?? "", 1000);

  const reflect = useQuery<ReflectResponseService[], string>({
    enabled: req != null,
    queryKey: ["grpc_reflect", req?.id ?? "n/a", debouncedUrl, protoFiles],
    staleTime: Infinity,
    refetchOnMount: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
    queryFn: () => {
      const environmentId = jotaiStore.get(activeEnvironmentIdAtom);
      return minPromiseMillis<ReflectResponseService[]>(
        rpc("cmd_grpc_reflect", { requestId, protoFiles, environmentId }),
        300,
      );
    },
  });

  return {
    go,
    reflect,
    cancel,
    commit,
    isStreaming: conn != null && conn.state !== "closed",
    send,
  };
}
