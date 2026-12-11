import protobuf from "protobufjs";

const widths: Record<string, readonly [least: number, beyond: number]> = {
  uint32: [0, 2 ** 32],
  fixed32: [0, 2 ** 32],
  int32: [-(2 ** 31), 2 ** 31],
  sint32: [-(2 ** 31), 2 ** 31],
  sfixed32: [-(2 ** 31), 2 ** 31],
  uint64: [0, 2 ** 64],
  fixed64: [0, 2 ** 64],
  int64: [-(2 ** 63), 2 ** 63],
  sint64: [-(2 ** 63), 2 ** 63],
  sfixed64: [-(2 ** 63), 2 ** 63],
};

const largest: Record<string, string> = {
  uint32: "4294967295",
  fixed32: "4294967295",
  int32: "2147483647",
  sint32: "2147483647",
  sfixed32: "2147483647",
  uint64: "18446744073709551615",
  fixed64: "18446744073709551615",
  int64: "9223372036854775807",
  sint64: "9223372036854775807",
  sfixed64: "9223372036854775807",
};

const neverBelowNothing = new Set(["held_still_at_most"]);

function shown(value: unknown): string {
  if (typeof value === "string") return `type string (${JSON.stringify(value)})`;
  if (value === null || typeof value !== "object") return `type ${typeof value} (${String(value)})`;
  return `an instance of ${value.constructor?.name ?? "Object"}`;
}

function refused(kind: "type" | "range", field: string, value: unknown, must: string): Error {
  const error =
    kind === "type"
      ? new TypeError(`The "${field}" argument must be of type number. Received ${shown(value)}`)
      : new RangeError(`The value of "${field}" is out of range. It must be ${must}. Received ${String(value)}`);
  return Object.assign(error, { code: kind === "type" ? "ERR_INVALID_ARG_TYPE" : "ERR_OUT_OF_RANGE" });
}

function number(field: string, name: string, type: string, value: unknown): void {
  const width = widths[type];
  if (width === undefined) return;
  if (typeof value !== "number") throw refused("type", field, value, "");
  if (!Number.isInteger(value)) throw refused("range", field, value, "an integer");
  const [least, beyond] = neverBelowNothing.has(name) ? [0, width[1]] : width;
  if (value < least || value >= beyond) throw refused("range", field, value, `>= ${least} && <= ${largest[type]}`);
}

function walk(type: protobuf.Type, message: Record<string, unknown>, path: string): void {
  for (const field of type.fieldsArray) {
    const value = message[field.name];
    if (value === undefined || value === null) continue;
    const named = path === "" ? field.name : `${path}.${field.name}`;
    const each = (one: unknown, at: string) => {
      if (field.resolvedType instanceof protobuf.Type) {
        if (typeof one === "object" && one !== null && !(one instanceof Uint8Array)) walk(field.resolvedType, one as Record<string, unknown>, at);
      } else if (!(field.resolvedType instanceof protobuf.Enum)) {
        number(at, field.name, field.type, one);
      }
    };
    if (field.map && typeof value === "object") for (const [key, one] of Object.entries(value)) each(one, `${named}[${JSON.stringify(key)}]`);
    else if (field.repeated && Array.isArray(value)) value.forEach((one, at) => each(one, `${named}[${at}]`));
    else each(value, named);
  }
}

/** Refuses, before anything is sent, a request with a number its field cannot carry as it was given. */
export function asGiven(root: protobuf.Root, path: string, request: object): void {
  const [service, name] = path.slice(1).split("/") as [string, string];
  const type = root.lookupService(service).methods[name]?.resolvedRequestType;
  if (type) walk(type, request as Record<string, unknown>, "");
}
