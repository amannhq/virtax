use super::*;

const NODE: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 2);

fn judged() -> Judged {
    Judged {
        node: IpAddr::V4(NODE),
        machines: Block::parse("10.64.0.0/10").expect("a block"),
    }
}

fn link(name: &str) -> NotAnEndpoint {
    NotAnEndpoint::LinkTwice(Link::new(name))
}

/// The AS number, the endpoint and the links as read, and the answer:
/// `None` for an endpoint, else the one fault said.
type Case = (
    Option<i64>,
    Option<&'static str>,
    Vec<String>,
    Option<NotAnEndpoint>,
);

/// Every case.
#[test]
fn one_table_of_every_case() {
    use NotAnEndpoint::*;
    let good = Some("192.0.2.21");
    let one = || vec![String::from("ens6f0np0")];
    let cases: Vec<Case> = vec![
        (Some(4_200_001_021), good, one(), None),
        (Some(1), good, one(), None),
        (Some(23_455), good, one(), None),
        (Some(65_534), good, one(), None),
        (Some(65_536), good, one(), None),
        (Some(4_294_967_294), good, one(), None),
        (None, good, one(), Some(AsMissing)),
        (Some(0), good, one(), Some(AsNotANumber)),
        (Some(-1), good, one(), Some(AsNotANumber)),
        (Some(23_456), good, one(), Some(AsNotANumber)),
        (Some(65_535), good, one(), Some(AsNotANumber)),
        (Some(4_294_967_295), good, one(), Some(AsNotANumber)),
        (Some(4_294_967_296), good, one(), Some(AsNotANumber)),
        (Some(65_000), None, one(), Some(EndpointMissing)),
        (
            Some(65_000),
            Some("leaf.example"),
            one(),
            Some(EndpointNotAnAddress),
        ),
        (
            Some(65_000),
            Some("192.0.2.0/24"),
            one(),
            Some(EndpointNotAnAddress),
        ),
        (
            Some(65_000),
            Some("2001:db8::1"),
            one(),
            Some(EndpointNotAnAddress),
        ),
        (
            Some(65_000),
            Some("0.0.0.0"),
            one(),
            Some(EndpointNotAnAddress),
        ),
        (
            Some(65_000),
            Some("0.1.2.3"),
            one(),
            Some(EndpointNotAnAddress),
        ),
        (
            Some(65_000),
            Some("127.0.0.1"),
            one(),
            Some(EndpointNotAnAddress),
        ),
        (
            Some(65_000),
            Some("127.9.9.9"),
            one(),
            Some(EndpointNotAnAddress),
        ),
        (
            Some(65_000),
            Some("169.254.1.1"),
            one(),
            Some(EndpointNotAnAddress),
        ),
        (
            Some(65_000),
            Some("224.0.0.5"),
            one(),
            Some(EndpointNotAnAddress),
        ),
        (
            Some(65_000),
            Some("239.255.255.250"),
            one(),
            Some(EndpointNotAnAddress),
        ),
        (
            Some(65_000),
            Some("240.0.0.1"),
            one(),
            Some(EndpointNotAnAddress),
        ),
        (
            Some(65_000),
            Some("255.255.255.255"),
            one(),
            Some(EndpointNotAnAddress),
        ),
        (
            Some(65_000),
            Some("10.0.0.2"),
            one(),
            Some(EndpointIsTheNode),
        ),
        (
            Some(65_000),
            Some("10.64.0.9"),
            one(),
            Some(EndpointInAddresses),
        ),
        (
            Some(65_000),
            Some("10.127.255.254"),
            one(),
            Some(EndpointInAddresses),
        ),
        (Some(65_000), good, Vec::new(), Some(LinksMissing)),
        (
            Some(65_000),
            good,
            vec![String::from("a"), String::from("b"), String::from("a")],
            Some(link("a")),
        ),
        (
            Some(65_000),
            good,
            vec![
                String::from("b"),
                String::from("a"),
                String::from("a"),
                String::from("b"),
            ],
            Some(link("a")),
        ),
        (Some(0), Some("127.0.0.1"), Vec::new(), Some(AsNotANumber)),
        (None, None, Vec::new(), Some(AsMissing)),
        (
            Some(65_000),
            Some("224.0.0.5"),
            Vec::new(),
            Some(EndpointNotAnAddress),
        ),
        (
            Some(65_000),
            Some("10.64.0.9"),
            Vec::new(),
            Some(EndpointInAddresses),
        ),
        (
            Some(65_000),
            Some("10.0.0.2"),
            vec![String::from("a"), String::from("a")],
            Some(EndpointIsTheNode),
        ),
    ];
    for (number, address, links, wanted) in cases {
        let said = Said {
            number,
            endpoint: address,
            links: &links,
        };
        let got = endpoint(said, judged());
        match wanted {
            None => {
                let read = got.unwrap_or_else(|fault| panic!("{said:?}: {fault}"));
                assert_eq!(
                    read.number.get(),
                    u32::try_from(number.unwrap_or(0)).unwrap_or(0)
                );
                assert_eq!(Some(read.address.to_string().as_str()), address);
                let names: Vec<&str> = read.links.iter().map(Link::as_str).collect();
                assert_eq!(names, links.iter().map(String::as_str).collect::<Vec<_>>());
            }
            Some(fault) => assert_eq!(got, Err(fault), "{said:?}"),
        }
    }
}

#[test]
fn a_fault_names_itself_as_the_spec_spells_it() {
    assert_eq!(NotAnEndpoint::AsNotANumber.why(), "as-not-a-number");
    assert_eq!(link("a").why(), "link-twice");
    assert_eq!(link("a").link().map(Link::as_str), Some("a"));
    assert_eq!(NotAnEndpoint::LinksMissing.link(), None);
}
