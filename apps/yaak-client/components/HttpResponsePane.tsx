import type { HttpResponse, HttpResponseEvent } from "@yaakapp-internal/models";
import {
  CountBadge,
  type ExtraPaneTab,
  type HostBodyViewerArgs,
  HttpResponsePaneView,
  Icon,
  type ResponseTextViewerExtras,
  type TextFilterApi,
  Tooltip,
  useBodyTextNullable,
  VStack,
} from "@yaakapp-internal/ui";
import classNames from "classnames";
import type { CSSProperties } from "react";
import { useCallback, useMemo, useState } from "react";
import { useCancelHttpResponse } from "../hooks/useCancelHttpResponse";
import { useCopyHttpResponse } from "../hooks/useCopyHttpResponse";
import { useRequestBodyLoader, useResponseBodyLoader } from "../hooks/useHttpBodyLoaders";
import { useHttpResponseEvents } from "../hooks/useHttpResponseEvents";
import { usePinnedHttpResponse } from "../hooks/usePinnedHttpResponse";
import { useRecentFilters } from "../hooks/useRecentFilters";
import { useResponseViewMode } from "../hooks/useResponseViewMode";
import { useSaveResponse } from "../hooks/useSaveResponse";
import { useServerExecutionEvents } from "../hooks/useServerExecutionEvents";
import { useTimelineViewMode } from "../hooks/useTimelineViewMode";
import { httpResponseToView } from "../lib/httpViews";
import { getCookieCounts } from "../lib/model_util";
import { CopyButton } from "./CopyButton";
import { HotkeyList } from "./core/HotkeyList";
import { IconButton } from "./core/IconButton";
import { PillButton } from "./core/PillButton";
import { HttpResponseTimeline } from "./HttpResponseTimeline";
import { ServerEventsTimeline } from "./ServerEventsTimeline";
import { RecentHttpResponsesDropdown } from "./RecentHttpResponsesDropdown";
import { EventStreamViewer } from "./responseViewers/EventStreamViewer";
import { RecentFiltersDropdown } from "./responseViewers/RecentFiltersDropdown";
import {
  ScriptContributions,
  useScriptRuns,
  useScriptsWorkspace,
} from "./responseViewers/ScriptContributions";
import { ScriptsPanel } from "./responseViewers/ScriptsPanel";

interface Props {
  style?: CSSProperties;
  className?: string;
  activeRequestId: string;
}

const TAB_TIMELINE = "timeline";
const TAB_SERVER_EVENTS = "server_events";

export type TimelineViewMode = "timeline" | "text";

interface RedirectDropWarning {
  droppedBodyCount: number;
  droppedHeaders: string[];
}

/** The shared response pane, bound to the pinned response of the active request */
export function HttpResponsePane({ style, className, activeRequestId }: Props) {
  const { activeResponse, setPinnedResponseId, responses } = usePinnedHttpResponse(activeRequestId);
  const [viewMode, setViewMode] = useResponseViewMode(activeResponse?.requestId);
  const [timelineViewMode, setTimelineViewMode] = useTimelineViewMode();
  const { workspaceId, workspaceName } = useScriptsWorkspace();
  const [scriptsOpen, setScriptsOpen] = useState(false);

  const responseEvents = useHttpResponseEvents(activeResponse);
  const serverEvents = useServerExecutionEvents(activeResponse?.id ?? null);
  const redirectDropWarning = useMemo(
    () => getRedirectDropWarning(responseEvents.data),
    [responseEvents.data],
  );
  const shouldShowRedirectDropWarning =
    activeResponse?.state === "closed" && redirectDropWarning != null;

  const cookieCounts = useMemo(() => getCookieCounts(responseEvents.data), [responseEvents.data]);
  const saveResponse = useSaveResponse(activeResponse ?? null);
  const copyResponse = useCopyHttpResponse(activeResponse ?? null);
  const cancel = useCancelHttpResponse(activeResponse?.id ?? null);
  const body = useResponseBodyLoader(activeResponse ?? null);
  const requestBody = useRequestBodyLoader(activeResponse ?? null);
  const textViewer = useResponseTextViewerExtras(activeResponse ?? null);

  const responseView = useMemo(
    () => (activeResponse == null ? null : httpResponseToView(activeResponse, responseEvents.data)),
    [activeResponse, responseEvents.data],
  );

  const extraTabs = useMemo<ExtraPaneTab[]>(() => {
    if (activeResponse == null) return [];
    return [
      {
        tab: {
          value: TAB_TIMELINE,
          rightSlot: <CountBadge count={responseEvents.data?.length ?? 0} />,
          options: {
            value: timelineViewMode,
            onChange: (v) => setTimelineViewMode((v as TimelineViewMode) ?? "timeline"),
            items: [
              { label: "Timeline", value: "timeline" },
              { label: "Timeline (Text)", shortLabel: "Timeline", value: "text" },
            ],
          },
        },
        content: <HttpResponseTimeline response={activeResponse} viewMode={timelineViewMode} />,
      },
      ...(serverEvents.length > 0
        ? [
            {
              tab: {
                value: TAB_SERVER_EVENTS,
                label: "Server Events",
                rightSlot: <CountBadge count={serverEvents.length} />,
              },
              content: <ServerEventsTimeline events={serverEvents} />,
            },
          ]
        : []),
    ];
  }, [
    activeResponse,
    responseEvents.data?.length,
    serverEvents,
    setTimelineViewMode,
    timelineViewMode,
  ]);

  // JSON by MIME essence or by the body parsing; gates the Scripts annotation bar (the
  // same heuristic that used to gate the old Lua view). Body text loads async, null until then.
  const bodyText = useBodyTextNullable(body);
  const { runs: scriptRuns, running: scriptsRunning } = useScriptRuns(
    workspaceId,
    responseView,
    bodyText,
  );

  const renderBodyViewer = useCallback(
    ({ mimeType, viewMode }: HostBodyViewerArgs) => {
      if (activeResponse == null) return null;
      if (mimeType?.match(/^text\/event-stream/i) && viewMode === "pretty") {
        return <EventStreamViewer response={activeResponse} />;
      }
      return null;
    },
    [activeResponse],
  );

  return (
    <div className={classNames("h-full w-full min-h-0 flex flex-col", className)} style={style}>
      <HttpResponsePaneView
        className="flex-1 min-h-0"
        response={responseView}
        body={body}
        requestBody={requestBody}
        emptyState={
          <HotkeyList
            hotkeys={["request.send", "model.create", "sidebar.focus", "url_bar.focus"]}
          />
        }
        viewMode={viewMode === "raw" ? "raw" : "pretty"}
        onViewModeChange={setViewMode}
        activeTabKey={activeRequestId}
        onSaveBody={saveResponse.mutate}
        onCopyBody={copyResponse.mutate}
        onCancel={cancel.mutate}
        cookieCounts={cookieCounts}
        extraTabs={extraTabs}
        textViewer={textViewer}
        renderBodyViewer={renderBodyViewer}
        renderCopyButton={renderCopyButton}
        statusLineCenter={
          shouldShowRedirectDropWarning ? (
            <Tooltip
              tabIndex={0}
              className="my-auto pl-3 shrink-0 max-w-full justify-self-end overflow-hidden"
              content={
                <VStack alignItems="start" space={1} className="text-xs">
                  <span className="font-medium text-warning">Redirect changed this request</span>
                  {redirectDropWarning.droppedBodyCount > 0 && (
                    <span>
                      Body dropped on {redirectDropWarning.droppedBodyCount}{" "}
                      {redirectDropWarning.droppedBodyCount === 1
                        ? "redirect hop"
                        : "redirect hops"}
                    </span>
                  )}
                  {redirectDropWarning.droppedHeaders.length > 0 && (
                    <span>
                      Headers dropped:{" "}
                      <span className="font-mono">
                        {redirectDropWarning.droppedHeaders.join(", ")}
                      </span>
                    </span>
                  )}
                  <span className="text-text-subtle">See Timeline for details.</span>
                </VStack>
              }
            >
              <span className="inline-flex min-w-0">
                <PillButton
                  color="warning"
                  className="font-sans text-sm shrink! max-w-full"
                  innerClassName="flex items-center"
                  leftSlot={<Icon icon="alert_triangle" size="xs" color="warning" />}
                >
                  <span className="truncate">{getRedirectWarningLabel(redirectDropWarning)}</span>
                </PillButton>
              </span>
            </Tooltip>
          ) : null
        }
        statusLineRight={
          activeResponse != null && (
            <span className="inline-flex items-center">
              <PillButton
                className="font-sans text-sm shrink-0"
                color={scriptsOpen ? "primary" : "secondary"}
                onClick={() => setScriptsOpen((open) => !open)}
              >
                Scripts
              </PillButton>
              <RecentHttpResponsesDropdown
                responses={responses}
                activeResponse={activeResponse}
                onPinnedResponseId={setPinnedResponseId}
              />
            </span>
          )
        }
        bodyFooter={
          responseView != null && (
            <ScriptContributions runs={scriptRuns} response={responseView} bodyText={bodyText} />
          )
        }
      />
      {scriptsOpen && activeResponse != null && workspaceId != null && (
        <ScriptsPanel
          className="max-h-[45%] shrink-0"
          workspaceId={workspaceId}
          workspaceName={workspaceName}
          runs={scriptRuns}
          running={scriptsRunning}
        />
      )}
    </div>
  );
}

/** The client's additions to the response text viewer: filter history, save and copy */
function useResponseTextViewerExtras(
  response: HttpResponse | null,
): ResponseTextViewerExtras | undefined {
  const filterStateKey = `response.body.${response?.requestId ?? ""}`;
  const { recentFilters, addFilter, removeFilter, togglePin, clearFilters } =
    useRecentFilters(filterStateKey);
  const saveResponse = useSaveResponse(response);
  const copyResponse = useCopyHttpResponse(response);
  const filterLeftSlot = useCallback(
    (filter: TextFilterApi) => (
      <div className="py-0.5 flex">
        <RecentFiltersDropdown
          recentFilters={recentFilters}
          activeFilter={filter.appliedFilter}
          onSelect={filter.replaceFilter}
          onRemove={removeFilter}
          onTogglePin={togglePin}
          onClear={clearFilters}
        />
      </div>
    ),
    [recentFilters, removeFilter, togglePin, clearFilters],
  );

  if (response == null) return undefined;
  const actionsDisabled = response.state !== "closed" && response.status >= 100;
  return {
    filterStateKey,
    onFilterApplied: addFilter,
    filterLeftSlot,
    footerActions: [
      <IconButton
        key="save"
        size="sm"
        icon="save"
        title="Save response to file"
        disabled={actionsDisabled}
        onClick={() => saveResponse.mutate()}
        className="border !border-border-subtle"
      />,
      <IconButton
        key="copy"
        size="sm"
        icon="copy"
        title="Copy response body"
        disabled={actionsDisabled}
        onClick={() => copyResponse.mutate()}
        className="border !border-border-subtle"
      />,
    ],
  };
}

function renderCopyButton(getText: () => Promise<string | null>) {
  return <CopyButton color="secondary" variant="border" size="xs" text={getText} />;
}

function getRedirectDropWarning(
  events: HttpResponseEvent[] | undefined,
): RedirectDropWarning | null {
  if (events == null || events.length === 0) return null;

  let droppedBodyCount = 0;
  const droppedHeaders = new Set<string>();
  for (const e of events) {
    const event = e.event;
    if (event.type !== "redirect") {
      continue;
    }

    if (event.dropped_body) {
      droppedBodyCount += 1;
    }
    for (const headerName of event.dropped_headers ?? []) {
      pushHeaderName(droppedHeaders, headerName);
    }
  }

  if (droppedBodyCount === 0 && droppedHeaders.size === 0) {
    return null;
  }

  return {
    droppedBodyCount,
    droppedHeaders: Array.from(droppedHeaders).sort(),
  };
}

function pushHeaderName(headers: Set<string>, headerName: string): void {
  const existing = Array.from(headers).find((h) => h.toLowerCase() === headerName.toLowerCase());
  if (existing == null) {
    headers.add(headerName);
  }
}

function getRedirectWarningLabel(warning: RedirectDropWarning): string {
  if (warning.droppedBodyCount > 0 && warning.droppedHeaders.length > 0) {
    return "Dropped body and headers";
  }
  if (warning.droppedBodyCount > 0) {
    return "Dropped body";
  }
  return "Dropped headers";
}
