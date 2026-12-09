//! A node's view, made with its own pending changes applied and nothing
//! logged, leaves the process's level hint where the node's logging set it.
//! Alone in its binary, since the level hint is the process's.

use tracing::level_filters::LevelFilter;
use virtax_cluster::proto::{self, Change, change::Change as Kind, reported::Reported};
use virtax_cluster::{Cluster, Common, Node};

/// Wants INFO and above, and logs nothing.
struct AtInfo;

impl tracing::Subscriber for AtInfo {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= tracing::Level::INFO
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::INFO)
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

#[tokio::test(flavor = "current_thread")]
async fn a_view_leaves_the_level_hint_where_it_was() {
    tracing::subscriber::set_global_default(AtInfo)
        .expect("the test's subscriber is the process's");
    assert_eq!(LevelFilter::current(), LevelFilter::INFO);
    let common: Common = toml::from_str(
        "controls = [{ name = \"ctl-0\", at = \"127.0.0.1\" }]\nkek = \"kek\"\nnode_key = \"node\"",
    )
    .expect("the configuration reads");
    let node =
        Cluster::new(Node::Control(common.controls[0].clone()), common).expect("the node is made");
    node.repository().register(Change {
        change: Some(Kind::Reported(proto::Reported {
            reported: Some(Reported::Taken(proto::TakenHere {
                point: String::from("m1.p"),
                of: Some(proto::Taken::default()),
                machine: String::new(),
            })),
            ..Default::default()
        })),
    });
    node.repository().merged();
    node.repository().merged_light();
    assert_eq!(
        LevelFilter::current(),
        LevelFilter::INFO,
        "the level hint stays where the node's logging set it"
    );
}
