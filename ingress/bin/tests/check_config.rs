#![allow(clippy::unwrap_used)]

use std::process::{Command, Output};

const INGRESS: &str = r#"
[common]
controls = [{ name = "ctl-0", at = "127.0.0.1" }]
kek = "kek"
node_key = "node key"

[own]
name = "ingress-0"
at = "127.0.0.2"
listen = "127.0.0.2"
addresses = []
keep = "/var/tmp/no-such-keep"
"#;

fn checked(text: &str) -> Output {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("ingress.toml");
    std::fs::write(&file, text).unwrap();
    Command::new(env!("CARGO_BIN_EXE_virtax-ingress"))
        .args(["check-config", "--config", file.to_str().unwrap()])
        .env("VIRTAX_LOG", "off")
        .output()
        .expect("the ingress node runs")
}

#[test]
fn check_config_says_ok_for_a_configuration_the_ingress_node_starts_with_and_names_the_key_it_cannot_use()
 {
    let output = checked(INGRESS);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ok\n");

    let output = checked(&INGRESS.replace(
        "node_key = \"node key\"",
        "node_key = \"node key\"\nkek_soon = \"hunter2\"",
    ));
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.starts_with("error: "), "{said}");
    assert!(said.contains("kek_soon") && said.contains("line"), "{said}");
    assert!(
        !said.contains("hunter2") && !said.contains("node key"),
        "{said}"
    );
}
