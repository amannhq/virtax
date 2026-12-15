use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

use ipnet::Ipv4Net;
use netgauze_bgp_pkt::BgpMessage;
use netgauze_bgp_pkt::community::{
    EvpnExtendedCommunity, ExtendedCommunity, TransitiveFourOctetExtendedCommunity,
    TransitiveOpaqueExtendedCommunity, TransitiveTwoOctetExtendedCommunity,
};
use netgauze_bgp_pkt::nlri::{
    EthernetSegmentIdentifier, EthernetTag, Ipv4Unicast, Ipv4UnicastAddress, L2EvpnAddress,
    L2EvpnIpPrefixRoute, L2EvpnIpv4PrefixRoute, L2EvpnRoute, MacAddress, MplsLabel,
    RouteDistinguisher,
};
use netgauze_bgp_pkt::path_attribute::{
    As4PathSegment, AsPath, AsPathSegmentType, ExtendedCommunities, MpReach, MpUnreach, Origin,
    PathAttribute, PathAttributeValue,
};
use netgauze_bgp_pkt::update::BgpUpdateMessage;

use crate::config::{AsNumber, EndpointAddress};

const MOST_IN_ONE_UPDATE: usize = 100;
const VXLAN: u8 = 8;
const ENCAPSULATION: u8 = 0x0c;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Vni(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a routed network's number is a whole number from 1 to 16777215")]
pub struct NotAVni;

impl Vni {
    pub const MOST: u32 = 0x00FF_FFFF;

    /// # Errors
    ///
    /// When the number is 0 or wider than 24 bits.
    pub const fn new(number: u32) -> Result<Self, NotAVni> {
        if number == 0 || number > Self::MOST {
            return Err(NotAVni);
        }
        Ok(Self(number))
    }

    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }

    fn label(self) -> MplsLabel {
        let [_, high, middle, low] = self.0.to_be_bytes();
        MplsLabel::new([high, middle, low])
    }

    fn from_label(label: &MplsLabel) -> Option<Self> {
        let [high, middle, low] = *label.value();
        Self::new(u32::from_be_bytes([0, high, middle, low])).ok()
    }
}

impl fmt::Display for Vni {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RouteTarget {
    TwoOctetAs { asn: u16, number: u32 },
    FourOctetAs { asn: u32, number: u16 },
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "a route target is two whole numbers with a colon between: a number up to 65535 and then one up to 4294967295, or a number up to 4294967295 and then one up to 65535: {0}"
)]
pub struct NotARouteTarget(String);

impl FromStr for RouteTarget {
    type Err = NotARouteTarget;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let wrong = || NotARouteTarget(text.to_owned());
        let (asn, number) = text.split_once(':').ok_or_else(wrong)?;
        let asn: u32 = asn.parse().map_err(|_| wrong())?;
        let number: u32 = number.parse().map_err(|_| wrong())?;
        match (u16::try_from(asn), u16::try_from(number)) {
            (Ok(asn), _) => Ok(Self::TwoOctetAs { asn, number }),
            (Err(_), Ok(number)) => Ok(Self::FourOctetAs { asn, number }),
            (Err(_), Err(_)) => Err(wrong()),
        }
    }
}

impl fmt::Display for RouteTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TwoOctetAs { asn, number } => write!(f, "{asn}:{number}"),
            Self::FourOctetAs { asn, number } => write!(f, "{asn}:{number}"),
        }
    }
}

impl RouteTarget {
    fn community(self) -> ExtendedCommunity {
        match self {
            Self::TwoOctetAs { asn, number } => ExtendedCommunity::TransitiveTwoOctet(
                TransitiveTwoOctetExtendedCommunity::RouteTarget {
                    global_admin: asn,
                    local_admin: number,
                },
            ),
            Self::FourOctetAs { asn, number } => ExtendedCommunity::TransitiveFourOctet(
                TransitiveFourOctetExtendedCommunity::RouteTarget {
                    global_admin: asn,
                    local_admin: number,
                },
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RouterAddress([u8; 6]);

impl RouterAddress {
    #[must_use]
    pub const fn new(octets: [u8; 6]) -> Self {
        Self(octets)
    }

    #[must_use]
    pub const fn octets(self) -> [u8; 6] {
        self.0
    }
}

impl fmt::Display for RouterAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, e, g] = self.0;
        write!(f, "{a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{g:02x}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Mark(u16);

impl Mark {
    #[must_use]
    pub const fn new(number: u16) -> Self {
        Self(number)
    }

    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Own {
    pub as_number: AsNumber,
    pub endpoint: EndpointAddress,
    pub router: RouterAddress,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Prefix {
    pub mark: Mark,
    pub vni: Vni,
    pub block: Ipv4Net,
    pub targets: BTreeSet<RouteTarget>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Family {
    Ipv4,
    Evpn,
}

fn attribute(optional: bool, transitive: bool, value: PathAttributeValue) -> PathAttribute {
    let built = PathAttribute::from(optional, transitive, false, false, value);
    built.unwrap_or_else(|(value, _)| {
        PathAttribute::from(optional, transitive, false, true, value).unwrap_or_else(
            |(value, why)| unreachable!("{value:?} is an attribute we build: {why:?}"),
        )
    })
}

fn origin_and_path(as_number: AsNumber) -> [PathAttribute; 2] {
    [
        attribute(false, true, PathAttributeValue::Origin(Origin::IGP)),
        attribute(
            false,
            true,
            PathAttributeValue::AsPath(AsPath::As4PathSegments(
                vec![As4PathSegment::new(
                    AsPathSegmentType::AsSequence,
                    vec![as_number.get()],
                )]
                .into(),
            )),
        ),
    ]
}

fn update(attributes: Vec<PathAttribute>) -> BgpMessage {
    BgpMessage::Update(BgpUpdateMessage::new(vec![], attributes, vec![]))
}

fn endpoint_nlri(endpoint: EndpointAddress) -> Ipv4UnicastAddress {
    let block = Ipv4Net::from(endpoint.get());
    let unicast = Ipv4Unicast::from_net(block)
        .unwrap_or_else(|_| unreachable!("an endpoint is a unicast address: {endpoint}"));
    Ipv4UnicastAddress::new(None, unicast)
}

fn distinguisher(endpoint: EndpointAddress, mark: Mark) -> RouteDistinguisher {
    RouteDistinguisher::Ipv4Administrator {
        ip: endpoint.get(),
        number: mark.get(),
    }
}

fn prefix_nlri(endpoint: EndpointAddress, prefix: &Prefix) -> L2EvpnAddress {
    L2EvpnAddress::new(
        None,
        L2EvpnRoute::IpPrefixRoute(L2EvpnIpPrefixRoute::V4(L2EvpnIpv4PrefixRoute::new(
            distinguisher(endpoint, prefix.mark),
            EthernetSegmentIdentifier::new([0; 10]),
            EthernetTag::new(0),
            prefix.block,
            Ipv4Addr::UNSPECIFIED,
            prefix.vni.label(),
        ))),
    )
}

#[must_use]
pub fn announce_endpoint(own: Own, next_hop: Ipv6Addr) -> BgpMessage {
    let mut attributes = Vec::from(origin_and_path(own.as_number));
    attributes.push(attribute(
        true,
        false,
        PathAttributeValue::MpReach(MpReach::Ipv4Unicast {
            next_hop: IpAddr::V6(next_hop),
            next_hop_local: None,
            nlri: vec![endpoint_nlri(own.endpoint)].into(),
        }),
    ));
    update(attributes)
}

#[must_use]
pub fn announce(own: Own, prefixes: &[Prefix]) -> Vec<BgpMessage> {
    let mut by_targets: BTreeMap<&BTreeSet<RouteTarget>, Vec<&Prefix>> = BTreeMap::new();
    for prefix in prefixes {
        by_targets.entry(&prefix.targets).or_default().push(prefix);
    }
    by_targets
        .into_iter()
        .flat_map(|(targets, prefixes)| {
            prefixes
                .chunks(MOST_IN_ONE_UPDATE)
                .map(|chunk| {
                    let mut communities: Vec<ExtendedCommunity> =
                        targets.iter().map(|target| target.community()).collect();
                    communities.push(ExtendedCommunity::TransitiveOpaque(
                        TransitiveOpaqueExtendedCommunity::Unassigned {
                            sub_type: ENCAPSULATION,
                            value: [0, 0, 0, 0, 0, VXLAN],
                        },
                    ));
                    communities.push(ExtendedCommunity::Evpn(
                        EvpnExtendedCommunity::EvpnRoutersMac {
                            mac: MacAddress::new(own.router.octets()),
                        },
                    ));
                    let mut attributes = Vec::from(origin_and_path(own.as_number));
                    attributes.push(attribute(
                        true,
                        false,
                        PathAttributeValue::MpReach(MpReach::L2Evpn {
                            next_hop: IpAddr::V4(own.endpoint.get()),
                            nlri: chunk
                                .iter()
                                .map(|prefix| prefix_nlri(own.endpoint, prefix))
                                .collect(),
                        }),
                    ));
                    attributes.push(attribute(
                        true,
                        true,
                        PathAttributeValue::ExtendedCommunities(ExtendedCommunities::new(
                            communities,
                        )),
                    ));
                    update(attributes)
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

#[must_use]
pub fn withdraw(endpoint: EndpointAddress, prefixes: &[Prefix]) -> Vec<BgpMessage> {
    prefixes
        .chunks(MOST_IN_ONE_UPDATE)
        .map(|chunk| {
            update(vec![attribute(
                true,
                false,
                PathAttributeValue::MpUnreach(MpUnreach::L2Evpn {
                    nlri: chunk
                        .iter()
                        .map(|prefix| prefix_nlri(endpoint, prefix))
                        .collect(),
                }),
            )])
        })
        .collect()
}

#[must_use]
pub fn end_of_rib(family: Family) -> BgpMessage {
    match family {
        Family::Ipv4 => update(vec![]),
        Family::Evpn => update(vec![attribute(
            true,
            false,
            PathAttributeValue::MpUnreach(MpUnreach::L2Evpn {
                nlri: vec![].into(),
            }),
        )]),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Distinguisher {
    TwoOctetAs { asn: u16, number: u32 },
    Ipv4 { address: Ipv4Addr, number: u16 },
    FourOctetAs { asn: u32, number: u16 },
    Other,
}

impl From<RouteDistinguisher> for Distinguisher {
    fn from(distinguisher: RouteDistinguisher) -> Self {
        match distinguisher {
            RouteDistinguisher::As2Administrator { asn2, number } => {
                Self::TwoOctetAs { asn: asn2, number }
            }
            RouteDistinguisher::Ipv4Administrator { ip, number } => Self::Ipv4 {
                address: ip,
                number,
            },
            RouteDistinguisher::As4Administrator { asn4, number } => {
                Self::FourOctetAs { asn: asn4, number }
            }
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EvpnKey {
    Prefix {
        distinguisher: Distinguisher,
        block: Ipv4Net,
    },
    Host {
        distinguisher: Distinguisher,
        router: RouterAddress,
        address: Ipv4Addr,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Way {
    pub next_hop: Ipv6Addr,
    pub path_length: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reach {
    pub block: Ipv4Net,
    pub vni: Vni,
    pub endpoint: Ipv4Addr,
    pub router: RouterAddress,
    pub targets: BTreeSet<RouteTarget>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Endpoint { block: Ipv4Net, way: Option<Way> },
    Evpn { key: EvpnKey, reach: Option<Reach> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    EndOfRib(Family),
    Changes(Vec<Change>),
}

struct Attributes {
    path_length: usize,
    loops: bool,
    targets: BTreeSet<RouteTarget>,
    router: Option<RouterAddress>,
}

fn attributes_of(update: &BgpUpdateMessage, own: AsNumber) -> Attributes {
    let mut read = Attributes {
        path_length: 0,
        loops: false,
        targets: BTreeSet::new(),
        router: None,
    };
    for attribute in update.path_attributes() {
        match attribute.value() {
            PathAttributeValue::AsPath(AsPath::As4PathSegments(segments)) => {
                read.path_length = segments
                    .iter()
                    .map(|segment| segment.as_numbers().len())
                    .sum();
                read.loops = segments
                    .iter()
                    .any(|segment| segment.as_numbers().contains(&own.get()));
            }
            PathAttributeValue::AsPath(AsPath::As2PathSegments(segments)) => {
                read.path_length = segments
                    .iter()
                    .map(|segment| segment.as_numbers().len())
                    .sum();
                read.loops = segments.iter().any(|segment| {
                    segment
                        .as_numbers()
                        .iter()
                        .any(|asn| u32::from(*asn) == own.get())
                });
            }
            PathAttributeValue::ExtendedCommunities(communities) => {
                for community in communities.communities() {
                    match community {
                        ExtendedCommunity::TransitiveTwoOctet(
                            TransitiveTwoOctetExtendedCommunity::RouteTarget {
                                global_admin,
                                local_admin,
                            },
                        ) => {
                            read.targets.insert(RouteTarget::TwoOctetAs {
                                asn: *global_admin,
                                number: *local_admin,
                            });
                        }
                        ExtendedCommunity::TransitiveFourOctet(
                            TransitiveFourOctetExtendedCommunity::RouteTarget {
                                global_admin,
                                local_admin,
                            },
                        ) => {
                            read.targets.insert(RouteTarget::FourOctetAs {
                                asn: *global_admin,
                                number: *local_admin,
                            });
                        }
                        ExtendedCommunity::Evpn(EvpnExtendedCommunity::EvpnRoutersMac { mac }) => {
                            read.router = Some(RouterAddress(*mac.value()));
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    read
}

fn evpn_key(route: &L2EvpnRoute) -> Option<(EvpnKey, Option<(Ipv4Net, Vni)>)> {
    match route {
        L2EvpnRoute::IpPrefixRoute(L2EvpnIpPrefixRoute::V4(prefix)) => Some((
            EvpnKey::Prefix {
                distinguisher: prefix.rd().into(),
                block: prefix.prefix(),
            },
            Vni::from_label(prefix.label()).map(|vni| (prefix.prefix(), vni)),
        )),
        L2EvpnRoute::MacIpAdvertisement(host) => match host.ip() {
            Some(IpAddr::V4(address)) => Some((
                EvpnKey::Host {
                    distinguisher: host.rd().into(),
                    router: RouterAddress(*host.mac().value()),
                    address,
                },
                host.mpls_label2()
                    .and_then(Vni::from_label)
                    .map(|vni| (Ipv4Net::from(address), vni)),
            )),
            Some(IpAddr::V6(_)) | None => None,
        },
        _ => None,
    }
}

#[must_use]
pub fn hear(update: &BgpUpdateMessage, own: AsNumber) -> Heard {
    if update.path_attributes().is_empty()
        && update.withdraw_routes().is_empty()
        && update.nlri().is_empty()
    {
        return Heard::EndOfRib(Family::Ipv4);
    }
    let read = attributes_of(update, own);
    let mut changes = Vec::new();
    for attribute in update.path_attributes() {
        match attribute.value() {
            PathAttributeValue::MpReach(MpReach::Ipv4Unicast {
                next_hop: IpAddr::V6(next_hop),
                nlri,
                ..
            }) => {
                for address in nlri.iter() {
                    let way = (!read.loops).then_some(Way {
                        next_hop: *next_hop,
                        path_length: read.path_length,
                    });
                    changes.push(Change::Endpoint {
                        block: address.network().address(),
                        way,
                    });
                }
            }
            PathAttributeValue::MpUnreach(MpUnreach::Ipv4Unicast { nlri }) => {
                for address in nlri.iter() {
                    changes.push(Change::Endpoint {
                        block: address.network().address(),
                        way: None,
                    });
                }
            }
            PathAttributeValue::MpReach(MpReach::L2Evpn {
                next_hop: IpAddr::V4(endpoint),
                nlri,
            }) => {
                for address in nlri.iter() {
                    let Some((key, reached)) = evpn_key(address.route()) else {
                        continue;
                    };
                    let reach = match (reached, read.router, read.loops) {
                        (Some((block, vni)), Some(router), false) => Some(Reach {
                            block,
                            vni,
                            endpoint: *endpoint,
                            router,
                            targets: read.targets.clone(),
                        }),
                        _ => None,
                    };
                    changes.push(Change::Evpn { key, reach });
                }
            }
            PathAttributeValue::MpUnreach(MpUnreach::L2Evpn { nlri }) => {
                if nlri.is_empty() {
                    return Heard::EndOfRib(Family::Evpn);
                }
                for address in nlri.iter() {
                    if let Some((key, _)) = evpn_key(address.route()) {
                        changes.push(Change::Evpn { key, reach: None });
                    }
                }
            }
            _ => {}
        }
    }
    Heard::Changes(changes)
}

#[cfg(test)]
#[path = "wire_tests.rs"]
mod tests;
