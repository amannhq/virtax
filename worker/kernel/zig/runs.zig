const abi = @import("abi.zig");
const kernel = @import("kernel.zig");
const Layer = @import("Layer.zig");

const E = kernel.E;

/// Runs of pages told to a caller, gathered in the module and copied out
/// only by `drain` and `finish`. A copy to the caller may fault on its
/// memory, and a fault on a region's mapping takes the module's locks, so
/// `add` never touches the caller's memory and may be called under any
/// lock; `drain` and `finish` only with none held.
pub const Writer = struct {
    to: u64,
    capacity: u64,
    count: u64 = 0,
    start: u64 = 0,
    end: u64 = 0,
    held: [128]abi.Pages = undefined,
    pending: u64 = 0,
    copied: u64 = 0,
    failed: c_int = 0,

    /// The most runs a caller adds between two drains: 64 pages make at
    /// most 33.
    pub const between_drains = 64;

    pub fn add(writer: *Writer, first: u64, count: u64) void {
        if (writer.end != writer.start and first == writer.end) {
            writer.end += count;
            return;
        }
        writer.close();
        writer.start = first;
        writer.end = first + count;
    }

    fn close(writer: *Writer) void {
        if (writer.end == writer.start) return;
        defer writer.count += 1;
        if (writer.count >= writer.capacity) return;
        if (writer.pending == writer.held.len) {
            writer.failed = -E.FAULT;
            return;
        }
        writer.held[writer.pending] = .{ .from = writer.start * kernel.page_size, .size = (writer.end - writer.start) * kernel.page_size };
        writer.pending += 1;
    }

    /// Copies the runs gathered to the caller once they come near what is
    /// held; only with no lock held.
    pub fn drain(writer: *Writer) c_int {
        if (writer.pending + between_drains > writer.held.len) writer.copy();
        return writer.failed;
    }

    fn copy(writer: *Writer) void {
        if (writer.pending == 0) return;
        if (writer.failed == 0) writer.failed = kernel.heap.copyToUser(writer.to + writer.copied * @sizeOf(abi.Pages), &writer.held, writer.pending * @sizeOf(abi.Pages));
        writer.copied += writer.pending;
        writer.pending = 0;
    }

    /// Closes the last run and copies what is left; only with no lock held.
    pub fn finish(writer: *Writer) c_int {
        writer.close();
        writer.start = 0;
        writer.end = 0;
        writer.copy();
        if (writer.failed != 0) return writer.failed;
        return if (writer.count > writer.capacity) -E.NOSPC else 0;
    }
};

/// The runs of pages `layer` holds; with no lock held and the layer held.
/// The writer is on the heap, as written's runs are: what it gathers would
/// take 2 KiB of a stack frame.
pub fn ofLayer(layer: *Layer, to: u64, capacity: u64, count: *u64) c_int {
    const writer = kernel.heap.make(Writer) orelse return -E.NOMEM;
    defer kernel.heap.free(writer);
    writer.* = .{ .to = to, .capacity = capacity };
    var failed = switch (layer.origin) {
        .file => inFile(writer, layer),
        .received, .kept => inStore(writer, layer),
    };
    if (failed == 0) failed = writer.finish();
    count.* = writer.count;
    return failed;
}

fn inFile(writer: *Writer, layer: *Layer) c_int {
    var failed: c_int = 0;
    var from: u64 = 0;
    var data: u64 = 0;
    var hole: u64 = 0;
    while (failed == 0 and from < layer.pages and kernel.file.data(layer.file.?, from, &data, &hole)) {
        if (data >= layer.pages) break;
        const end = @min(hole, layer.pages);
        writer.add(data, end - data);
        failed = writer.drain();
        from = end;
    }
    return failed;
}

fn inStore(writer: *Writer, layer: *Layer) c_int {
    var failed: c_int = 0;
    var index: u64 = 0;
    while (failed == 0 and kernel.store.next(layer.store, &index)) {
        writer.add(index, 1);
        failed = writer.drain();
        index += 1;
    }
    return failed;
}
