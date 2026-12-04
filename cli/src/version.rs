use clap::Args;
use serde_json::json;

use crate::Ran;
use crate::cx::Cx;
use crate::out::View;

const RELEASE: &str = match option_env!("VIRTAX_RELEASE") {
    Some(release) => release,
    None => "0.0.0",
};

const COMMIT: &str = match option_env!("VIRTAX_COMMIT") {
    Some(commit) => commit,
    None => "unknown",
};

#[derive(Args)]
pub struct Version {}

impl Version {
    pub async fn run(self, cx: &mut Cx) -> Ran {
        cx.out.answer(
            json!({ "release": RELEASE, "commit": COMMIT }),
            View::Text(format!("vx {RELEASE}, built from {COMMIT}.")),
        );
        Ok(0)
    }
}
