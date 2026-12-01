import type { Bytes, Described, DiskId, Matching, PointId, Ref, Update } from "./common.js";

export interface Disk extends Described {
  readonly id: DiskId;
  readonly size: Bytes;
  /** Whether the disk can be used. A disk made by `create`, `copy` or from an image is not ready at first; `client.waitForReady(disk)` waits until it is. A machine refuses a disk that is not ready (`not-ready`). */
  readonly ready: boolean;
  readonly frozen: boolean;
  readonly from?: { readonly image: string } | { readonly disk: DiskId } | { readonly point: PointId };
  readonly own?: Bytes;
  /** Why a disk that is not ready yet is waiting, in plain words, while it waits. */
  readonly waiting?: string;
}

export interface Disks {
  /** Makes an empty disk. Answers at once with a disk that is not ready yet, while its worker makes its file system: wait with `client.waitForReady(disk)` before a machine uses it. */
  create(options: { size: Bytes } & Described): Promise<Disk>;

  /** Copies a disk. Answers at once with a copy that is not ready yet: wait with `client.waitForReady(copy)` before a machine uses it. */
  copy(disk: Ref<Disk>, options?: Described): Promise<Disk>;

  grow(disk: Ref<Disk>, options: { size: Bytes }): Promise<Disk>;

  get(disk: DiskId): Promise<Disk>;
  list(options?: { frozen?: boolean; unused?: boolean } & Matching): Promise<Disk[]>;
  update: Update<Disk>;
  remove(disk: Ref<Disk>): Promise<void>;
}
