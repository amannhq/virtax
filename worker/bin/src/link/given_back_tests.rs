use super::*;

fn given_back(disk: &str, layer: Option<wire::any_layer::Kind>) -> wire::told::Told {
    wire::told::Told::GivenBack(wire::TellGivenBack {
        disk: String::from(disk),
        segments: vec![wire::Segment {
            on: String::from("storage-1"),
            at: 64 << 20,
            ..Default::default()
        }],
        layer: layer.map(|kind| wire::AnyLayer { kind: Some(kind) }),
    })
}

fn layer_of(change: Option<Change>) -> AnyLayer {
    match change {
        Some(Change::GivenBack { layer, .. }) => layer,
        other => panic!("a give-back: {other:?}"),
    }
}

#[test]
fn a_give_back_names_any_layer_and_an_older_storage_server_s_a_disk_layer() {
    let node = NodeName::from("worker-0");
    let memory = layer_of(change(
        given_back("", Some(wire::any_layer::Kind::Memory(String::from("m-1")))),
        &node,
    ));
    assert_eq!(memory, AnyLayer::Memory("m-1".into()));
    let state = layer_of(change(
        given_back("", Some(wire::any_layer::Kind::State(String::from("p-1")))),
        &node,
    ));
    assert_eq!(state, AnyLayer::State("p-1".into()));
    let older = layer_of(change(given_back("v-0", None), &node));
    assert_eq!(older, AnyLayer::Disk("v-0".into()));
}
