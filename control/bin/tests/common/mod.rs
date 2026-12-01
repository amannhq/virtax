use std::path::Path;
use std::process::Command;
use std::time::Duration;

use virtax_control_api::proof::Proof;

pub async fn operator(config: &Path) -> Proof {
    for _ in 0..200 {
        let made = Command::new(env!("CARGO_BIN_EXE_virtax-control"))
            .args(["key", "--config"])
            .arg(config)
            .output()
            .expect("the program runs");
        if made.status.success() {
            let secret = String::from_utf8(made.stdout).expect("a secret is text");
            return Proof::new(secret.trim_end()).expect("a secret travels");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the control node never made the operator's key");
}
