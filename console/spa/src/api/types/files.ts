import type { Conflict, Exhausted, Forbidden, Invalid, Missing, Rfc3339, Unavailable } from "./failures";
import type { Chunk } from "./init";
import type { Bytes } from "./machine";

export type Path = Uint8Array;

export type EntryType = "file" | "directory" | "symlink" | "other";

export type Entry = {
  name: Uint8Array;
  path: Path;
  type: EntryType;
  target?: EntryType;
  size: Bytes;
  mode: number;
  modified: Rfc3339;
  uid: number;
  gid: number;
  symlink?: Uint8Array;
};

export type NotFound = Missing<"nothing is at this path", { path: Path }>;
export type Denied = Forbidden<"the machine's user may not do this here", { path: Path }>;
export type Exists = Conflict<"something is at this path already", { path: Path }>;
export type IsDirectory = Conflict<"this is a directory", { path: Path }>;
export type NotDirectory = Conflict<"a part of the path is not a directory", { path: Path }>;
export type NotEmpty = Conflict<"the directory is not empty", { path: Path }>;
export type NotRegular = Conflict<"only a regular file can be read or written this way", { path: Path }>;
export type Busy = Conflict<"the path is in use, as a mount point is", { path: Path }>;
export type CrossDevice = Conflict<"the two paths are on different file systems", { path: Path }>;
export type ReadOnly = Conflict<"the file system cannot be written", { path: Path }>;
export type Loop = Invalid<"symlinks on the path lead in a circle", { path: Path }>;
export type TooLong = Invalid<"a name on the path is too long", { path: Path }>;
export type BadPath = Invalid<"this is not a path: it is empty or has a zero byte in it">;
export type SizeMismatch = Invalid<"fewer or more bytes arrived than the write said it would send", { said: Bytes; arrived: Bytes }>;
export type NoSpace = Exhausted<"the file system is full", { path: Path }>;
export type IoError = Unavailable<"the disk under the file system failed", { path: Path }>;

export type Walk = NotFound | Denied | NotDirectory | Loop | TooLong | BadPath | IoError;

export type Read = { entry: Entry } | Chunk | { end: { sent: Bytes } };
