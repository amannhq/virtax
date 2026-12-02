use super::*;

fn names(names: &[&str]) -> Vec<MemoryLayerName> {
    names
        .iter()
        .map(|name| MemoryLayerName::from(*name))
        .collect()
}

/// Every layer round 0 sent the pages of leaves a point's chain, and the
/// region's own layer stands once where the topmost of them was; the layers
/// round 0 did not send stay where they are.
#[test]
fn the_pages_sent_stand_once_in_place_of_every_layer_they_were_sent_of() {
    let own = MemoryLayerName::from("R");
    let over: BTreeSet<MemoryLayerName> = names(&["m.saving", "m.l0"]).into_iter().collect();
    assert_eq!(
        stood_in(
            &names(&["m.base", "m.saving", "m.whole", "m.l0", "m.last"]),
            &over,
            &own
        ),
        names(&["m.base", "m.whole", "R", "m.last"])
    );
    assert_eq!(
        stood_in(&names(&["m.base", "m.l0", "m.last"]), &over, &own),
        names(&["m.base", "R", "m.last"])
    );
    assert_eq!(
        stood_in(&names(&["m.base", "m.last"]), &over, &own),
        names(&["m.base", "m.last"]),
        "nothing sent, nothing stands in"
    );
}
