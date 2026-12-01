use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Context;
use prost::Message;
use tokio_stream::StreamExt;
use virtax_init_proto::init;
use virtax_machine::proto as model;
use virtax_vmm as vmm;

const BEGIN: &str = "/virtax.init.Init/Begin";
const PATIENCE: Duration = Duration::from_secs(120);
const AGAIN: Duration = Duration::from_secs(1);

fn run(run: &model::Run) -> init::Run {
    init::Run {
        command: run.command.clone(),
        args: run.args.clone(),
        workdir: run.workdir.clone(),
        user: run.user.clone(),
        when_it_ends: match run.when_it_ends() {
            model::WhenItEnds::Stop => init::WhenItEnds::Stop,
            model::WhenItEnds::Restart => init::WhenItEnds::Restart,
            model::WhenItEnds::RestartOnFailure => init::WhenItEnds::RestartOnFailure,
        }
        .into(),
    }
}

pub fn begin(machine: &str, inside: &model::Inside, mounts: Vec<init::Mount>) -> Vec<u8> {
    let env = inside
        .environment
        .iter()
        .flat_map(|environment| &environment.env)
        .filter_map(|(key, value)| match value.env_value.as_ref()? {
            model::env_value::EnvValue::Value(value) => Some((key.clone(), value.clone())),
            model::env_value::EnvValue::Secret(_) => None,
        })
        .collect();
    init::BeginRequest {
        run: inside.run.as_ref().map(run),
        env,
        files: Vec::new(),
        mounts,
        services: inside
            .services
            .iter()
            .map(|service| init::UsesService {
                service: service.service.clone(),
                config: service.config.clone(),
            })
            .collect(),
        machine: machine.to_owned(),
    }
    .encode_to_vec()
}

async fn once(socket: &PathBuf, begin: &[u8]) -> anyhow::Result<init::BeginAnswer> {
    let mut orders = vmm::vmm_client::VmmClient::new(virtax_program::unix_channel(socket));
    let said = tokio_stream::iter([vmm::CallRequest {
        method: BEGIN.to_owned(),
        said: Some(vmm::Characters {
            bytes: begin.to_vec(),
        }),
    }]);
    let mut answer = orders.call(said).await?.into_inner();
    let mut bytes = Vec::new();
    while let Some(chunk) = answer.next().await {
        bytes.extend(chunk?.bytes);
    }
    init::BeginAnswer::decode(bytes.as_slice())
        .context("init answered something that is no BeginAnswer")
}

pub async fn tell(machine: String, socket: PathBuf, begin: Vec<u8>) {
    let started = Instant::now();
    loop {
        match once(&socket, &begin).await {
            Ok(answer) => {
                tracing::info!(%machine, began = answer.began, "init began what the machine runs");
                return;
            }
            Err(error) if started.elapsed() < PATIENCE => {
                tracing::debug!(%machine, "init does not answer yet: {error:#}");
                tokio::time::sleep(AGAIN).await;
            }
            Err(error) => {
                tracing::error!(%machine, "init never began what the machine runs: {error:#}");
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_is_told_what_the_machine_runs_with_its_plain_values() {
        let inside = model::Inside {
            run: Some(model::Run {
                command: vec!["/bin/sh".into()],
                args: vec!["-c".into(), "sleep 1".into()],
                ..Default::default()
            }),
            environment: Some(model::Environment {
                env: [
                    (
                        "PLAIN".to_owned(),
                        model::EnvValue {
                            env_value: Some(model::env_value::EnvValue::Value("yes".into())),
                        },
                    ),
                    (
                        "HIDDEN".to_owned(),
                        model::EnvValue {
                            env_value: Some(model::env_value::EnvValue::Secret(
                                model::SecretRef::default(),
                            )),
                        },
                    ),
                ]
                .into(),
                ..Default::default()
            }),
            services: Vec::new(),
        };
        let mounts = vec![init::Mount {
            block: "data".into(),
            at: "/data".into(),
        }];
        let told = init::BeginRequest::decode(begin("mch_a", &inside, mounts.clone()).as_slice())
            .expect("a begin request");
        assert_eq!(told.machine, "mch_a");
        assert_eq!(told.run.expect("a run").command, vec!["/bin/sh".to_owned()]);
        assert_eq!(told.env.len(), 1);
        assert_eq!(told.env.get("PLAIN").map(String::as_str), Some("yes"));
        assert_eq!(told.mounts, mounts);
    }
}
