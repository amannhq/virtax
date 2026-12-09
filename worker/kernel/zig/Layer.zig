const abi = @import("abi.zig");
const kernel = @import("kernel.zig");
const list = @import("list.zig");
const Away = @import("Away.zig");

const Layer = @This();

pub const Origin = enum { file, received, kept };
pub const Error = error{ OutOfMemory, Unreadable };

name: abi.Name,
is: abi.Is,
origin: Origin,
store: *kernel.Store,
file: ?*kernel.File,
pages: u64,
whole: bool,
filling: bool,
listed: bool,
touched: [*]u64,
under: u32,
refs: u32,
next: ?*Layer,

pub var all: ?*Layer = null;

/// How many references one command of the module hands over to be dropped
/// after its lock is released: a region's removal drops one for each layer
/// of its chain, its own included, and one more for its own layer's listing.
pub const later_most = abi.most_layers + 1;

/// The references handed over under the module's lock, to be dropped after
/// it: the last reference to a layer frees every page it holds, which takes
/// as long as the layer is large, and no other machine's work waits on the
/// module's lock for that. One entry for each reference, so a layer may be
/// in it twice. Only touched under the lock.
var later_layers: [later_most]*Layer = undefined;
var later_count: usize = 0;

/// What one command handed over, taken from under the lock.
pub const Later = struct {
    layers: [later_most]*Layer,
    count: usize,
};

pub fn find(wanted: *const abi.Name) ?*Layer {
    return list.find(Layer, all, wanted);
}

pub fn create(name: abi.Name, is: abi.Is, origin: Origin, pages: u64) ?*Layer {
    const layer = kernel.heap.make(Layer) orelse return null;
    const touched = kernel.heap.words(@max(1, (pages + 63) / 64)) orelse {
        kernel.heap.free(layer);
        return null;
    };
    layer.* = .{
        .name = name,
        .is = is,
        .origin = origin,
        .store = kernel.store.new() orelse {
            kernel.heap.free(touched);
            kernel.heap.free(layer);
            return null;
        },
        .file = null,
        .pages = pages,
        .whole = origin != .received,
        .filling = false,
        .listed = true,
        .touched = touched,
        .under = 0,
        .refs = 1,
        .next = all,
    };
    all = layer;
    return layer;
}

pub fn hold(layer: *Layer) void {
    _ = @atomicRmw(u32, &layer.refs, .Add, 1, .monotonic);
}

pub fn put(layer: *Layer) void {
    if (@atomicRmw(u32, &layer.refs, .Sub, 1, .acq_rel) != 1) return;
    kernel.store.free(layer.store);
    if (layer.file) |file| kernel.file.close(file);
    kernel.heap.free(layer.touched);
    kernel.heap.free(layer);
}

pub fn unlist(layer: *Layer) void {
    list.unlink(Layer, "next", &all, layer);
    @atomicStore(bool, &layer.listed, false, .release);
    Away.unlisted(layer);
    layer.put();
}

/// As [`unlist`], under the module's lock, its last reference dropped only
/// once the lock is released.
pub fn unlistLater(layer: *Layer) void {
    list.unlink(Layer, "next", &all, layer);
    @atomicStore(bool, &layer.listed, false, .release);
    Away.unlisted(layer);
    layer.putLater();
}

/// Hands a reference to `layer` over to be dropped once the module's lock is
/// released ([`takeLater`], [`putAll`]); called under the lock. Past
/// `later_most` in one command, as only the module's unloading comes to, it
/// is dropped at once.
pub fn putLater(layer: *Layer) void {
    if (later_count == later_most) {
        layer.put();
        return;
    }
    later_layers[later_count] = layer;
    later_count += 1;
}

/// The references handed over under the lock, taken under it.
pub fn takeLater() Later {
    const taken: Later = .{ .layers = later_layers, .count = later_count };
    later_count = 0;
    return taken;
}

/// Drops the references taken, with the module's lock not held.
pub fn putAll(later: *const Later) void {
    for (later.layers[0..later.count]) |layer| layer.put();
}

pub fn isListed(layer: *const Layer) bool {
    return @atomicLoad(bool, &layer.listed, .acquire);
}

pub fn touch(layer: *Layer, index: u64) void {
    if (index >= layer.pages) return;
    const bit = @as(u64, 1) << @intCast(index % 64);
    if (@atomicLoad(u64, &layer.touched[index / 64], .monotonic) & bit != 0) return;
    _ = @atomicRmw(u64, &layer.touched[index / 64], .Or, bit, .monotonic);
}

pub fn isTouched(layer: *const Layer, index: u64) bool {
    if (index >= layer.pages) return false;
    const bit = @as(u64, 1) << @intCast(index % 64);
    return @atomicLoad(u64, &layer.touched[index / 64], .monotonic) & bit != 0;
}

pub fn untouch(layer: *Layer, index: u64) bool {
    if (index >= layer.pages) return false;
    const bit = @as(u64, 1) << @intCast(index % 64);
    return @atomicRmw(u64, &layer.touched[index / 64], .And, ~bit, .monotonic) & bit != 0;
}

pub fn isWhole(layer: *const Layer) bool {
    return @atomicLoad(bool, &layer.whole, .acquire);
}

pub fn markWhole(layer: *Layer) void {
    @atomicStore(bool, &layer.whole, true, .release);
}

pub fn keep(layer: *Layer, index: u64, page: *kernel.Page) Error!?*kernel.Page {
    var failed: c_int = 0;
    const found = kernel.store.offer(layer.store, index, page, &failed);
    if (found != page) kernel.page.put(page);
    if (failed != 0) return error.OutOfMemory;
    layer.touch(index);
    return found;
}

pub fn lookup(layer: *Layer, index: u64) Error!?*kernel.Page {
    const found = switch (layer.origin) {
        .file => try layer.fromFile(index),
        .received, .kept => try layer.fromStore(index),
    };
    if (found != null) layer.touch(index);
    return found;
}

fn fromStore(layer: *Layer, index: u64) Error!?*kernel.Page {
    if (kernel.store.get(layer.store, index)) |page| return page;
    const slot = kernel.store.slot(layer.store, index);
    if (slot == 0) return null;
    return Away.bring(layer, index, slot - 1);
}

fn fromFile(layer: *Layer, index: u64) Error!?*kernel.Page {
    if (index >= layer.pages) return null;
    if (kernel.store.get(layer.store, index)) |page| return page;
    if (kernel.store.isAbsent(layer.store, index)) return null;
    const page = kernel.page.new() orelse return error.OutOfMemory;
    const read = kernel.file.readPage(layer.file.?, index, page);
    if (read <= 0) {
        kernel.page.put(page);
        if (read < 0) return error.Unreadable;
        kernel.store.markAbsent(layer.store, index);
        return null;
    }
    return layer.keep(index, page);
}
