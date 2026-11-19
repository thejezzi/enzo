import type { HttpBodyLoader, TextViewerProps } from "@yaakapp-internal/ui";
import { useEditorHost } from "@yaakapp-internal/ui";
import type { HttpResponse } from "@yaakapp-internal/models";
import { tryFormatJsonLua } from "../../lib/formatters";

/** Renders a JSON response body through the pharago Lua formatter engine
 * (backend RPC `cmd_lua_format_json`; shown when the response pane's "Lua"
 * view mode is active) */
export function LuaBodyViewer({
  response,
  body,
}: {
  response: HttpResponse;
  body: HttpBodyLoader;
}) {
  const { TextViewer } = useEditorHost();
  const rawTextBody = body.useText();

  if (rawTextBody.isLoading) return null;

  const formatText: TextViewerProps["formatText"] = async (text) => tryFormatJsonLua(text);

  return (
    <TextViewer
      text={rawTextBody.data ?? ""}
      language="json"
      stateKey={`response.body.${response.id}`}
      pretty
      className="-mr-2 bg-surface"
      formatText={formatText}
      filterText={body.filterText}
      filterStateKey={`response.body.${response.id}`}
    />
  );
}
