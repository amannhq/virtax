use virtax_host_module::Control;

use crate::common::{forgotten, freeze, frozen_layer, mapped, pages, removed};

fn release(mapping: &crate::mapping::Mapping, first: u64, count: u64) -> u64 {
    mapping
        .memory
        .release(first, count)
        .expect("the test machine can do this")
}

#[test]
#[ignore = "needs root and the host module loaded"]
fn a_released_range_of_a_machine_s_memory_gives_its_own_pages_back() {
    let run = std::process::id();
    let control = Control::open().unwrap();
    let (region, mapping) = mapped(&control, 64, &[], &format!("release-{run}"));
    for page in 0..32 {
        mapping.write(page, 0x11);
    }
    let own = region.chain.own.clone();
    assert_eq!(pages(&control.holds(&own).unwrap().unwrap()), vec![(0, 32)]);

    assert_eq!(release(&mapping, 8, 16), 16);
    assert_eq!(
        pages(&control.holds(&own).unwrap().unwrap()),
        vec![(0, 8), (24, 8)],
        "the punched pages leave the own layer"
    );
    assert_eq!(
        mapping.page(10)[100],
        0,
        "a released page reads as nothing when no layer below has it"
    );

    assert_eq!(
        release(&mapping, 31, 4),
        1,
        "a page the own layer never had costs nothing"
    );
    assert_eq!(
        pages(&control.holds(&own).unwrap().unwrap()),
        vec![(0, 8), (24, 7)]
    );

    let frozen = freeze(&control, &region);
    let shared = frozen_layer(&frozen);
    mapping.write(3, 0x22);
    assert_eq!(mapping.page(3)[100], 0x22);
    assert_eq!(release(&mapping, 3, 1), 1);
    assert_eq!(
        mapping.page(3)[100],
        0x11,
        "a released page reads as the layer below has it"
    );
    assert_eq!(
        pages(&control.holds(&shared).unwrap().unwrap()),
        vec![(0, 8), (24, 7)],
        "a frozen layer keeps what it has"
    );

    mapping.write(10, 0x33);
    assert_eq!(
        pages(&control.holds(&frozen.chain.own).unwrap().unwrap()),
        vec![(10, 1)],
        "writing a released page takes memory again"
    );
    println!(
        "virtax-try: a range of a machine's memory released gives its own pages back and leaves the layers below as they are"
    );
    removed(&control, vec![(frozen, mapping)]);
    forgotten(&control, [&shared]);
}
