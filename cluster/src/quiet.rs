//! The dispatcher that applying a change again is silenced with: on a node's
//! own views, where its pending changes are applied before they are agreed,
//! and on a spare copy of the state brought up to date with batches already
//! applied. What applying a change says is logged once, by the agreed apply.
//!
//! It is registered once, as every dispatcher that can be entered must be:
//! a callsite's interest is then made from every registered dispatcher, so a
//! line first reached inside the silenced scope is not taken as one nobody
//! wants and is still logged when the agreed apply reaches it. It says it
//! wants nothing (OFF), so the process's level hint stays where the node's
//! own logging set it.

use std::sync::LazyLock;

use tracing::level_filters::LevelFilter;
use tracing::subscriber::Interest;

/// Entered with [`tracing::dispatcher::with_default`] around applying a
/// change again.
pub(crate) static QUIET: LazyLock<tracing::Dispatch> =
    LazyLock::new(|| tracing::Dispatch::new(Quiet));

struct Quiet;

impl tracing::Subscriber for Quiet {
    fn register_callsite(&self, _: &'static tracing::Metadata<'static>) -> Interest {
        Interest::never()
    }

    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        false
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::OFF)
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, _: &tracing::Event<'_>) {}

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

#[cfg(test)]
mod tests;
