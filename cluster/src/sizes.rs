/// The largest change, encoded, that the cluster takes: a bigger proposal is
/// refused to whoever proposed it with [`crate::NotProposed::TooLarge`].
pub const LARGEST_CHANGE: usize = 4 << 20;

/// The largest message a node takes on the cluster's own listeners, in both
/// directions: room for the largest change as it travels, and for the whole
/// state the leader hands a node that is far behind.
pub const LARGEST_MESSAGE: usize = 256 << 20;

/// How many entries, at most, one call to learn carries.
pub(crate) const ENTRIES_AT_ONCE: u64 = 64;

/// How many bytes of entries one call to learn carries, unless its first
/// entry alone is larger: that one travels alone.
pub(crate) const BYTES_AT_ONCE: usize = 2 << 20;
