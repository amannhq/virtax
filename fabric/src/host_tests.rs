use super::*;

#[test]
fn a_route_of_ours_carries_our_protocol_and_our_metric_and_only_such_are_read_back() {
    let ours = KernelTable::message("10.255.0.1/32".parse().expect("a block"));
    assert_eq!(ours.header.protocol, RouteProtocol::Other(PROTOCOL));
    assert_eq!(ours.header.table, MAIN);
    assert!(ours.attributes.contains(&RouteAttribute::Priority(METRIC)));
    assert!(is_ours(&ours));
    let mut operators = ours.clone();
    operators
        .attributes
        .retain(|attribute| !matches!(attribute, RouteAttribute::Priority(_)));
    assert!(!is_ours(&operators), "an operator's route of metric 0");
    let mut other_protocol = ours.clone();
    other_protocol.header.protocol = RouteProtocol::Boot;
    assert!(!is_ours(&other_protocol));
    let mut other_table = ours;
    other_table.header.table = 100;
    assert!(!is_ours(&other_table));
}

#[test]
#[ignore = "needs root: makes a BPF map; ./check runs it with sudo"]
fn as_root_the_learned_map_the_speaker_makes_is_the_shape_the_loader_keeps() {
    let pins = std::path::PathBuf::from(format!(
        "/sys/fs/bpf/virtax-fabric-test-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&pins).expect("a pin directory in the bpffs");
    let made = LearnedMap::make(&pins);
    let info = aya::maps::MapInfo::from_pin(pins.join(LEARNED));
    let _ = std::fs::remove_file(pins.join(LEARNED));
    let _ = std::fs::remove_dir(&pins);
    made.expect("made and pinned");
    let info = info.expect("pinned");
    assert_eq!(
        (
            info.key_size(),
            info.value_size(),
            info.max_entries(),
            info.map_flags()
        ),
        (
            u32::try_from(size_of::<Key<Reached>>()).expect("small"),
            u32::try_from(size_of::<Ways>()).expect("small"),
            LEARNED_ENTRIES,
            LEARNED_FLAGS
        ),
        "the crate's shape, which the worker's loader keeps"
    );
    assert!(matches!(info.map_type(), Ok(aya::maps::MapType::LpmTrie)));
}

#[test]
#[ignore = "needs root: makes a BPF map; ./check runs it with sudo"]
fn as_root_the_far_endpoints_map_the_speaker_makes_is_the_shape_the_loader_keeps() {
    let pins = std::path::PathBuf::from(format!(
        "/sys/fs/bpf/virtax-fabric-endpoints-test-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&pins).expect("a pin directory in the bpffs");
    let made = EndpointsMap::make(&pins).and_then(|mut map| {
        map.put(Ipv4Addr::new(10, 255, 0, 12))?;
        map.read()
    });
    let info = aya::maps::MapInfo::from_pin(pins.join(ENDPOINTS));
    let _ = std::fs::remove_file(pins.join(ENDPOINTS));
    let _ = std::fs::remove_dir(&pins);
    assert_eq!(
        made.expect("made, pinned and written"),
        BTreeSet::from([Ipv4Addr::new(10, 255, 0, 12)])
    );
    let info = info.expect("pinned");
    assert_eq!(
        (
            info.key_size(),
            info.value_size(),
            info.max_entries(),
            info.map_flags()
        ),
        (4, 1, ENDPOINTS_ENTRIES, ENDPOINTS_FLAGS),
        "the crate's shape, which the worker's loader keeps"
    );
    assert!(matches!(info.map_type(), Ok(aya::maps::MapType::Hash)));
}

#[test]
fn a_map_that_refuses_for_want_of_room_is_said_full() {
    let refusal = |code| {
        MapError::SyscallError(aya::sys::SyscallError {
            call: "bpf_map_update_elem",
            io_error: io::Error::from_raw_os_error(code),
        })
    };
    for code in [libc::E2BIG, libc::ENOSPC] {
        assert_eq!(refused(refusal(code), 7).kind(), io::ErrorKind::StorageFull);
    }
    assert_ne!(
        refused(refusal(libc::EPERM), 7).kind(),
        io::ErrorKind::StorageFull
    );
}
