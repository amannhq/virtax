use super::{
    Answer, Applied, Refusal, chain_layer, disk_at, disk_layer, malformed, model, noted, proto,
    stored, volume_at,
};
use proto::chain_layer::Is;

struct Digest<'a> {
    hex: &'a str,
}

impl<'a> Digest<'a> {
    fn parse(text: &'a str) -> Result<Self, Refusal> {
        let hex = match text.split_once(':') {
            Some(("sha256", hex)) if hex.len() == 64 => hex,
            Some(("sha512", hex)) if hex.len() == 128 => hex,
            _ => return Err(malformed("an image digest, such as sha256:<64 hex digits>")),
        };
        match hex
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        {
            true => Ok(Self { hex }),
            false => Err(malformed("an image digest, such as sha256:<64 hex digits>")),
        }
    }

    fn layer(&self, generation: u32) -> String {
        format!("image-{}-{generation}", &self.hex[..24])
    }
}

fn image_at(state: &proto::State, digest: &str) -> Option<usize> {
    state.images.iter().position(|image| image.digest == digest)
}

fn making_at(state: &proto::State, disk: &str) -> Option<usize> {
    state.making.iter().position(|making| making.disk == disk)
}

fn frozen_first<'a>(state: &'a proto::State, disk: &str) -> Option<&'a str> {
    let volume = &state.volumes[volume_at(state, disk)?];
    volume
        .chain
        .first()
        .filter(|layer| layer.is() == Is::Frozen)
        .map(|layer| layer.layer.as_str())
}

pub fn resolved(state: &mut proto::State, resolved: proto::reported::Resolved) -> Applied {
    let at = disk_at(state, &resolved.disk)?;
    let digest = Digest::parse(&resolved.digest)?;
    let Some(making) = making_at(state, &resolved.disk) else {
        let earlier = image_at(state, &resolved.digest).map(|image| &state.images[image]);
        let named = frozen_first(state, &resolved.disk).is_some_and(|layer| {
            earlier.is_some_and(|image| {
                (1..=image.generation).any(|generation| digest.layer(generation) == layer)
            })
        });
        return match named {
            true => Ok(Answer::of(&state.disks[at])),
            false => Err(malformed("a disk that is being made from an image")),
        };
    };
    if !matches!(
        state.making[making].from,
        Some(proto::making::From::Image(_))
    ) {
        return Err(malformed("a disk that is being made from an image"));
    }
    match state.making[making].digest.as_str() {
        "" => {}
        earlier if earlier == resolved.digest => return Ok(Answer::of(&state.disks[at])),
        _ => return Err(malformed("the digest the disk was resolved to before")),
    }
    let image = match image_at(state, &resolved.digest) {
        Some(image) => image,
        None => {
            state.images.push(proto::ImageLayer {
                digest: resolved.digest.clone(),
                generation: 1,
                layer: digest.layer(1),
                ..Default::default()
            });
            state.images.len() - 1
        }
    };
    let layer = state.images[image].layer.clone();
    state.making[making].digest.clone_from(&resolved.digest);
    if let Some(volume) = volume_at(state, &resolved.disk) {
        state.volumes[volume]
            .chain
            .insert(0, chain_layer(&layer, Is::Frozen));
    }
    stored(state, disk_layer(&layer));
    let image = &mut state.images[image];
    if image.made {
        let (size, says) = (image.size, image.says.clone());
        return ready(state, &resolved.disk, size, says);
    }
    if image.maker.is_empty() {
        image.maker.clone_from(&resolved.disk);
    }
    Ok(Answer::of(&state.disks[at]))
}

fn ready(
    state: &mut proto::State,
    disk: &str,
    size: u64,
    says: Option<model::ImageSays>,
) -> Applied {
    let at = disk_at(state, disk)?;
    state.making.retain(|making| making.disk != disk);
    if size != 0
        && let Some(volume) = volume_at(state, disk)
    {
        state.volumes[volume].size = size;
    }
    let disk = &mut state.disks[at];
    disk.ready = true;
    disk.failed = None;
    if size != 0 {
        disk.size = size;
    }
    if says.is_some() {
        disk.says = says;
    }
    Ok(Answer::of(disk))
}

fn failed(state: &mut proto::State, disk: &str, why: String) -> Applied {
    let at = disk_at(state, disk)?;
    state.making.retain(|making| making.disk != disk);
    let disk = &mut state.disks[at];
    disk.ready = false;
    disk.failed = Some(why);
    Ok(Answer::of(disk))
}

fn digest_of(state: &proto::State, disk: &str) -> Option<String> {
    making_at(state, disk)
        .map(|at| state.making[at].digest.clone())
        .filter(|digest| !digest.is_empty())
}

fn waiting(state: &proto::State, digest: &str) -> Vec<String> {
    state
        .making
        .iter()
        .filter(|making| making.digest == digest)
        .map(|making| making.disk.clone())
        .collect()
}

pub fn disk_ready(state: &mut proto::State, made: proto::ReadyDisk) -> Applied {
    let digest = digest_of(state, &made.disk);
    let answer = ready(state, &made.disk, made.size, made.says.clone())?;
    let Some(digest) = digest else {
        return Ok(answer);
    };
    let Some(image) = image_at(state, &digest) else {
        return Ok(answer);
    };
    let image = &mut state.images[image];
    if image.maker != made.disk {
        return Ok(answer);
    }
    image.made = true;
    image.size = made.size;
    image.says = made.says.clone();
    image.maker.clear();
    for disk in waiting(state, &digest) {
        ready(state, &disk, made.size, made.says.clone())?;
    }
    Ok(answer)
}

pub fn disk_failed(state: &mut proto::State, report: proto::reported::Failed) -> Applied {
    let digest = digest_of(state, &report.failed);
    let answer = failed(state, &report.failed, report.why.clone())?;
    if let Some(digest) = digest
        && let Some(image) = image_at(state, &digest)
        && state.images[image].maker == report.failed
    {
        give_up(
            state,
            image,
            &format!(
                "another disk of the same image could not make its layer: {}",
                report.why
            ),
        )?;
    }
    Ok(answer)
}

pub fn unreadable(state: &mut proto::State, report: proto::reported::Unreadable) -> Applied {
    let Some(image) = state
        .images
        .iter()
        .position(|image| image.layer == report.layer)
    else {
        return noted();
    };
    let layer = state.images[image].layer.clone();
    let why = format!(
        "the image's layer {layer} cannot be read ({}); remove the disk and make it again",
        report.why
    );
    give_up(state, image, &why)?;
    let broken: Vec<String> = state
        .volumes
        .iter()
        .filter(|volume| volume.chain.iter().any(|known| known.layer == layer))
        .map(|volume| volume.name.clone())
        .collect();
    for disk in broken {
        if let Some(at) = state.disks.iter().position(|known| known.id == disk) {
            state.disks[at].failed = Some(why.clone());
        }
    }
    noted()
}

fn give_up(state: &mut proto::State, image: usize, why: &str) -> Result<(), Refusal> {
    let known = &mut state.images[image];
    let digest = known.digest.clone();
    let next = Digest::parse(&digest)?.layer(known.generation + 1);
    known.generation += 1;
    known.layer = next;
    known.made = false;
    known.size = 0;
    known.says = None;
    known.maker.clear();
    for disk in waiting(state, &digest) {
        failed(state, &disk, String::from(why))?;
    }
    Ok(())
}

pub fn removed_disk(state: &mut proto::State, disk: &str) {
    let Some(digest) = digest_of(state, disk) else {
        return;
    };
    let Some(image) = image_at(state, &digest) else {
        return;
    };
    if state.images[image].maker != disk {
        return;
    }
    let next = state
        .making
        .iter()
        .find(|making| making.digest == digest && making.disk != disk)
        .map(|making| making.disk.clone())
        .unwrap_or_default();
    state.images[image].maker = next;
}
