import { describe, expect, test } from "bun:test";
import { split, written } from "../src/ui/command-field";

describe("a command typed as one line is split as a shell splits it", () => {
  test("plain words at spaces", () => {
    expect(split("nginx -g daemon")).toEqual(["nginx", "-g", "daemon"]);
    expect(split("  a   b  ")).toEqual(["a", "b"]);
  });
  test("quotes keep spaces, and an empty pair is an empty argument", () => {
    expect(split(`nginx -g "daemon off;"`)).toEqual(["nginx", "-g", "daemon off;"]);
    expect(split(`echo 'it''s' ""`)).toEqual(["echo", "its", ""]);
  });
  test("a backslash takes the next character as it is, outside quotes and in double quotes", () => {
    expect(split(`a\\ b "c\\"d"`)).toEqual(["a b", `c"d`]);
    expect(split(`'a\\b'`)).toEqual(["a\\b"]);
  });
  test("$, *, ~, |, > and ; are plain characters", () => {
    expect(split("sh -c $HOME|cat>x;*~")).toEqual(["sh", "-c", "$HOME|cat>x;*~"]);
  });
  test("a quote that is not closed is wrong", () => {
    expect(split(`echo "open`)).toEqual({ wrong: "A quote is not closed" });
  });
  test("written back as one line, it splits to the same arguments", () => {
    for (const args of [["nginx", "-g", "daemon off;"], ["echo", "", `say "hi"`, "a\\b"], ["plain"]]) {
      expect(split(written(args))).toEqual(args);
    }
  });
});
