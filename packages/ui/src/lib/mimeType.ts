import { MIMEType } from "whatwg-mimetype";

export function isJSON(content: string | null | undefined): boolean {
  if (typeof content !== "string") return false;

  try {
    JSON.parse(content);
    return true;
  } catch {
    return false;
  }
}

/**
 * True when a response body should offer JSON handling (like the Lua view): its MIME essence is
 * `application/json`, or the body parses as JSON (bodies often arrive as `text/plain` or with no
 * content type at all). Parsing the body per call is fine: it's already in memory and JSON.parse
 * is fast; any JSON literal counts, primitives included.
 */
export function isJsonBody(
  mimeType: string | null | undefined,
  body: string | null | undefined,
): boolean {
  try {
    const essence = mimeType?.split(";")[0]?.trim().toLowerCase();
    if (essence === "application/json") return true;
    return isJSON(body);
  } catch {
    return false;
  }
}

export function isProbablyTextContentType(contentType: string | null): boolean {
  if (contentType == null) return false;

  const mimeType = getMimeTypeFromContentType(contentType).essence;
  const normalized = mimeType.toLowerCase();

  // Check if it starts with "text/"
  if (normalized.startsWith("text/")) {
    return true;
  }

  // Common text mimetypes and suffixes
  return [
    "application/json",
    "application/xml",
    "application/javascript",
    "application/yaml",
    "+json",
    "+xml",
    "+yaml",
    "+text",
  ].some((textType) => normalized === textType || normalized.endsWith(textType));
}

export function getMimeTypeFromContentType(contentType: string): MIMEType {
  try {
    return new MIMEType(contentType);
  } catch {
    return new MIMEType("text/plain");
  }
}
