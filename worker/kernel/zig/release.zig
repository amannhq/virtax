const kernel = @import("kernel.zig");
const Chain = @import("Chain.zig");
const Memory = @import("Memory.zig");
const Region = @import("Region.zig");

fn releasePage(region: *Region, index: u64) bool {
    const bucket = Region.bucketOf(index);
    kernel.lock.holdBucket(region.table, bucket);
    defer kernel.lock.releaseBucket(region.table, bucket);
    const chain = @atomicLoad(*Chain, &region.chain, .acquire);
    const own = chain.top();
    if (own.is != .own) return false;
    const away = kernel.store.slot(own.store, index) != 0;
    const page = kernel.store.take(own.store, index);
    if (page == null and !away) return false;
    region.markReleased(index);
    region.zap(index, 1);
    if (page) |taken| kernel.page.put(taken);
    return true;
}

export fn virtax_release(memory: *Memory, first: u64, count: u64) callconv(.c) u64 {
    var released: u64 = 0;
    var offset = first;
    while (offset < first + count) : (offset += 1) {
        var index: u64 = 0;
        const region = memory.locate(offset, &index) orelse continue;
        if (releasePage(region, index)) released += 1;
    }
    return released;
}
