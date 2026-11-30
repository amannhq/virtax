use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

type Work = Box<dyn FnOnce() + Send>;

pub struct Workers {
    send: Option<Sender<Work>>,
    threads: Vec<JoinHandle<()>>,
}

impl Workers {
    pub fn new(count: usize) -> std::io::Result<Self> {
        let (send, receive) = channel::<Work>();
        let receive = Arc::new(Mutex::new(receive));
        let threads = (0..count)
            .map(|_| {
                let receive = receive.clone();
                std::thread::Builder::new()
                    .name("virtax-blk-io".into())
                    .spawn(move || work(&receive))
            })
            .collect::<std::io::Result<_>>()?;
        Ok(Self {
            send: Some(send),
            threads,
        })
    }

    pub fn run(&self, work: impl FnOnce() + Send + 'static) {
        if let Some(send) = &self.send
            && let Err(refused) = send.send(Box::new(work))
        {
            (refused.0)();
        }
    }
}

fn work(receive: &Mutex<Receiver<Work>>) {
    loop {
        let next = receive
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .recv();
        match next {
            Ok(work) => work(),
            Err(_) => return,
        }
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        self.send = None;
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}
