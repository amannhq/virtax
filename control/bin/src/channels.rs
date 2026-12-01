use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use tonic::transport::Channel;

#[derive(Clone, Default)]
pub struct Channels(Arc<Mutex<HashMap<String, Channel>>>);

impl Channels {
    pub fn to(&self, at: &str, port: u16) -> Result<Channel, virtax_program::Error> {
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(channel) = known.get(at) {
            return Ok(channel.clone());
        }
        let channel = virtax_program::tcp_channel(at, port)?;
        known.insert(at.to_owned(), channel.clone());
        Ok(channel)
    }

    pub fn forget(&self, at: &str) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(at);
    }

    #[cfg(test)]
    fn kept(&self) -> usize {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).len()
    }
}

#[cfg(test)]
#[path = "channels_tests.rs"]
mod tests;
