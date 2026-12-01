use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{mpsc, watch};
use tokio_stream::wrappers::ReceiverStream;
use virtax_storage as wire;
use virtax_storage::storage_link_client::StorageLinkClient;

use crate::cluster::Cluster;
use crate::names::*;
use crate::state::{AnyLayer, Change, segment, wire_layer};

const AGAIN: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Order {
    Warm(VolumeName),
    Freeze { volume: VolumeName, live: LayerName },
    Save(MemoryLayerName),
    Bring(Vec<MemoryLayerName>),
}

impl From<Order> for wire::Ordered {
    fn from(order: Order) -> Self {
        use wire::ordered::Order as O;
        Self {
            order: Some(match order {
                Order::Warm(volume) => O::Warm(wire::OrderWarm { volume: volume.0 }),
                Order::Freeze { volume, live } => O::Freeze(wire::OrderFreeze {
                    volume: volume.0,
                    live: live.0,
                }),
                Order::Save(layer) => O::Save(wire::OrderSave { layer: layer.0 }),
                Order::Bring(layers) => O::Bring(wire::OrderBring {
                    layers: layers.into_iter().map(|layer| layer.0).collect(),
                }),
            }),
        }
    }
}

impl TryFrom<wire::Ordered> for Order {
    type Error = ();

    fn try_from(ordered: wire::Ordered) -> Result<Self, ()> {
        use wire::ordered::Order as O;
        Ok(match ordered.order.ok_or(())? {
            O::Warm(warm) => Order::Warm(warm.volume.into()),
            O::Freeze(freeze) => Order::Freeze {
                volume: freeze.volume.into(),
                live: freeze.live.into(),
            },
            O::Save(save) => Order::Save(save.layer.into()),
            O::Bring(bring) => Order::Bring(bring.layers.into_iter().map(Into::into).collect()),
        })
    }
}

#[derive(Default)]
pub struct Failures {
    failed: Mutex<Vec<(Order, String)>>,
    changed: watch::Sender<u64>,
}

impl Failures {
    fn add(&self, order: Order, why: String) {
        tracing::error!(?order, %why, "the storage server says an order failed");
        self.failed
            .lock()
            .expect("the failures are not poisoned")
            .push((order, why));
        self.changed.send_modify(|generation| *generation += 1);
    }

    pub fn find(&self, of: &dyn Fn(&Order) -> bool) -> Option<(Order, String)> {
        let mut failed = self.failed.lock().expect("the failures are not poisoned");
        let at = failed.iter().position(|(order, _)| of(order))?;
        Some(failed.remove(at))
    }

    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }
}

#[derive(Clone)]
pub struct Link {
    orders: mpsc::UnboundedSender<Order>,
    pub failures: Arc<Failures>,
}

impl Link {
    pub fn open<C: Cluster>(at: PathBuf, cluster: Arc<C>) -> Self {
        let (orders, waiting) = mpsc::unbounded_channel();
        let failures = Arc::new(Failures::default());
        tokio::spawn(talk(at, cluster, waiting, failures.clone()));
        Self { orders, failures }
    }

    pub fn order(&self, order: Order) {
        tracing::info!(?order, "ordering the storage server");
        if self.orders.send(order).is_err() {
            tracing::error!("the link to the storage server is gone");
        }
    }
}

async fn talk<C: Cluster>(
    at: PathBuf,
    cluster: Arc<C>,
    mut orders: mpsc::UnboundedReceiver<Order>,
    failures: Arc<Failures>,
) {
    let mut connected_before = false;
    loop {
        let mut client = StorageLinkClient::new(virtax_program::unix_channel(&at));
        let (sending, sent) = mpsc::channel(256);
        let mut said = match client.talk(ReceiverStream::new(sent)).await {
            Ok(said) => said.into_inner(),
            Err(status) => {
                tracing::debug!(%status, "the storage server does not talk yet");
                tokio::time::sleep(AGAIN).await;
                continue;
            }
        };
        tracing::info!(again = connected_before, at = %at.display(), "talking with the storage server");
        connected_before = true;
        loop {
            tokio::select! {
                order = orders.recv() => {
                    let Some(order) = order else { return };
                    let request = wire::TalkRequest {
                        from_worker: Some(wire::talk_request::FromWorker::Ordered(order.into())),
                    };
                    if sending.send(request).await.is_err() {
                        break;
                    }
                }
                message = said.message() => match message {
                    Ok(Some(wire::TalkAnswer { said: Some(said) })) => {
                        if let Some(answered) = hear(cluster.as_ref(), &failures, said).await {
                            let request = wire::TalkRequest {
                                from_worker: Some(wire::talk_request::FromWorker::Answered(answered)),
                            };
                            if sending.send(request).await.is_err() {
                                break;
                            }
                        }
                    }
                    Ok(Some(wire::TalkAnswer { said: None })) => {
                        tracing::warn!("the storage server said nothing in a message");
                    }
                    Ok(None) => {
                        tracing::warn!("the storage server ended the conversation");
                        break;
                    }
                    Err(status) => {
                        tracing::warn!(%status, "the conversation with the storage server broke");
                        break;
                    }
                },
            }
        }
        tokio::time::sleep(AGAIN).await;
    }
}

async fn hear<C: Cluster>(
    cluster: &C,
    failures: &Failures,
    said: wire::talk_answer::Said,
) -> Option<wire::Answered> {
    match said {
        wire::talk_answer::Said::Asked(asked) => Some(answer(cluster, asked).await),
        wire::talk_answer::Said::Told(wire::Told {
            told: Some(wire::told::Told::Failed(failed)),
        }) => {
            match failed.order.map(Order::try_from) {
                Some(Ok(order)) => failures.add(order, failed.why),
                _ => tracing::error!(
                    why = failed.why,
                    "the storage server says an unreadable order failed"
                ),
            }
            None
        }
        wire::talk_answer::Said::Told(told) => {
            match change(told, cluster.node()) {
                Some(change) => cluster.register(change),
                None => tracing::warn!("the storage server told something unreadable"),
            }
            None
        }
    }
}

fn layer(layer: Option<wire::AnyLayer>) -> Option<AnyLayer> {
    match layer?.kind? {
        wire::any_layer::Kind::Disk(name) => Some(AnyLayer::Disk(name.into())),
        wire::any_layer::Kind::Memory(name) => Some(AnyLayer::Memory(name.into())),
    }
}

fn change(told: wire::Told, node: &NodeName) -> Option<Change> {
    use wire::told::Told as T;
    Some(match told.told? {
        T::Frozen(frozen) => Change::Frozen {
            volume: frozen.volume.into(),
            live: frozen.live.into(),
        },
        T::Pushed(pushed) => Change::Pushed {
            layer: pushed.layer.into(),
            through: pushed.through,
        },
        T::Whole(whole) => Change::Whole(layer(whole.layer)?),
        T::Here(here) => Change::Here {
            layer: here.layer.into(),
            on: node.clone(),
        },
        T::Failed(_) => return None,
    })
}

pub async fn answer<C: Cluster>(cluster: &C, asked: wire::Asked) -> wire::Answered {
    use wire::answered::To;
    let question = asked.question;
    let to = match asked.ask {
        Some(wire::asked::Ask::Volume(ask)) => {
            let name = VolumeName::from(ask.volume);
            match cluster.state().volume(&name) {
                Ok((volume, segments)) => {
                    tracing::info!(question, volume = %name, layers = volume.chain.len(), segments = segments.len(), "answered a volume");
                    To::Volume(wire::VolumeAnswer {
                        volume: Some(volume),
                        segments,
                    })
                }
                Err(refused) => {
                    tracing::warn!(question, %refused, "asked for a volume");
                    To::Missing(wire::NoSuchVolume { volume: name.0 })
                }
            }
        }
        Some(wire::asked::Ask::Layer(ask)) => {
            let name = MemoryLayerName::from(ask.layer);
            match cluster.state().memory_layer(&name) {
                Ok(segments) => {
                    tracing::info!(question, layer = %name, segments = segments.len(), "answered a layer of memory");
                    To::Layer(wire::LayerAnswer {
                        layer: name.0,
                        segments,
                    })
                }
                Err(refused) => {
                    tracing::warn!(question, %refused, "asked for a layer of memory");
                    To::MissingLayer(wire::NoSuchLayer { layer: name.0 })
                }
            }
        }
        Some(wire::asked::Ask::Segment(ask)) => match layer(ask.layer) {
            Some(wanted) => match cluster.grant(&wanted).await {
                Ok(placed) => {
                    tracing::info!(question, layer = %wanted, on = %placed.on, at = placed.at, "granted a segment");
                    To::Segment(wire::SegmentAnswer {
                        segment: Some(segment(&placed, wire_layer(&wanted), false)),
                    })
                }
                Err(refused) => {
                    tracing::warn!(question, layer = %wanted, %refused, "no segment granted");
                    To::None(wire::PoolFull {})
                }
            },
            None => {
                tracing::warn!(question, "asked for a segment of no layer");
                To::None(wire::PoolFull {})
            }
        },
        None => {
            tracing::warn!(question, "asked nothing");
            To::None(wire::PoolFull {})
        }
    };
    wire::Answered {
        question,
        to: Some(to),
    }
}
