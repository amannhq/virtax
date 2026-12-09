const std = @import("std");
const kernel = @import("kernel.zig");
const Away = @import("Away.zig");
const Layer = @import("Layer.zig");
const Memory = @import("Memory.zig");
const Region = @import("Region.zig");

pub const panic = std.debug.no_panic;

comptime {
    _ = @import("control.zig");
    _ = @import("fault.zig");
    _ = @import("release.zig");
    _ = @import("storage.zig");
    _ = Memory;
}

export fn virtax_host_ready() callconv(.c) c_int {
    return 1;
}

export fn virtax_host_forget() callconv(.c) void {
    kernel.lock.hold();
    while (Memory.all) |memory| {
        Memory.all = memory.next;
        memory.destroy();
    }
    while (Region.all) |region| {
        Region.all = region.next;
        region.destroy();
    }
    while (Layer.all) |layer| layer.unlist();
    // At unload nothing else runs: what the regions gave up is freed here,
    // before put-away closes, since freeing a page put away gives its slot
    // back.
    const later = Layer.takeLater();
    Layer.putAll(&later);
    Away.close();
    kernel.lock.release();
}
