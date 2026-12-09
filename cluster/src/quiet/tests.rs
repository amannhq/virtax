//! Inside the quiet scope no field of a line or of a span is even worked
//! out: what a field says is never evaluated where nothing is logged, also
//! while a node's own subscriber, registered beside it, wants every line.

use std::sync::atomic::{AtomicUsize, Ordering};

use tracing::subscriber::Interest;

use super::QUIET;

static EVALUATED: AtomicUsize = AtomicUsize::new(0);

fn counted() -> usize {
    EVALUATED.fetch_add(1, Ordering::SeqCst)
}

/// A node's own subscriber, as it is registered beside the quiet one: it
/// wants every line.
struct WantsAll;

impl tracing::Subscriber for WantsAll {
    fn register_callsite(&self, _: &'static tracing::Metadata<'static>) -> Interest {
        Interest::always()
    }

    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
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

static NODE: std::sync::LazyLock<tracing::Dispatch> =
    std::sync::LazyLock::new(|| tracing::Dispatch::new(WantsAll));

#[test]
fn no_field_of_a_line_or_a_span_is_evaluated_inside_the_quiet_scope() {
    std::sync::LazyLock::force(&NODE);
    tracing::dispatcher::with_default(&QUIET, || {
        tracing::error!(field = counted(), "an error line inside the scope");
        tracing::info!(field = counted(), "an info line inside the scope");
        let span = tracing::error_span!("a span inside the scope", field = counted());
        let _entered = span.enter();
    });
    assert_eq!(EVALUATED.load(Ordering::SeqCst), 0);
    tracing::dispatcher::with_default(&NODE, || {
        tracing::error!(field = counted(), "an error line outside the scope");
    });
    assert_eq!(
        EVALUATED.load(Ordering::SeqCst),
        1,
        "outside the scope the node's subscriber has it worked out"
    );
}
