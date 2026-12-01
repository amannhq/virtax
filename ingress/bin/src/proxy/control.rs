use tokio::net::TcpStream;
use tokio::sync::watch;
use virtax_cluster::{Control, raft};

use super::machine::{self, Preface, Unanswered};

pub const API: u16 = 7400;
pub const CONSOLE: u16 = 7480;

#[derive(Clone)]
pub struct Controls {
    all: Vec<Control>,
    leading: watch::Receiver<Option<u64>>,
}

impl Controls {
    pub fn new(all: Vec<Control>, leading: watch::Receiver<Option<u64>>) -> Self {
        Self { all, leading }
    }

    pub fn in_order(&self) -> Vec<&Control> {
        let leader = *self.leading.borrow();
        let (first, rest): (Vec<&Control>, Vec<&Control>) = self
            .all
            .iter()
            .partition(|control| Some(raft::id(&control.name)) == leader);
        first.into_iter().chain(rest).collect()
    }

    pub fn first(&self, port: u16) -> Option<String> {
        self.in_order()
            .first()
            .map(|control| format!("{}:{port}", control.at))
    }

    pub async fn dial(&self, port: u16) -> Result<TcpStream, Unanswered> {
        let mut last = Unanswered::NoControl;
        for control in self.in_order() {
            match machine::dial(format!("{}:{port}", control.at), Preface::Nothing).await {
                Ok(stream) => return Ok(stream),
                Err(unanswered) => {
                    tracing::debug!(control = %control.name, port, error = %unanswered, "a control node did not answer");
                    last = unanswered;
                }
            }
        }
        Err(last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn control(name: &str, at: &str) -> Control {
        Control {
            name: name.to_owned().into(),
            at: at.to_owned().into(),
        }
    }

    #[test]
    fn the_leader_comes_first_and_every_control_node_follows() {
        let all = vec![
            control("ctl-0", "10.0.0.1"),
            control("ctl-1", "10.0.0.2"),
            control("ctl-2", "10.0.0.3"),
        ];
        let (leads, leading) = watch::channel(None);
        let controls = Controls::new(all, leading);
        let names = |controls: &Controls| -> Vec<String> {
            controls
                .in_order()
                .iter()
                .map(|control| control.name.to_string())
                .collect()
        };
        assert_eq!(names(&controls), ["ctl-0", "ctl-1", "ctl-2"]);
        leads.send_replace(Some(raft::id(&"ctl-1".to_owned().into())));
        assert_eq!(names(&controls), ["ctl-1", "ctl-0", "ctl-2"]);
        assert_eq!(controls.first(CONSOLE).as_deref(), Some("10.0.0.2:7480"));
    }

    #[test]
    fn with_no_control_nodes_nothing_is_dialled() {
        let controls = Controls::new(Vec::new(), watch::channel(None).1);
        assert_eq!(controls.first(API), None);
    }
}
