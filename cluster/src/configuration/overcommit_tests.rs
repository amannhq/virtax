use super::*;

#[derive(Deserialize)]
struct Line {
    #[serde(default)]
    overcommit: Overcommit,
}

fn read(line: &str) -> Result<Overcommit, toml::de::Error> {
    toml::from_str::<Line>(line).map(|line| line.overcommit)
}

#[test]
fn the_ratio_is_two_unless_given_disabled_or_no_less_than_one() {
    assert_eq!(read("").unwrap(), Overcommit::Times(2.0));
    assert_eq!(read("overcommit = 1.5").unwrap(), Overcommit::Times(1.5));
    assert_eq!(read("overcommit = 3").unwrap(), Overcommit::Times(3.0));
    assert_eq!(
        read("overcommit = \"disabled\"").unwrap(),
        Overcommit::Disabled
    );
    assert!(
        read("overcommit = 0.5").is_err(),
        "below 1 refuses to start"
    );
    assert!(read("overcommit = \"off\"").is_err());
}
