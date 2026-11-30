const std = @import("std");
const abi = @import("abi.zig");

pub const panic = std.debug.no_panic;

const page_size = 4096;
const EPERM = 1;
const ENOENT = 2;
const EIO = 5;
const ENOMEM = 12;
const EFAULT = 14;
const EBUSY = 16;
const EINVAL = 22;
const ENOTTY = 25;
const ENOSPC = 28;

const bucket_bits = 8;
const buckets = 1 << bucket_bits;
const chunk_shift = 6;

extern fn virtax_parallel(work: *const fn (*anyopaque, u32, u32) callconv(.c) void, context: *anyopaque, parts: u32) void;
extern fn virtax_alloc(size: usize) ?*anyopaque;
extern fn virtax_free(pointer: ?*anyopaque) void;
extern fn virtax_lock() void;
extern fn virtax_unlock() void;
extern fn virtax_buckets_new(count: u32) ?*anyopaque;
extern fn virtax_buckets_free(table: *anyopaque) void;
extern fn virtax_bucket_lock(table: *anyopaque, bucket: u32) void;
extern fn virtax_bucket_unlock(table: *anyopaque, bucket: u32) void;
extern fn virtax_store_new() ?*anyopaque;
extern fn virtax_store_free(store: *anyopaque) void;
extern fn virtax_store_get(store: *anyopaque, index: u64) ?*anyopaque;
extern fn virtax_store_absent(store: *anyopaque, index: u64) bool;
extern fn virtax_store_offer(store: *anyopaque, index: u64, page: *anyopaque, failed: *c_int) ?*anyopaque;
extern fn virtax_store_mark_absent(store: *anyopaque, index: u64) void;
extern fn virtax_store_next(store: *anyopaque, index: *u64) bool;
extern fn virtax_store_export(store: *anyopaque, file: *anyopaque) c_int;
extern fn virtax_page_new() ?*anyopaque;
extern fn virtax_page_copy(to: *anyopaque, from: *anyopaque) void;
extern fn virtax_page_put(page: *anyopaque) void;
extern fn virtax_page_mapped(page: *anyopaque) bool;
extern fn virtax_zero_page() *anyopaque;
extern fn virtax_insert(fault: *anyopaque, page: *anyopaque, write: bool) u32;
extern fn virtax_file_open(path: [*:0]const u8, write: bool, size: *u64) ?*anyopaque;
extern fn virtax_file_close(file: *anyopaque) void;
extern fn virtax_file_page(file: *anyopaque, index: u64, page: *anyopaque) c_int;
extern fn virtax_file_data(file: *anyopaque, from: u64, data: *u64, hole: *u64) bool;
extern fn virtax_inode_new() ?*anyopaque;
extern fn virtax_inode_free(inode: *anyopaque) void;
extern fn virtax_zap(inode: *anyopaque, first: u64, count: u64) void;
extern fn virtax_copy_to_user(to: u64, from: *const anyopaque, size: usize) c_int;

const Origin = enum { file, received, kept };

const Layer = struct {
    name: abi.Name,
    is: abi.Is,
    origin: Origin,
    store: *anyopaque,
    file: ?*anyopaque,
    pages: u64,
    whole: bool,
    filling: bool,
    under: u32,
    refs: u32,
    next: ?*Layer,
};

const Chain = struct {
    depth: u32,
    layers: [abi.most_layers]*Layer,

    fn top(chain: *const Chain) *Layer {
        return chain.layers[chain.depth - 1];
    }
};

const Region = struct {
    name: abi.Name,
    pages: u64,
    chain: *Chain,
    written: [*]u64,
    writable: [*]u64,
    words: u64,
    table: *anyopaque,
    memory: ?*Memory,
    at: u64,
    next: ?*Region,
    sibling: ?*Region,
};

const Memory = struct {
    name: abi.Name,
    inode: *anyopaque,
    pages: u64,
    regions: ?*Region,
    takers: u32,
    next: ?*Memory,
};

var layers: ?*Layer = null;
var regions: ?*Region = null;
var memories: ?*Memory = null;
var made: u64 = 0;

fn make(comptime T: type) ?*T {
    return @ptrCast(@alignCast(virtax_alloc(@sizeOf(T)) orelse return null));
}

fn valid(name: *const abi.Name) bool {
    return name[0] != 0 and name[abi.name_size - 1] == 0;
}

fn same(a: *const abi.Name, b: *const abi.Name) bool {
    return std.mem.eql(u8, a, b);
}

fn findLayer(name: *const abi.Name) ?*Layer {
    var layer = layers;
    while (layer) |found| : (layer = found.next) {
        if (same(&found.name, name)) return found;
    }
    return null;
}

fn findRegion(name: *const abi.Name) ?*Region {
    var region = regions;
    while (region) |found| : (region = found.next) {
        if (same(&found.name, name)) return found;
    }
    return null;
}

fn findMemory(name: *const abi.Name) ?*Memory {
    var memory = memories;
    while (memory) |found| : (memory = found.next) {
        if (same(&found.name, name)) return found;
    }
    return null;
}

fn named(prefix: []const u8) abi.Name {
    var name = std.mem.zeroes(abi.Name);
    while (true) {
        made += 1;
        @memcpy(name[0..prefix.len], prefix);
        var digits: [20]u8 = undefined;
        var count: usize = 0;
        var value = made;
        while (true) {
            digits[count] = @intCast('0' + value % 10);
            count += 1;
            value /= 10;
            if (value == 0) break;
        }
        for (0..count) |index| name[prefix.len + index] = digits[count - 1 - index];
        @memset(name[prefix.len + count ..], 0);
        if (findLayer(&name) == null and findRegion(&name) == null) return name;
    }
}

fn newLayer(name: abi.Name, is: abi.Is, origin: Origin, pages: u64) ?*Layer {
    const layer = make(Layer) orelse return null;
    layer.* = .{
        .name = name,
        .is = is,
        .origin = origin,
        .store = virtax_store_new() orelse {
            virtax_free(layer);
            return null;
        },
        .file = null,
        .pages = pages,
        .whole = origin != .received,
        .filling = false,
        .under = 0,
        .refs = 1,
        .next = layers,
    };
    layers = layer;
    return layer;
}

fn hold(layer: *Layer) void {
    _ = @atomicRmw(u32, &layer.refs, .Add, 1, .monotonic);
}

fn put(layer: *Layer) void {
    if (@atomicRmw(u32, &layer.refs, .Sub, 1, .acq_rel) != 1) return;
    virtax_store_free(layer.store);
    if (layer.file) |file| virtax_file_close(file);
    virtax_free(layer);
}

fn unlist(layer: *Layer) void {
    var link = &layers;
    while (link.*) |found| : (link = &found.next) {
        if (found == layer) {
            link.* = found.next;
            break;
        }
    }
    put(layer);
}

fn isWhole(layer: *const Layer) bool {
    return @atomicLoad(bool, &layer.whole, .acquire);
}

fn describe(region: *const Region, into: *abi.Region) void {
    const chain = region.chain;
    into.* = std.mem.zeroes(abi.Region);
    into.name = region.name;
    into.size = region.pages * page_size;
    into.depth = chain.depth;
    for (chain.layers[0..chain.depth], 0..) |layer, index| {
        into.chain[index] = .{ .name = layer.name, .is = layer.is, .reserved = 0 };
    }
}

fn zapRegion(region: *const Region, first: u64, count: u64) void {
    if (region.memory) |memory| virtax_zap(memory.inode, region.at / page_size + first, count);
}

fn bucketOf(index: u64) u32 {
    return @intCast(((index >> chunk_shift) *% 0x9e3779b97f4a7c15) >> (64 - bucket_bits));
}

const Fault = error{ OutOfMemory, Unreadable };

fn kept(store: *anyopaque, index: u64, page: *anyopaque) Fault!?*anyopaque {
    var failed: c_int = 0;
    const found = virtax_store_offer(store, index, page, &failed);
    if (found != page) virtax_page_put(page);
    if (failed != 0) return error.OutOfMemory;
    return found;
}

fn provided(layer: *Layer, index: u64) Fault!?*anyopaque {
    if (index >= layer.pages) return null;
    if (virtax_store_get(layer.store, index)) |page| return page;
    if (virtax_store_absent(layer.store, index)) return null;
    const page = virtax_page_new() orelse return error.OutOfMemory;
    const read = virtax_file_page(layer.file.?, index, page);
    if (read <= 0) {
        virtax_page_put(page);
        if (read < 0) return error.Unreadable;
        virtax_store_mark_absent(layer.store, index);
        return null;
    }
    return kept(layer.store, index, page);
}

fn look(layer: *Layer, index: u64) Fault!?*anyopaque {
    return switch (layer.origin) {
        .file => provided(layer, index),
        .received, .kept => virtax_store_get(layer.store, index),
    };
}

fn below(chain: *const Chain, index: u64, depth: u32) Fault!?*anyopaque {
    var level = depth;
    while (level > 0) {
        level -= 1;
        if (try look(chain.layers[level], index)) |page| return page;
    }
    return null;
}

const Owned = struct { page: *anyopaque, displaced: ?*anyopaque };

fn owned(chain: *const Chain, index: u64) Fault!Owned {
    const top = chain.top();
    if (virtax_store_get(top.store, index)) |page| return .{ .page = page, .displaced = null };
    const page = virtax_page_new() orelse return error.OutOfMemory;
    const from = below(chain, index, chain.depth - 1) catch |failure| {
        virtax_page_put(page);
        return failure;
    };
    if (from) |original| virtax_page_copy(page, original);
    const found = (try kept(top.store, index, page)) orelse return error.OutOfMemory;
    return .{ .page = found, .displaced = if (found == page) from orelse virtax_zero_page() else null };
}

fn locate(memory: *const Memory, offset: u64, index: *u64) ?*Region {
    var region = @atomicLoad(?*Region, &memory.regions, .acquire);
    while (region) |mapped| : (region = @atomicLoad(?*Region, &mapped.sibling, .acquire)) {
        const first = mapped.at / page_size;
        if (offset >= first and offset < first + mapped.pages) {
            index.* = offset - first;
            return mapped;
        }
    }
    return null;
}

fn served(region: *Region, index: u64, fault: *anyopaque, write: bool, current: ?*anyopaque) Fault!u32 {
    const chain = @atomicLoad(*Chain, &region.chain, .acquire);
    if (!write) {
        const page = (try below(chain, index, chain.depth)) orelse virtax_zero_page();
        return virtax_insert(fault, page, false);
    }
    const own = try owned(chain, index);
    const bit = @as(u64, 1) << @intCast(index % 64);
    _ = @atomicRmw(u64, &region.written[index / 64], .Or, bit, .monotonic);
    _ = @atomicRmw(u64, &region.writable[index / 64], .Or, bit, .monotonic);
    const stale = if (current) |mapped|
        mapped != own.page
    else if (own.displaced) |displaced|
        virtax_page_mapped(displaced)
    else
        false;
    if (stale) zapRegion(region, index, 1);
    return virtax_insert(fault, own.page, true);
}

export fn virtax_fault(memory: *Memory, offset: u64, fault: *anyopaque, write: bool, current: ?*anyopaque) callconv(.c) c_int {
    var index: u64 = 0;
    const region = locate(memory, offset, &index) orelse return -EFAULT;
    const bucket = bucketOf(index);
    virtax_bucket_lock(region.table, bucket);
    defer virtax_bucket_unlock(region.table, bucket);
    const answer = served(region, index, fault, write, current) catch |failure| return switch (failure) {
        error.OutOfMemory => -ENOMEM,
        error.Unreadable => -EIO,
    };
    return @intCast(answer);
}

fn importLayer(argument: *abi.Import) c_int {
    if (!valid(&argument.layer) or argument.from[0] == 0 or argument.from[abi.path_size - 1] != 0) return -EINVAL;
    if (findLayer(&argument.layer) != null) {
        argument.failure = .layer_exists;
        return 0;
    }
    var size: u64 = 0;
    const file = virtax_file_open(@ptrCast(&argument.from), false, &size) orelse return -ENOENT;
    const layer = newLayer(argument.layer, .provided, .file, (size + page_size - 1) / page_size) orelse {
        virtax_file_close(file);
        return -ENOMEM;
    };
    layer.file = file;
    argument.failure = .none;
    return 0;
}

fn receiveLayer(argument: *abi.Receive) c_int {
    if (!valid(&argument.layer) or argument.size == 0 or argument.size % page_size != 0) return -EINVAL;
    if (findLayer(&argument.layer) != null) {
        argument.failure = .layer_exists;
        return 0;
    }
    _ = newLayer(argument.layer, .provided, .received, argument.size / page_size) orelse return -ENOMEM;
    argument.failure = .none;
    return 0;
}

fn createRegion(argument: *abi.Create) c_int {
    if (argument.size == 0 or argument.size % page_size != 0 or argument.depth >= abi.most_layers) return -EINVAL;
    var under: [abi.most_layers]*Layer = undefined;
    for (argument.over[0..argument.depth], 0..) |*name, index| {
        const layer = findLayer(name) orelse {
            argument.failure = .no_such_layer;
            argument.missing = name.*;
            return 0;
        };
        if (layer.is == .own) return -EINVAL;
        if (!isWhole(layer)) {
            argument.failure = .layer_incomplete;
            argument.missing = name.*;
            return 0;
        }
        under[index] = layer;
    }
    const pages = argument.size / page_size;
    const words = (pages + 63) / 64;
    const chain = make(Chain) orelse return -ENOMEM;
    const written: [*]u64 = @ptrCast(@alignCast(virtax_alloc(2 * words * 8) orelse {
        virtax_free(chain);
        return -ENOMEM;
    }));
    const table = virtax_buckets_new(buckets) orelse {
        virtax_free(written);
        virtax_free(chain);
        return -ENOMEM;
    };
    const region = make(Region) orelse {
        virtax_buckets_free(table);
        virtax_free(written);
        virtax_free(chain);
        return -ENOMEM;
    };
    const own = newLayer(named("own-"), .own, .kept, pages) orelse {
        virtax_free(region);
        virtax_buckets_free(table);
        virtax_free(written);
        virtax_free(chain);
        return -ENOMEM;
    };
    chain.depth = argument.depth + 1;
    @memcpy(chain.layers[0..argument.depth], under[0..argument.depth]);
    chain.layers[argument.depth] = own;
    for (chain.layers[0..chain.depth]) |layer| {
        layer.under += 1;
        hold(layer);
    }
    region.* = .{
        .name = named("region-"),
        .pages = pages,
        .chain = chain,
        .written = written,
        .writable = written + words,
        .words = words,
        .table = table,
        .memory = null,
        .at = 0,
        .next = regions,
        .sibling = null,
    };
    regions = region;
    describe(region, &argument.region);
    argument.failure = .none;
    return 0;
}

fn mapRegion(argument: *abi.Map) c_int {
    if (!valid(&argument.into) or argument.at % page_size != 0) return -EINVAL;
    const region = findRegion(&argument.region) orelse {
        argument.failure = .no_such_region;
        return 0;
    };
    if (region.memory != null) return -EBUSY;
    const first = argument.at / page_size;
    if (findMemory(&argument.into)) |memory| {
        var other = memory.regions;
        while (other) |mapped| : (other = mapped.sibling) {
            const start = mapped.at / page_size;
            if (first < start + mapped.pages and start < first + region.pages) return -EINVAL;
        }
    }
    const memory = findMemory(&argument.into) orelse made: {
        const memory = make(Memory) orelse return -ENOMEM;
        memory.* = .{
            .name = argument.into,
            .inode = virtax_inode_new() orelse {
                virtax_free(memory);
                return -ENOMEM;
            },
            .pages = 0,
            .regions = null,
            .takers = 0,
            .next = memories,
        };
        memories = memory;
        break :made memory;
    };
    region.memory = memory;
    region.at = argument.at;
    region.sibling = memory.regions;
    @atomicStore(?*Region, &memory.regions, region, .release);
    memory.pages = @max(memory.pages, first + region.pages);
    argument.failure = .none;
    return 0;
}

const slice_words = 64;
const most_parts = 16;

fn protectPart(context: *anyopaque, part: u32, parts: u32) callconv(.c) void {
    const region: *Region = @ptrCast(@alignCast(context));
    const first = region.words * part / parts;
    const last = region.words * (part + 1) / parts;
    protect(region, first, last);
}

fn protectAll(region: *Region) void {
    const parts: u32 = @intCast(@max(1, @min(most_parts, region.words / slice_words)));
    if (parts > 1) {
        virtax_parallel(&protectPart, region, parts);
    } else {
        protect(region, 0, region.words);
    }
}

fn protect(region: *Region, from: u64, to: u64) void {
    var start: u64 = 0;
    var end: u64 = 0;
    var word: u64 = from;
    while (word < to) : (word += 1) {
        if (@atomicLoad(u64, &region.writable[word], .monotonic) == 0) continue;
        const bucket = bucketOf(word * 64);
        virtax_bucket_lock(region.table, bucket);
        var bits = @atomicRmw(u64, &region.writable[word], .Xchg, 0, .monotonic);
        virtax_bucket_unlock(region.table, bucket);
        while (bits != 0) {
            const first = word * 64 + @ctz(bits);
            const ones: u64 = @ctz(~(bits >> @intCast(@ctz(bits))));
            bits = if (@ctz(bits) + ones >= 64) 0 else bits & ~(((@as(u64, 1) << @intCast(ones)) - 1) << @intCast(@ctz(bits)));
            if (end != start and first == end) {
                end = first + ones;
                continue;
            }
            if (end != start) zapRegion(region, start, end - start);
            start = first;
            end = first + ones;
        }
    }
    if (end != start) zapRegion(region, start, end - start);
}

fn freezeRegion(argument: *abi.Freeze) c_int {
    const region = findRegion(&argument.region.name) orelse {
        argument.failure = .no_such_region;
        return 0;
    };
    const old = region.chain;
    if (old.depth >= abi.most_layers) return -ENOSPC;
    const chain = make(Chain) orelse return -ENOMEM;
    const own = newLayer(named("own-"), .own, .kept, region.pages) orelse {
        virtax_free(chain);
        return -ENOMEM;
    };
    own.under += 1;
    hold(own);
    chain.* = old.*;
    chain.layers[chain.depth] = own;
    chain.depth += 1;
    old.top().is = .shared;
    @atomicStore(*Chain, &region.chain, chain, .release);
    var bucket: u32 = 0;
    while (bucket < buckets) : (bucket += 1) {
        virtax_bucket_lock(region.table, bucket);
        virtax_bucket_unlock(region.table, bucket);
    }
    virtax_free(old);
    protectAll(region);
    describe(region, &argument.region);
    argument.failure = .none;
    return 0;
}

const Emit = struct {
    to: u64,
    capacity: u64,
    count: u64 = 0,
    start: u64 = 0,
    end: u64 = 0,

    fn run(emit: *Emit, first: u64, count: u64) c_int {
        if (emit.end != emit.start and first == emit.end) {
            emit.end += count;
            return 0;
        }
        const flushed = emit.flush();
        emit.start = first;
        emit.end = first + count;
        return flushed;
    }

    fn flush(emit: *Emit) c_int {
        if (emit.end == emit.start) return 0;
        defer emit.count += 1;
        if (emit.count >= emit.capacity) return 0;
        const pages = abi.Pages{ .from = emit.start * page_size, .size = (emit.end - emit.start) * page_size };
        return virtax_copy_to_user(emit.to + emit.count * @sizeOf(abi.Pages), &pages, @sizeOf(abi.Pages));
    }

    fn finish(emit: *Emit) c_int {
        const flushed = emit.flush();
        emit.start = 0;
        emit.end = 0;
        if (flushed != 0) return flushed;
        return if (emit.count > emit.capacity) -ENOSPC else 0;
    }
};

fn writtenPages(argument: *abi.Written) c_int {
    const region = findRegion(&argument.region) orelse {
        argument.failure = .no_such_region;
        return 0;
    };
    const taken: [*]u64 = @ptrCast(@alignCast(virtax_alloc(region.words * 8) orelse return -ENOMEM));
    defer virtax_free(taken);
    var word: u64 = 0;
    while (word < region.words) : (word += 1) {
        if (@atomicLoad(u64, &region.written[word], .monotonic) == 0) continue;
        const bucket = bucketOf(word * 64);
        virtax_bucket_lock(region.table, bucket);
        const bits = @atomicRmw(u64, &region.written[word], .Xchg, 0, .monotonic);
        taken[word] = bits;
        if (bits != 0) {
            const low: u64 = @ctz(bits);
            const high: u64 = 63 - @as(u64, @clz(bits));
            zapRegion(region, word * 64 + low, high - low + 1);
            const span = if (high - low == 63) ~@as(u64, 0) else ((@as(u64, 1) << @intCast(high - low + 1)) - 1) << @intCast(low);
            _ = @atomicRmw(u64, &region.writable[word], .And, ~span, .monotonic);
        }
        virtax_bucket_unlock(region.table, bucket);
    }
    var emit = Emit{ .to = argument.runs, .capacity = argument.capacity };
    var failed: c_int = 0;
    word = 0;
    while (word < region.words and failed == 0) : (word += 1) {
        var bits = taken[word];
        while (bits != 0 and failed == 0) {
            const bit: u64 = @ctz(bits);
            bits &= bits - 1;
            failed = emit.run(word * 64 + bit, 1);
        }
    }
    if (failed == 0) failed = emit.finish();
    argument.count = emit.count;
    if (failed != 0) {
        word = 0;
        while (word < region.words) : (word += 1) {
            if (taken[word] != 0) _ = @atomicRmw(u64, &region.written[word], .Or, taken[word], .monotonic);
        }
        return if (failed == -ENOSPC) -ENOSPC else -EFAULT;
    }
    argument.failure = .none;
    return 0;
}

fn listRuns(layer: *Layer, to: u64, capacity: u64, count: *u64) c_int {
    var emit = Emit{ .to = to, .capacity = capacity };
    var failed: c_int = 0;
    switch (layer.origin) {
        .file => {
            var from: u64 = 0;
            var data: u64 = 0;
            var hole: u64 = 0;
            while (failed == 0 and from < layer.pages and virtax_file_data(layer.file.?, from, &data, &hole)) {
                if (data >= layer.pages) break;
                const end = @min(hole, layer.pages);
                failed = emit.run(data, end - data);
                from = end;
            }
        },
        .received, .kept => {
            var index: u64 = 0;
            while (failed == 0 and virtax_store_next(layer.store, &index)) {
                failed = emit.run(index, 1);
                index += 1;
            }
        },
    }
    if (failed == 0) failed = emit.finish();
    count.* = emit.count;
    return failed;
}

fn holdsLayer(argument: *abi.Holds) c_int {
    const layer = findLayer(&argument.layer) orelse {
        argument.failure = .no_such_layer;
        return 0;
    };
    argument.failure = .none;
    return listRuns(layer, argument.runs, argument.capacity, &argument.count);
}

fn freeRegion(region: *Region) void {
    const chain = region.chain;
    const own = chain.top();
    for (chain.layers[0..chain.depth]) |layer| {
        layer.under -= 1;
        put(layer);
    }
    unlist(own);
    virtax_free(chain);
    virtax_buckets_free(region.table);
    virtax_free(region.written);
    virtax_free(region);
}

fn removeRegion(argument: *abi.Remove) c_int {
    const region = findRegion(&argument.region) orelse {
        argument.failure = .no_such_region;
        return 0;
    };
    if (region.memory) |memory| {
        if (@atomicLoad(u32, &memory.takers, .acquire) != 0) {
            argument.failure = .region_in_use;
            return 0;
        }
    }
    var link = &regions;
    while (link.*) |found| : (link = &found.next) {
        if (found == region) {
            link.* = found.next;
            break;
        }
    }
    if (region.memory) |memory| {
        var sibling = &memory.regions;
        while (sibling.*) |found| : (sibling = &found.sibling) {
            if (found == region) {
                sibling.* = found.sibling;
                break;
            }
        }
        if (memory.regions == null) {
            var other = &memories;
            while (other.*) |found| : (other = &found.next) {
                if (found == memory) {
                    other.* = found.next;
                    break;
                }
            }
            virtax_inode_free(memory.inode);
            virtax_free(memory);
        } else {
            var extent: u64 = 0;
            var mapped = memory.regions;
            while (mapped) |found| : (mapped = found.sibling) extent = @max(extent, found.at / page_size + found.pages);
            memory.pages = extent;
        }
    }
    freeRegion(region);
    argument.failure = .none;
    return 0;
}

fn forgetLayer(argument: *abi.Forget) c_int {
    const layer = findLayer(&argument.layer) orelse {
        argument.failure = .no_such_layer;
        return 0;
    };
    if (layer.under != 0) {
        argument.failure = .layer_in_use;
        return 0;
    }
    unlist(layer);
    argument.failure = .none;
    return 0;
}

fn exportLayer(argument: *abi.Export) c_int {
    if (argument.to[0] == 0 or argument.to[abi.path_size - 1] != 0) return -EINVAL;
    const layer = findLayer(&argument.layer) orelse {
        argument.failure = .no_such_layer;
        return 0;
    };
    if (layer.is != .shared) {
        argument.failure = .not_shared;
        return 0;
    }
    var size: u64 = 0;
    const file = virtax_file_open(@ptrCast(&argument.to), true, &size) orelse return -ENOENT;
    defer virtax_file_close(file);
    const written = virtax_store_export(layer.store, file);
    if (written < 0) return written;
    argument.failure = .none;
    return 0;
}

export fn virtax_memory_take(name: *const abi.Name, size: *u64, inode: **anyopaque) callconv(.c) ?*Memory {
    virtax_lock();
    defer virtax_unlock();
    if (!valid(name)) return null;
    const memory = findMemory(name) orelse return null;
    _ = @atomicRmw(u32, &memory.takers, .Add, 1, .acq_rel);
    size.* = memory.pages * page_size;
    inode.* = memory.inode;
    return memory;
}

export fn virtax_memory_give(memory: *Memory) callconv(.c) void {
    _ = @atomicRmw(u32, &memory.takers, .Sub, 1, .acq_rel);
}

export fn virtax_storage_open(name: *const abi.Name, incoming: bool, layer: **Layer, size: *u64) callconv(.c) c_int {
    virtax_lock();
    defer virtax_unlock();
    if (!valid(name)) return -EINVAL;
    const found = findLayer(name) orelse return @backingInt(abi.Failure.no_such_layer);
    if (incoming) {
        if (found.origin != .received or isWhole(found)) return -EPERM;
        if (@cmpxchgStrong(bool, &found.filling, false, true, .acq_rel, .monotonic) != null) return -EBUSY;
    } else {
        if (found.is == .own) return @backingInt(abi.Failure.not_shared);
        if (!isWhole(found)) return -EBUSY;
    }
    hold(found);
    layer.* = found;
    size.* = found.pages * page_size;
    return 0;
}

export fn virtax_storage_close(layer: *Layer, incoming: bool) callconv(.c) void {
    if (incoming) @atomicStore(bool, &layer.filling, false, .release);
    put(layer);
}

export fn virtax_storage_runs(layer: *Layer, to: u64, capacity: u64, count: *u64) callconv(.c) c_int {
    return listRuns(layer, to, capacity, count);
}

export fn virtax_storage_page(layer: *Layer, index: u64, bounce: *anyopaque) callconv(.c) ?*anyopaque {
    if (index >= layer.pages) return null;
    if (virtax_store_get(layer.store, index)) |page| return page;
    const file = layer.file orelse return null;
    if (virtax_store_absent(layer.store, index)) return null;
    return if (virtax_file_page(file, index, bounce) > 0) bounce else null;
}

export fn virtax_storage_fill(layer: *Layer, index: u64, page: *?*anyopaque) callconv(.c) c_int {
    if (index >= layer.pages) return -ENOSPC;
    if (virtax_store_get(layer.store, index)) |found| {
        page.* = found;
        return 0;
    }
    const fresh = virtax_page_new() orelse return -ENOMEM;
    page.* = (kept(layer.store, index, fresh) catch return -ENOMEM) orelse return -ENOMEM;
    return 0;
}

export fn virtax_storage_finish(layer: *Layer) callconv(.c) void {
    @atomicStore(bool, &layer.whole, true, .release);
}

export fn virtax_host_ready() callconv(.c) c_int {
    return 1;
}

export fn virtax_control_ioctl(command: u32, argument: [*]u8) callconv(.c) c_int {
    virtax_lock();
    defer virtax_unlock();
    return switch (command) {
        abi.control.import => importLayer(@ptrCast(@alignCast(argument))),
        abi.control.create => createRegion(@ptrCast(@alignCast(argument))),
        abi.control.@"export" => exportLayer(@ptrCast(@alignCast(argument))),
        abi.control.map => mapRegion(@ptrCast(@alignCast(argument))),
        abi.control.freeze => freezeRegion(@ptrCast(@alignCast(argument))),
        abi.control.written => writtenPages(@ptrCast(@alignCast(argument))),
        abi.control.receive => receiveLayer(@ptrCast(@alignCast(argument))),
        abi.control.holds => holdsLayer(@ptrCast(@alignCast(argument))),
        abi.control.remove => removeRegion(@ptrCast(@alignCast(argument))),
        abi.control.forget => forgetLayer(@ptrCast(@alignCast(argument))),
        else => -ENOTTY,
    };
}

export fn virtax_host_forget() callconv(.c) void {
    virtax_lock();
    defer virtax_unlock();
    while (memories) |memory| {
        memories = memory.next;
        virtax_inode_free(memory.inode);
        virtax_free(memory);
    }
    while (regions) |region| {
        regions = region.next;
        freeRegion(region);
    }
    while (layers) |layer| unlist(layer);
}
