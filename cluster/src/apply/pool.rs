use super::proto;
use proto::segment::Use;
use proto::stored_layer_name::Name;

fn layer_of(segment: &proto::Segment) -> Option<&proto::StoredLayerName> {
    match segment.r#use.as_ref()? {
        Use::Held(held) => held.layer.as_ref(),
        Use::Sealed(sealed) => sealed.layer.as_ref(),
        Use::Free(_) => None,
    }
}

pub fn has_segments(state: &proto::State, layer: &proto::StoredLayerName) -> bool {
    state
        .segments
        .iter()
        .any(|segment| layer_of(segment) == Some(layer))
}

pub fn point_known(state: &proto::State, point: &str) -> bool {
    state.points.iter().any(|known| known.id == point)
        || state.taken.iter().any(|taken| taken.point == point)
}

fn referenced(state: &proto::State, layer: &proto::StoredLayerName) -> bool {
    match layer.name.as_ref() {
        Some(Name::Disk(name)) => {
            state
                .volumes
                .iter()
                .any(|volume| volume.chain.iter().any(|known| known.layer == *name))
                || state.images.iter().any(|image| image.layer == *name)
        }
        Some(Name::Memory(name)) => {
            state.taken.iter().any(|taken| {
                taken.taken.as_ref().is_some_and(|made| {
                    made.memory
                        .iter()
                        .any(|region| region.layers.contains(name))
                })
            }) || state
                .regions
                .iter()
                .any(|region| region.layers.contains(name))
        }
        Some(Name::State(point)) => point_known(state, point),
        None => true,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Release {
    Sealed,
    HeldToo,
}

pub fn release(state: &mut proto::State, layers: &[proto::StoredLayerName], release: Release) {
    for layer in layers {
        if referenced(state, layer) {
            continue;
        }
        free(state, layer, release);
        let at = state
            .layers
            .iter()
            .position(|known| known.layer.as_ref() == Some(layer));
        match at {
            Some(at) if state.layers[at].here.is_empty() => {
                state.layers.remove(at);
            }
            Some(at) => state.layers[at].whole = false,
            None => {}
        }
    }
}

pub fn free(state: &mut proto::State, layer: &proto::StoredLayerName, release: Release) {
    for segment in &mut state.segments {
        let freed = match &segment.r#use {
            Some(Use::Sealed(sealed)) => sealed.layer.as_ref() == Some(layer),
            Some(Use::Held(held)) => {
                release == Release::HeldToo && held.layer.as_ref() == Some(layer)
            }
            Some(Use::Free(_)) | None => false,
        };
        if freed {
            segment.r#use = Some(Use::Free(proto::segment::Free {}));
        }
    }
}
