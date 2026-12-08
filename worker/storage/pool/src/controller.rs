use std::net::SocketAddr;
use std::thread;
use std::time::{Duration, Instant};

use crate::Target;
use crate::error::{Fault, Step};
use crate::pdu::{
    self, ANA_DESCRIPTOR, ANA_HEADER, ANY_CONTROLLER, AnaLog, Cns, ControllerIdentity,
    IDENTIFY_DATA, NamespaceIdentity, Property, Sqe,
};
use crate::wire::Wire;

const ADMIN_SQSIZE: u16 = 31;
const ENABLE: u64 = (6 << 16) | (4 << 20) | 1;
const SHUTDOWN: u64 = ENABLE | (1 << 14);
const READY: u64 = 1;
const FATAL: u64 = 1 << 1;
const AUTHENTICATION: u64 = 0x3 << 16;
/// The most one command reads of the asymmetric access log.
const ANA_LARGEST: usize = 64 << 10;

pub(crate) struct Controller {
    wire: Wire,
    pub cntlid: u16,
    pub cap: u64,
    pub identity: ControllerIdentity,
    pub queues: u16,
    pub zeroes_limit: u8,
}

impl Controller {
    pub fn connect(
        target: &Target,
        path: SocketAddr,
        kato: Duration,
        timeout: Duration,
        queues: u16,
    ) -> Result<Self, Fault> {
        let mut wire = Wire::open(path, timeout)?;
        let data = pdu::connect_data(
            &target.host_id,
            ANY_CONTROLLER,
            &target.subsystem,
            &target.host_nqn,
        );
        let kato_ms = u32::try_from(kato.as_millis()).unwrap_or(u32::MAX);
        let result = wire.command(
            Step::Connect,
            Sqe::connect(0, ADMIN_SQSIZE, kato_ms),
            &data,
            None,
        )?;
        if result & AUTHENTICATION != 0 {
            return Err(Fault::Authentication);
        }
        let cntlid = (result & 0xffff) as u16;
        let cap = wire.command(
            Step::Property,
            Sqe::property_get(Property::Capabilities),
            &[],
            None,
        )?;
        wire.command(
            Step::Property,
            Sqe::property_set(Property::Configuration, ENABLE),
            &[],
            None,
        )?;
        let ready_within = Duration::from_millis(500 * ((cap >> 24) & 0xff).max(1));
        let start = Instant::now();
        loop {
            let status = wire.command(
                Step::Property,
                Sqe::property_get(Property::Status),
                &[],
                None,
            )?;
            if status & FATAL != 0 {
                return Err(Fault::ControllerFatal);
            }
            if status & READY != 0 {
                break;
            }
            if start.elapsed() > ready_within {
                return Err(Fault::TimedOut(Step::Enable));
            }
            thread::sleep(Duration::from_millis(5));
        }
        let mut id = vec![0u8; IDENTIFY_DATA];
        wire.command(
            Step::Identify,
            Sqe::identify(Cns::Controller, 0),
            &[],
            Some(&mut id),
        )?;
        let identity = ControllerIdentity::parse(&id);
        let granted = wire.command(Step::SetQueues, Sqe::set_queues(queues), &[], None)?;
        let submission = (granted & 0xffff) as u16 + 1;
        let completion = ((granted >> 16) & 0xffff) as u16 + 1;
        let queues = queues.min(submission).min(completion);
        if queues == 0 {
            return Err(Fault::NoQueues);
        }
        let mut nvm = vec![0u8; IDENTIFY_DATA];
        let zeroes_limit = match wire.command(
            Step::Identify,
            Sqe::identify(Cns::NvmController, 0),
            &[],
            Some(&mut nvm),
        ) {
            Ok(_) => pdu::write_zeroes_limit(&nvm),
            Err(Fault::Refused { .. }) => 0,
            Err(other) => return Err(other),
        };
        Ok(Self {
            wire,
            cntlid,
            cap,
            identity,
            queues,
            zeroes_limit,
        })
    }

    pub fn path(&self) -> SocketAddr {
        self.wire.path
    }

    pub fn ic(&self) -> pdu::IcResp {
        self.wire.ic
    }

    pub fn namespace(&mut self, nsid: u32) -> Result<NamespaceIdentity, Fault> {
        let mut b = vec![0u8; IDENTIFY_DATA];
        self.wire.command(
            Step::Identify,
            Sqe::identify(Cns::Namespace, nsid),
            &[],
            Some(&mut b),
        )?;
        Ok(NamespaceIdentity::parse(nsid, &b))
    }

    pub fn namespaces(&mut self) -> Result<Vec<NamespaceIdentity>, Fault> {
        let mut list = vec![0u8; IDENTIFY_DATA];
        self.wire.command(
            Step::Identify,
            Sqe::identify(Cns::ActiveNamespaces, 0),
            &[],
            Some(&mut list),
        )?;
        pdu::namespace_list(&list)
            .into_iter()
            .map(|nsid| self.namespace(nsid))
            .collect()
    }

    pub fn find(&mut self, nguid: &[u8; 16]) -> Result<Option<NamespaceIdentity>, Fault> {
        Ok(self.namespaces()?.into_iter().find(|n| n.nguid == *nguid))
    }

    /// The asymmetric access log's change count and how many groups it
    /// describes, from its header alone.
    pub fn ana_change(&mut self) -> Result<(u64, usize), Fault> {
        let mut b = vec![0u8; ANA_HEADER];
        self.read_ana(&mut b, 0)?;
        Ok((AnaLog::change_of(&b), AnaLog::described(&b)))
    }

    fn read_ana(&mut self, into: &mut [u8], offset: u64) -> Result<(), Fault> {
        self.wire
            .command(
                Step::AnaLog,
                Sqe::ana_log(into.len(), true, offset),
                &[],
                Some(into),
            )
            .map(|_| ())
    }

    /// The asymmetric access log's groups and their states, without their
    /// namespaces: as many commands as the log needs, none larger than the
    /// controller takes, read again whole when its header changed meanwhile
    /// (at most three times; the last read is taken).
    pub fn ana_groups(&mut self, described: usize) -> Result<AnaLog, Fault> {
        let largest = self
            .largest_transfer()
            .map_or(ANA_LARGEST, |t| (t as usize).min(ANA_LARGEST))
            .max(ANA_HEADER)
            / 4
            * 4;
        let mut described = described;
        let mut read = Vec::new();
        for _ in 0..3 {
            let total = ANA_HEADER + described * ANA_DESCRIPTOR;
            read = vec![0u8; total];
            let mut at = 0;
            while at < total {
                let len = (total - at).min(largest);
                self.read_ana(&mut read[at..at + len], at as u64)?;
                at += len;
            }
            let now = AnaLog::described(&read);
            let first = AnaLog::change_of(&read);
            let whole = now <= described && (total <= largest || self.ana_change()?.0 == first);
            if whole {
                break;
            }
            described = now.max(described);
        }
        Ok(AnaLog::parse_groups(&read))
    }

    pub fn keep_alive(&mut self) -> Result<(), Fault> {
        self.wire
            .command(Step::KeepAlive, Sqe::keep_alive(), &[], None)
            .map(|_| ())
    }

    pub fn shut_down(&mut self) {
        let _ = self.wire.command(
            Step::Property,
            Sqe::property_set(Property::Configuration, SHUTDOWN),
            &[],
            None,
        );
    }

    pub fn depth(&self) -> u16 {
        u16::try_from((self.cap & 0xffff) + 1).unwrap_or(u16::MAX)
    }

    pub fn page(&self) -> u64 {
        4096 << ((self.cap >> 48) & 0xf)
    }

    pub fn largest_transfer(&self) -> Option<u64> {
        match self.identity.mdts {
            0 => None,
            m => Some(self.page() << m),
        }
    }

    pub fn largest_zeroes(&self) -> Option<u64> {
        match self.zeroes_limit {
            0 => None,
            m => Some(self.page() << m),
        }
    }

    pub fn io_queue(
        &self,
        target: &Target,
        qid: u16,
        depth: u16,
        timeout: Duration,
    ) -> Result<Wire, Fault> {
        let mut wire = Wire::open(self.wire.path, timeout)?;
        let data = pdu::connect_data(
            &target.host_id,
            self.cntlid,
            &target.subsystem,
            &target.host_nqn,
        );
        wire.command(
            Step::QueueConnect,
            Sqe::connect(qid, depth - 1, 0),
            &data,
            None,
        )?;
        Ok(wire)
    }
}
