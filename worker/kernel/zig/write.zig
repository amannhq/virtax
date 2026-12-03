const kernel = @import("kernel.zig");
const Away = @import("Away.zig");
const Chain = @import("Chain.zig");
const Region = @import("Region.zig");

const E = kernel.E;
const page_size = kernel.page_size;

const group = 64;

/// Puts the pages from `first` on, `count` of them, into the region's own
/// layer in place of whatever it had there: each one copied from `buffer`,
/// or, when `buffer` is 0, the zero page, so that the run reads as zeros
/// from then on whatever the layers below hold. Each page is marked written.
/// Each 64 pages are copied from the caller into fresh pages first, with no
/// lock held, since the copy may fault, and then laid under their bucket's
/// lock, so several writers may lay disjoint runs at once. Any mapping of the
/// pages laid is zapped under the same lock: the region is refused while its
/// memory is taken, but a take, a mapping and a fault may come after that
/// check, and its PTE would still show the page replaced. With a keep
/// ordered, each group of pages waits for room at most `Away.room_bound_ms`;
/// without it, laying stops there, `no_room` says so, and `written` says how
/// much was laid.
pub fn pages(region: *Region, first: u64, count: u64, buffer: u64, written: *u64, no_room: *bool) c_int {
    if (first > region.pages or count > region.pages - first) return -E.INVAL;
    var fresh: [group]*kernel.Page = undefined;
    var index = first;
    const end = first + count;
    var failed: c_int = 0;
    while (index < end and failed == 0) {
        const group_end = @min(end, (index | (group - 1)) + 1);
        var copied: u64 = 0;
        if (buffer != 0) {
            while (index + copied < group_end) : (copied += 1) {
                const page = kernel.page.new() orelse {
                    failed = -E.NOMEM;
                    break;
                };
                failed = kernel.page.fromUser(page, buffer + (index + copied - first) * page_size);
                if (failed != 0) {
                    kernel.page.put(page);
                    break;
                }
                fresh[copied] = page;
            }
        } else {
            copied = group_end - index;
        }
        if (buffer != 0 and copied != 0 and Away.limited() and !Away.roomWithin(copied, Away.room_bound_ms)) {
            for (fresh[0..copied]) |page| kernel.page.put(page);
            no_room.* = true;
            break;
        }
        var laid: u64 = 0;
        const bucket = Region.bucketOf(index);
        kernel.lock.holdBucket(region.table, bucket);
        const own = @atomicLoad(*Chain, &region.chain, .acquire).top();
        while (laid < copied) : (laid += 1) {
            const page = if (buffer == 0) kernel.page.zero() else fresh[laid];
            const set = kernel.store.set(own.store, index + laid, page);
            if (set != 0) {
                if (failed == 0) failed = set;
                break;
            }
            region.markWritten(index + laid);
        }
        if (laid != 0) region.zap(index, laid);
        kernel.lock.releaseBucket(region.table, bucket);
        // Pages laid past keep are put away by the away thread, which only a
        // nudge wakes once it has nothing listed.
        if (laid != 0 and Away.limited()) Away.nudge();
        if (buffer != 0) for (fresh[laid..copied]) |page| kernel.page.put(page);
        index += laid;
        kernel.page.resched();
    }
    written.* = (index - first) * page_size;
    return failed;
}
