use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::rc::Rc;

use ipnet::Ipv4Net;

use crate::reconcile::{Learned, Table};
use crate::rib::{Hops, Reaching};
use crate::wire::Vni;

#[derive(Clone)]
pub struct Fake<K: Ord + Clone, V: Clone> {
    pub held: Rc<RefCell<BTreeMap<K, V>>>,
    pub refused: Rc<RefCell<BTreeSet<K>>>,
}

impl<K: Ord + Clone, V: Clone> Default for Fake<K, V> {
    fn default() -> Self {
        Self {
            held: Rc::default(),
            refused: Rc::default(),
        }
    }
}

impl Table for Fake<Ipv4Net, Hops> {
    fn read(&mut self) -> io::Result<BTreeMap<Ipv4Net, Hops>> {
        Ok(self.held.borrow().clone())
    }
    fn put(&mut self, block: Ipv4Net, hops: &Hops) -> io::Result<()> {
        if self.refused.borrow().contains(&block) {
            return Err(io::Error::other("refused"));
        }
        self.held.borrow_mut().insert(block, hops.clone());
        Ok(())
    }
    fn take(&mut self, block: Ipv4Net) -> io::Result<()> {
        self.held.borrow_mut().remove(&block);
        Ok(())
    }
}

impl Learned for Fake<(Vni, Ipv4Net), BTreeSet<Reaching>> {
    fn read(&mut self) -> io::Result<BTreeMap<(Vni, Ipv4Net), BTreeSet<Reaching>>> {
        Ok(self.held.borrow().clone())
    }
    fn put(&mut self, key: (Vni, Ipv4Net), ways: &BTreeSet<Reaching>) -> io::Result<()> {
        if self.refused.borrow().contains(&key) {
            return Err(io::Error::other("the map is full"));
        }
        self.held.borrow_mut().insert(key, ways.clone());
        Ok(())
    }
    fn take(&mut self, key: (Vni, Ipv4Net)) -> io::Result<()> {
        self.held.borrow_mut().remove(&key);
        Ok(())
    }
}
