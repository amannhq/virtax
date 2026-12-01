import { describe, expect, test } from "bun:test";
import { proves } from "../src/api/types/certificates";

describe("an issuer proves names over DNS, over HTTP, or both", () => {
  test("from the list of challenges", () => {
    expect(proves({ challenges: ["http-01"] })).toBe("http");
    expect(proves({ challenges: ["dns-01"] })).toBe("dns");
    expect(proves({ challenges: ["dns-01", "http-01"] })).toBe("both");
  });

  test("from the single challenge an older control node answers with", () => {
    expect(proves({ challenge: "http-01" })).toBe("http");
    expect(proves({ challenge: "dns-01" })).toBe("dns");
  });

  test("the list wins when both are there", () => {
    expect(proves({ challenges: ["http-01", "dns-01"], challenge: "http-01" })).toBe("both");
  });
});
