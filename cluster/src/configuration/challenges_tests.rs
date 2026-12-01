use super::*;

fn acme(line: &str) -> Result<Acme, toml::de::Error> {
    toml::from_str::<Acme>(&format!(
        "name = \"le\"\ndirectory = \"https://acme\"\n{line}\n"
    ))
}

#[test]
fn an_issuer_proves_one_way_or_both_and_the_old_single_way_still_reads() {
    assert_eq!(
        acme("challenge = \"dns-01\"").unwrap().challenges,
        [Challenge::Dns01]
    );
    assert_eq!(
        acme("challenges = [\"http-01\"]").unwrap().challenges,
        [Challenge::Http01]
    );
    let both = acme("challenges = [\"dns-01\", \"http-01\"]").unwrap();
    assert!(both.proves(Challenge::Dns01) && both.proves(Challenge::Http01));
    assert!(acme("challenges = []").is_err());
    assert!(acme("").is_err());
    assert!(acme("challenges = [\"tls-alpn-01\"]").is_err());
}
