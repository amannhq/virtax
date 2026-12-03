const abi = @import("abi.zig");
const kernel = @import("kernel.zig");
const list = @import("list.zig");
const names = @import("names.zig");
const Region = @import("Region.zig");

const Memory = @This();

name: abi.Name,
inode: *kernel.Inode,
pages: u64,
regions: ?*Region,
takers: u32,
/// Takes that are sealed: while any is, write() refuses the memory's regions.
sealed_takes: u32,
/// write() calls laying into the memory's regions now.
laying: u32,
next: ?*Memory,

pub var all: ?*Memory = null;

pub fn find(wanted: *const abi.Name) ?*Memory {
    return list.find(Memory, all, wanted);
}

pub fn create(name: abi.Name) ?*Memory {
    const memory = kernel.heap.make(Memory) orelse return null;
    memory.* = .{
        .name = name,
        .inode = kernel.inode.new() orelse {
            kernel.heap.free(memory);
            return null;
        },
        .pages = 0,
        .regions = null,
        .takers = 0,
        .sealed_takes = 0,
        .laying = 0,
        .next = all,
    };
    all = memory;
    return memory;
}

pub fn destroy(memory: *Memory) void {
    kernel.inode.free(memory.inode);
    kernel.heap.free(memory);
}

pub fn overlaps(memory: *const Memory, first: u64, pages: u64) bool {
    var other = memory.regions;
    while (other) |mapped| : (other = mapped.sibling) {
        const start = mapped.firstPage();
        if (first < start + mapped.pages and start < first + pages) return true;
    }
    return false;
}

pub fn add(memory: *Memory, region: *Region, at: u64) void {
    region.memory = memory;
    region.at = at;
    region.sibling = memory.regions;
    @atomicStore(?*Region, &memory.regions, region, .release);
    memory.pages = @max(memory.pages, region.firstPage() + region.pages);
}

pub fn drop(memory: *Memory, region: *Region) void {
    list.unlink(Region, "sibling", &memory.regions, region);
    if (memory.regions == null) {
        list.unlink(Memory, "next", &all, memory);
        memory.destroy();
    } else {
        memory.pages = memory.extent();
    }
}

fn extent(memory: *const Memory) u64 {
    var pages: u64 = 0;
    var mapped = memory.regions;
    while (mapped) |found| : (mapped = found.sibling) pages = @max(pages, found.firstPage() + found.pages);
    return pages;
}

pub fn locate(memory: *const Memory, offset: u64, index: *u64) ?*Region {
    var region = @atomicLoad(?*Region, &memory.regions, .acquire);
    while (region) |mapped| : (region = @atomicLoad(?*Region, &mapped.sibling, .acquire)) {
        const first = mapped.firstPage();
        if (offset >= first and offset < first + mapped.pages) {
            index.* = offset - first;
            return mapped;
        }
    }
    return null;
}

/// Held while a region of this memory is read without the module's lock:
/// a region whose memory is taken is not removed.
pub fn pin(memory: *Memory) void {
    _ = @atomicRmw(u32, &memory.takers, .Add, 1, .acq_rel);
}

pub fn unpin(memory: *Memory) void {
    _ = @atomicRmw(u32, &memory.takers, .Sub, 1, .acq_rel);
}

pub fn isTaken(memory: *Memory) bool {
    return @atomicLoad(u32, &memory.takers, .acquire) != 0;
}

/// Whether a sealed take has the memory: then a vmm may run it, and nothing
/// is laid into it. Under the module's lock.
pub fn isSealed(memory: *Memory) bool {
    return @atomicLoad(u32, &memory.sealed_takes, .acquire) != 0;
}

/// A write() begins laying into the memory, under the module's lock and
/// only while it is not sealed; `endLaying` ends it.
pub fn beginLaying(memory: *Memory) void {
    _ = @atomicRmw(u32, &memory.laying, .Add, 1, .acq_rel);
}

pub fn endLaying(memory: *Memory) void {
    _ = @atomicRmw(u32, &memory.laying, .Sub, 1, .acq_rel);
}

export fn virtax_memory_take(name: *const abi.Name, size: *u64, inode: **kernel.Inode, open: bool) callconv(.c) ?*Memory {
    kernel.lock.hold();
    defer kernel.lock.release();
    if (!names.isValid(name)) return null;
    const memory = find(name) orelse return null;
    _ = @atomicRmw(u32, &memory.takers, .Add, 1, .acq_rel);
    if (!open) _ = @atomicRmw(u32, &memory.sealed_takes, .Add, 1, .acq_rel);
    size.* = memory.pages * kernel.page_size;
    inode.* = memory.inode;
    return memory;
}

export fn virtax_memory_give(memory: *Memory, open: bool) callconv(.c) void {
    if (!open) _ = @atomicRmw(u32, &memory.sealed_takes, .Sub, 1, .acq_rel);
    _ = @atomicRmw(u32, &memory.takers, .Sub, 1, .acq_rel);
}

/// An open take is sealed: under the module's lock, so that a write()
/// that checked before is counted in `laying` and one after is refused.
export fn virtax_memory_sealed(memory: *Memory) callconv(.c) void {
    kernel.lock.hold();
    defer kernel.lock.release();
    _ = @atomicRmw(u32, &memory.sealed_takes, .Add, 1, .acq_rel);
}

/// Returns once no write() lays into the memory: after its seal, none begins.
export fn virtax_memory_laid(memory: *Memory) callconv(.c) void {
    while (@atomicLoad(u32, &memory.laying, .acquire) != 0) kernel.nap();
}
