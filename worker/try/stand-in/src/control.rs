use std::path::Path;

use anyhow::Context;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

use crate::names::*;
use crate::record::Disk;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    Volume {
        volume: VolumeName,
        size: u64,
        over: Vec<LayerName>,
    },
    Create {
        machine: MachineId,
        cpus: u32,
        memory: u64,
        disks: Vec<Disk>,
        boot: BlockName,
        address: String,
    },
    Capture {
        machine: MachineId,
        point: PointId,
    },
    Ready {
        point: PointId,
    },
    CarryOn {
        point: PointId,
        machine: MachineId,
    },
    Hibernate {
        machine: MachineId,
    },
    Wake {
        machine: MachineId,
    },
    Remove {
        machine: MachineId,
    },
    Run {
        machine: MachineId,
        command: String,
    },
    Import {
        layer: LayerName,
        file: std::path::PathBuf,
    },
    Show,
    Module,
    Memory {
        machine: MachineId,
    },
    Drop,
    Quit,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Done(Vec<String>),
    Failed(String),
}

pub async fn ask(at: &Path, request: &Request) -> anyhow::Result<Answer> {
    let stream = UnixStream::connect(at)
        .await
        .with_context(|| format!("no stand-in listens on {}", at.display()))?;
    let (reading, mut writing) = stream.into_split();
    let mut line = serde_json::to_vec(request)?;
    line.push(b'\n');
    writing.write_all(&line).await?;
    let mut answer = String::new();
    BufReader::new(reading).read_line(&mut answer).await?;
    serde_json::from_str(&answer).context("the stand-in answered nothing readable")
}

pub async fn read(
    stream: UnixStream,
) -> anyhow::Result<(Request, tokio::net::unix::OwnedWriteHalf)> {
    let (reading, writing) = stream.into_split();
    let mut line = String::new();
    BufReader::new(reading).read_line(&mut line).await?;
    Ok((serde_json::from_str(&line)?, writing))
}

pub async fn answer(
    mut writing: tokio::net::unix::OwnedWriteHalf,
    answer: &Answer,
) -> anyhow::Result<()> {
    let mut line = serde_json::to_vec(answer)?;
    line.push(b'\n');
    writing.write_all(&line).await?;
    Ok(())
}
