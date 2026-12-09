//! What a control node answers another that asks when the raise is due:
//! what its control program gives once it has said how to answer, else what
//! it was last told, which is nothing until its watch has begun.

use std::time::{Duration, SystemTime};

use tonic::Request;

use crate::proto::RaiseDueRequest;
use crate::proto::nodes_server::Nodes as _;
use crate::{Cluster, Common, Node};

fn node() -> Cluster {
    let common: Common = toml::from_str(
        "controls = [{ name = \"ctl-0\", at = \"127.0.0.1\" }]\nkek = \"kek\"\nnode_key = \"node\"",
    )
    .expect("the configuration reads");
    Cluster::new(Node::Control(common.controls[0].clone()), common).expect("the node is made")
}

async fn answered(cluster: &Cluster) -> Option<(u32, SystemTime)> {
    let answer = super::nodes(cluster)
        .raise_due(Request::new(RaiseDueRequest {}))
        .await
        .expect("answered")
        .into_inner();
    answer
        .to
        .zip(answer.due_ns)
        .map(|(to, ns)| (to, SystemTime::UNIX_EPOCH + Duration::from_nanos(ns)))
}

#[tokio::test(flavor = "current_thread")]
async fn a_question_is_answered_as_the_control_program_says_and_else_from_what_was_told() {
    let cluster = node();
    assert_eq!(
        answered(&cluster).await,
        None,
        "nothing told, nothing given"
    );
    let told = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    cluster.say_raise_due(Some((4, told)));
    assert_eq!(answered(&cluster).await, Some((4, told)), "what was told");
    let watched = told + Duration::from_secs(5);
    cluster.answer_raise_due_with(Box::new(move || Some((4, watched))));
    assert_eq!(
        answered(&cluster).await,
        Some((4, watched)),
        "once the control program says how, its answer: the leader's watch, begun by the question"
    );
}
