use super::*;
use crate::out::{Stream, render};

fn public() -> cluster::Range {
    cluster::Range {
        name: String::from("public"),
        r#use: cluster::RangeUse::Ports as i32,
        blocks: vec![String::from("109.94.97.83/32")],
        held: vec![cluster::range::Held {
            address: String::from("109.94.97.83"),
            by: String::from("ctl-0"),
        }],
        only: vec![
            virtax_machine::proto::PortRange {
                from: 20_000,
                to: 29_999,
            },
            virtax_machine::proto::PortRange {
                from: 61_000,
                to: 65_535,
            },
        ],
    }
}

fn web() -> cluster::Range {
    cluster::Range {
        name: String::from("web"),
        r#use: cluster::RangeUse::Hosts as i32,
        blocks: vec![String::from("109.94.97.83/32")],
        held: Vec::new(),
        only: Vec::new(),
    }
}

#[test]
fn a_range_shows_the_ports_it_gives_out() {
    assert_eq!(
        render(&range_item(&range_seen(&public())), Stream::plain()),
        "           Name: public\n            Use: ports\n         Blocks: 109.94.97.83/32\nPorts given out: 20000-29999\n                 61000-65535\n           Held: 109.94.97.83 by ctl-0\n\n"
    );
    assert!(!render(&range_item(&range_seen(&web())), Stream::plain()).contains("Ports given out"));
}

#[test]
fn the_list_of_ranges_has_a_column_for_the_ports_given_out() {
    assert_eq!(
        render(
            &range_table(&[range_seen(&public()), range_seen(&web())]),
            Stream::plain()
        ),
        "NAME    USE    BLOCKS           PORTS                     HELD\npublic  ports  109.94.97.83/32  20000-29999, 61000-65535  1\nweb     hosts  109.94.97.83/32                            0\n"
    );
}
