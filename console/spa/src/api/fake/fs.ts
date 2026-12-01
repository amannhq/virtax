import type { Api } from "../api";
import type { Placed } from "../types/cluster";
import type { BadPath, Busy, Denied, Entry, IsDirectory, NotDirectory, NotFound, NotRegular, Path, Read, ReadOnly, TooLong, Loop, Walk } from "../types/files";
import { read, stream, write, type Ctx } from "./answer";
import { reachable, type Refusal } from "./inside";
import { treeOf, userOf } from "./logs";
import { type World } from "./state";
import { base, children, decode, encode, entry, normal, parent, walk, type Node, type Tree } from "./tree";

type Place = { machine: Placed; tree: Tree; user: string; path: string; given: Path };

const notFound = (path: Path): NotFound => ({ failure: "missing", reason: "nothing is at this path", path });
const denied = (path: Path): Denied => ({ failure: "forbidden", reason: "the machine's user may not do this here", path });
const isDirectory = (path: Path): IsDirectory => ({ failure: "conflict", reason: "this is a directory", path });
const notRegular = (path: Path): NotRegular => ({ failure: "conflict", reason: "only a regular file can be read or written this way", path });
const readOnly = (path: Path): ReadOnly => ({ failure: "conflict", reason: "the file system cannot be written", path });
const busy = (path: Path): Busy => ({ failure: "conflict", reason: "the path is in use, as a mount point is", path });
const badPath: BadPath = { failure: "invalid", reason: "this is not a path: it is empty or has a zero byte in it" };

const mounts = ["/", "/virtax", "/proc", "/sys", "/dev", "/run", "/tmp"];

function place(world: World, machine: string, given: Path): Place | Refusal | BadPath {
  const found = reachable(world, machine);
  if ("failure" in found) return found;
  const text = decode(given);
  if (text === "" || text.includes("\u0000")) return badPath;
  const tree = treeOf(world, found);
  return { machine: found, tree, user: userOf(world, found), path: normal(text, tree.home), given };
}

function resolved(at: Place, follow = true): { path: string; node?: Node } | Walk {
  const found = walk(at.tree, at.path, follow);
  if ("trouble" in found) {
    if (found.trouble === "loop") return { failure: "invalid", reason: "symlinks on the path lead in a circle", path: at.given } satisfies Loop;
    if (found.trouble === "too-long") return { failure: "invalid", reason: "a name on the path is too long", path: at.given } satisfies TooLong;
    return { failure: "conflict", reason: "a part of the path is not a directory", path: at.given } satisfies NotDirectory;
  }
  return found;
}

function mayRead(at: Place, node: Node): boolean {
  if (at.user === "root") return true;
  if (node.uid === 1000) return (node.mode & 0o400) !== 0;
  return (node.mode & 0o004) !== 0;
}

function mayWrite(at: Place, directory: string): boolean {
  if (at.user === "root") return true;
  const node = at.tree.nodes.get(directory);
  if (!node) return mayWrite(at, parent(directory));
  if (node.uid === 1000) return true;
  return (node.mode & 0o002) !== 0;
}

function writable(at: Place, path: string): boolean {
  return !at.tree.readOnly.some((root) => path === root || path.startsWith(`${root}/`));
}

function makeParents(at: Place, path: string, mode: number): void {
  const parts = path.split("/").filter((part) => part !== "");
  let here = "";
  for (const part of parts) {
    here += `/${part}`;
    if (!at.tree.nodes.has(here)) at.tree.nodes.set(here, { type: "directory", mode, modified: new Date().toISOString(), uid: at.user === "root" ? 0 : 1000, gid: at.user === "root" ? 0 : 1000 });
  }
}

function touch(at: Place, path: string): void {
  const directory = at.tree.nodes.get(parent(path));
  if (directory) directory.modified = new Date().toISOString();
}

export function fsArea(ctx: Ctx): Api["fs"] {
  return {
    read: (request) =>
      stream<Read, never, Walk | IsDirectory | NotRegular | Refusal>(ctx, (world, out) => {
        const at = place(world, request.machine, request.path);
        if ("failure" in at) return out.end(at);
        const found = resolved(at);
        if ("failure" in found) return out.end(found);
        if (!found.node) return out.end(notFound(request.path));
        if (found.node.type === "directory") return out.end(isDirectory(request.path));
        if (found.node.type !== "file") return out.end(notRegular(request.path));
        if (!mayRead(at, found.node)) return out.end(denied(request.path));
        const linked = walk(at.tree, at.path, false);
        out.item({ entry: entry(at.tree, "trouble" in linked ? found.path : linked.path, decode(request.path)) });
        const offset = request.offset ?? 0;
        const bytes = found.node.bytes.slice(offset, request.length !== undefined ? offset + request.length : undefined);
        let sent = 0;
        const next = (): void => {
          if (sent >= bytes.length) {
            out.item({ end: { sent } });
            out.end();
            return;
          }
          const chunk = bytes.slice(sent, sent + 65536);
          sent += chunk.length;
          out.item({ bytes: chunk });
          out.after(15, next);
        };
        next();
      }),
    write: (request) =>
      write(ctx, async (world) => {
        const at = place(world, request.machine, request.path);
        if ("failure" in at) return at;
        const chunks: Uint8Array[] = [];
        for await (const chunk of request.bytes) chunks.push(chunk.bytes);
        const arrived = chunks.reduce((total, chunk) => total + chunk.length, 0);
        if (request.size !== undefined && request.size !== arrived) return { failure: "invalid" as const, reason: "fewer or more bytes arrived than the write said it would send" as const, said: request.size, arrived };
        const found = resolved(at);
        if ("failure" in found) return found;
        if (found.node?.type === "directory") return isDirectory(request.path);
        if (found.node && found.node.type !== "file") return notRegular(request.path);
        if (!writable(at, found.path)) return readOnly(request.path);
        if (found.node ? !mayRead(at, found.node) || (at.user !== "root" && found.node.uid !== 1000) : !mayWrite(at, parent(found.path))) return denied(request.path);
        const bytes = new Uint8Array(arrived);
        let offset = 0;
        for (const chunk of chunks) {
          bytes.set(chunk, offset);
          offset += chunk.length;
        }
        makeParents(at, parent(found.path), 0o755);
        const owner = at.user === "root" ? 0 : 1000;
        const previous = found.node?.type === "file" ? found.node : undefined;
        at.tree.nodes.set(found.path, {
          type: "file",
          bytes,
          mode: request.mode ?? previous?.mode ?? 0o644,
          modified: new Date().toISOString(),
          uid: previous?.uid ?? owner,
          gid: previous?.gid ?? owner,
        });
        touch(at, found.path);
        return entry(at.tree, found.path, decode(request.path));
      }),
    stat: (request) =>
      read(ctx, (world) => {
        const at = place(world, request.machine, request.path);
        if ("failure" in at) return at;
        const found = resolved(at, false);
        if ("failure" in found) return found;
        if (!found.node) return notFound(request.path);
        return entry(at.tree, found.path, decode(request.path));
      }),
    list: (request) =>
      stream<Entry, never, Walk | Refusal>(ctx, (world, out) => {
        const at = place(world, request.machine, request.path);
        if ("failure" in at) return out.end(at);
        const found = resolved(at);
        if ("failure" in found) return out.end(found);
        if (!found.node) return out.end(notFound(request.path));
        if (found.node.type !== "directory") return out.end({ failure: "conflict", reason: "a part of the path is not a directory", path: request.path });
        if (!mayRead(at, found.node)) return out.end(denied(request.path));
        const given = decode(request.path).replace(/\/+$/, "");
        const entries = children(at.tree, found.path).map((path) => entry(at.tree, path, `${given === "" ? "" : given}/${base(path)}`));
        let index = 0;
        const next = (): void => {
          for (const each of entries.slice(index, index + 50)) out.item(each);
          index += 50;
          if (index >= entries.length) out.end();
          else out.after(10, next);
        };
        next();
      }),
    mkdir: (request) =>
      write(ctx, (world) => {
        const at = place(world, request.machine, request.path);
        if ("failure" in at) return at;
        const found = resolved(at);
        if ("failure" in found) return found;
        if (found.node) {
          if (found.node.type === "directory") return entry(at.tree, found.path, decode(request.path));
          return { failure: "conflict" as const, reason: "something is at this path already" as const, path: request.path };
        }
        if (!writable(at, found.path)) return readOnly(request.path);
        if (!mayWrite(at, parent(found.path))) return denied(request.path);
        makeParents(at, found.path, request.mode ?? 0o755);
        touch(at, found.path);
        return entry(at.tree, found.path, decode(request.path));
      }),
    remove: (request) =>
      write(ctx, (world) => {
        const at = place(world, request.machine, request.path);
        if ("failure" in at) return at;
        const found = resolved(at, false);
        if ("failure" in found) return found;
        if (!found.node) return notFound(request.path);
        if (mounts.includes(found.path)) return busy(request.path);
        if (!writable(at, found.path)) return readOnly(request.path);
        if (!mayWrite(at, parent(found.path))) return denied(request.path);
        if (found.node.type === "directory") {
          const inside = [...at.tree.nodes.keys()].filter((path) => path.startsWith(`${found.path}/`));
          if (!request.recursive) return inside.length > 0 ? { failure: "conflict" as const, reason: "the directory is not empty" as const, path: request.path } : isDirectory(request.path);
          for (const path of inside) at.tree.nodes.delete(path);
        }
        at.tree.nodes.delete(found.path);
        touch(at, found.path);
        return { removed: request.path };
      }),
    rename: (request) =>
      write(ctx, (world) => {
        const from = place(world, request.machine, request.from);
        if ("failure" in from) return from;
        const to = place(world, request.machine, request.to);
        if ("failure" in to) return to;
        const source = resolved(from, false);
        if ("failure" in source) return source;
        if (!source.node) return notFound(request.from);
        const target = resolved(to, false);
        if ("failure" in target) return target;
        if (mounts.includes(source.path)) return busy(request.from);
        if (!writable(from, source.path) || !writable(to, target.path)) return readOnly(writable(from, source.path) ? request.to : request.from);
        if (!mayWrite(from, parent(source.path)) || !mayWrite(to, parent(target.path))) return denied(request.to);
        if (!to.tree.nodes.has(parent(target.path))) return notFound(request.to);
        if (target.node) {
          if (request.overwrite === false) return { failure: "conflict" as const, reason: "something is at this path already" as const, path: request.to };
          if (target.node.type === "directory" && [...to.tree.nodes.keys()].some((path) => path.startsWith(`${target.path}/`))) {
            return { failure: "conflict" as const, reason: "the directory is not empty" as const, path: request.to };
          }
        }
        if (target.path === source.path) return entry(from.tree, source.path, decode(request.to));
        if (target.path.startsWith(`${source.path}/`)) return busy(request.to);
        const moved = [...from.tree.nodes.entries()].filter(([path]) => path === source.path || path.startsWith(`${source.path}/`));
        for (const [path] of moved) from.tree.nodes.delete(path);
        for (const [path, node] of moved) from.tree.nodes.set(target.path + path.slice(source.path.length), node);
        touch(from, source.path);
        touch(from, target.path);
        return entry(from.tree, target.path, decode(request.to));
      }),
    realpath: (request) =>
      read(ctx, (world) => {
        const at = place(world, request.machine, request.path);
        if ("failure" in at) return at;
        const found = walk(at.tree, at.path, true);
        if ("trouble" in found) {
          if (found.trouble === "loop") return { failure: "invalid" as const, reason: "symlinks on the path lead in a circle" as const, path: request.path };
          if (found.trouble === "too-long") return { failure: "invalid" as const, reason: "a name on the path is too long" as const, path: request.path };
          return { path: encode(at.path) };
        }
        return { path: encode(found.path) };
      }),
  };
}
