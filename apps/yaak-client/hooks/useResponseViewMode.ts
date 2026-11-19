import { useLocalStorage } from "react-use";

const DEFAULT_VIEW_MODE = "pretty";

export type ResponseViewMode = "pretty" | "raw" | "lua";

export function useResponseViewMode(requestId?: string): [string, (m: ResponseViewMode) => void] {
  const [value, setValue] = useLocalStorage<ResponseViewMode>(`response_view_mode::${requestId}`);
  return [value ?? DEFAULT_VIEW_MODE, setValue];
}
