use super::*;
use crate::configuration::Configuration;

const BASE: &str = "[common]\ncontrols = [{ name = \"ctl-0\", at = \"10.0.0.1\" }]\n\n[own]\nname = \"worker-0\"\nat = \"10.0.0.2\"\n";

fn read(evpn: &str) -> Result<Option<EvpnConfig>, NotAnEndpoint> {
    let configuration: Configuration =
        toml::from_str(&format!("{BASE}\n[own.evpn]\n{evpn}")).expect("it parses");
    configuration.evpn()
}

#[test]
fn a_worker_without_an_endpoint_is_as_it_always_was() {
    let configuration: Configuration = toml::from_str(BASE).expect("it parses");
    assert_eq!(configuration.evpn(), Ok(None));
}

#[test]
fn an_endpoint_is_read_with_its_number_its_address_and_its_links_in_order() {
    let read = read(
        "as = 4200001021\nendpoint = \"192.0.2.21\"\nlinks = [\"ens6f0np0\", \"ens6f1np1\"]\n",
    )
    .expect("an endpoint")
    .expect("given");
    assert_eq!(read.number.get(), 4_200_001_021);
    assert_eq!(read.endpoint, Ipv4Addr::new(192, 0, 2, 21));
    let links: Vec<&str> = read.links.iter().map(Link::as_str).collect();
    assert_eq!(links, ["ens6f0np0", "ens6f1np1"]);
}

#[test]
fn every_way_the_configuration_alone_tells_is_named() {
    let link = |name: &str| Link(String::from(name));
    for (evpn, why) in [
        (
            "endpoint = \"192.0.2.21\"\nlinks = [\"a\"]\n",
            NotAnEndpoint::AsMissing,
        ),
        (
            "as = 0\nendpoint = \"192.0.2.21\"\nlinks = [\"a\"]\n",
            NotAnEndpoint::AsNotANumber,
        ),
        (
            "as = 4294967296\nendpoint = \"192.0.2.21\"\nlinks = [\"a\"]\n",
            NotAnEndpoint::AsNotANumber,
        ),
        (
            "as = \"65000\"\nendpoint = \"192.0.2.21\"\nlinks = [\"a\"]\n",
            NotAnEndpoint::AsNotANumber,
        ),
        (
            "as = 65000\nlinks = [\"a\"]\n",
            NotAnEndpoint::EndpointMissing,
        ),
        (
            "as = 65000\nendpoint = \"192.0.2.0/24\"\nlinks = [\"a\"]\n",
            NotAnEndpoint::EndpointNotAnAddress,
        ),
        (
            "as = 65000\nendpoint = \"2001:db8::1\"\nlinks = [\"a\"]\n",
            NotAnEndpoint::EndpointNotAnAddress,
        ),
        (
            "as = 65000\nendpoint = \"leaf.example\"\nlinks = [\"a\"]\n",
            NotAnEndpoint::EndpointNotAnAddress,
        ),
        (
            "as = 65000\nendpoint = \"10.0.0.2\"\nlinks = [\"a\"]\n",
            NotAnEndpoint::EndpointIsTheNode,
        ),
        (
            "as = 65000\nendpoint = \"10.64.0.9\"\nlinks = [\"a\"]\n",
            NotAnEndpoint::EndpointInAddresses,
        ),
        (
            "as = 65000\nendpoint = \"192.0.2.21\"\n",
            NotAnEndpoint::LinksMissing,
        ),
        (
            "as = 65000\nendpoint = \"192.0.2.21\"\nlinks = [\"a\", \"b\", \"a\"]\n",
            NotAnEndpoint::LinkTwice(link("a")),
        ),
    ] {
        assert_eq!(read(evpn), Err(why), "{evpn}");
    }
}

#[test]
fn a_key_the_endpoint_does_not_have_is_refused_with_the_configuration() {
    assert!(
        toml::from_str::<Configuration>(&format!(
            "{BASE}\n[own.evpn]\nas = 65000\nendpoint = \"192.0.2.21\"\nlinks = [\"a\"]\npeer = \"x\"\n"
        ))
        .is_err()
    );
}

#[test]
fn a_configuration_whose_endpoint_cannot_be_does_not_load_and_says_why() {
    let directory = tempfile::tempdir().expect("a directory");
    let path = directory.path().join("node.toml");
    std::fs::write(
        &path,
        format!("{BASE}\n[own.evpn]\nas = 65000\nendpoint = \"10.0.0.2\"\nlinks = [\"a\"]\n"),
    )
    .expect("written");
    let Err(crate::configuration::Unreadable::NotAnEndpoint { source, .. }) =
        Configuration::load(&path)
    else {
        panic!("refused as no endpoint");
    };
    assert_eq!(source.why(), "endpoint-is-the-node");
}
