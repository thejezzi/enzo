import { describe, expect, test } from "vite-plus/test";
import { isJsonBody } from "./mimeType";

describe("isJsonBody", () => {
  test("application/json with charset", () => {
    expect(isJsonBody("application/json; charset=utf-8", "not even json")).toEqual(true);
  });

  test("valid JSON under text/plain", () => {
    expect(isJsonBody("text/plain", '{"a":1}')).toEqual(true);
  });

  test("non-JSON body under text/plain", () => {
    expect(isJsonBody("text/plain", "hello world")).toEqual(false);
  });

  test("no content type with a JSON body", () => {
    expect(isJsonBody(null, '{"a":1}')).toEqual(true);
  });

  test("no content type and no body", () => {
    expect(isJsonBody(null, null)).toEqual(false);
  });

  test("binary body (not a string) with a JSON-like mime", () => {
    expect(isJsonBody("image/png", undefined)).toEqual(false);
  });

  test("array literal body", () => {
    expect(isJsonBody(null, "[1,2,3]")).toEqual(true);
  });

  test("number literal body", () => {
    expect(isJsonBody("text/plain", "42")).toEqual(true);
  });

  test("empty object body", () => {
    expect(isJsonBody(null, "{}")).toEqual(true);
  });

  test("empty body under application/json mime", () => {
    expect(isJsonBody("application/json", "")).toEqual(true);
  });

  test("uppercase or padded mime essence", () => {
    expect(isJsonBody("Application/JSON ; charset=UTF-8", null)).toEqual(true);
  });
});
