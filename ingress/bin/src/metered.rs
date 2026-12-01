use std::sync::LazyLock;
use std::time::Instant;

use hickory_proto::op::ResponseCode;
use hickory_proto::rr::RecordType;
use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Histogram, UpDownCounter};
use virtax_program::telemetry::grpc::OTHER;
use virtax_program::telemetry::metrics::ingress;

struct Instruments {
    connections: UpDownCounter<i64>,
    queries: Counter<u64>,
    duration: Histogram<f64>,
}

static INSTRUMENTS: LazyLock<Instruments> = LazyLock::new(|| {
    let meter = opentelemetry::global::meter("virtax-ingress");
    Instruments {
        connections: meter
            .i64_up_down_counter(ingress::CONNECTIONS_ACTIVE)
            .with_unit("{connection}")
            .build(),
        queries: meter
            .u64_counter(ingress::DNS_QUERIES)
            .with_unit("{query}")
            .build(),
        duration: meter
            .f64_histogram(ingress::DNS_DURATION)
            .with_unit("s")
            .build(),
    }
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Host,
    Gateway,
}

impl Kind {
    fn attribute(self) -> [KeyValue; 1] {
        [KeyValue::new(
            "virtax.ingress.kind",
            match self {
                Self::Host => "host",
                Self::Gateway => "gateway",
            },
        )]
    }
}

pub struct Active(Kind);

impl Active {
    pub fn enter(kind: Kind) -> Self {
        INSTRUMENTS.connections.add(1, &kind.attribute());
        Self(kind)
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        INSTRUMENTS.connections.add(-1, &self.0.attribute());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    Nothing,
    Type(RecordType),
}

impl Asked {
    fn name(self) -> String {
        match self {
            Self::Nothing => "NONE".to_owned(),
            Self::Type(RecordType::Unknown(_)) => OTHER.to_owned(),
            Self::Type(kind) => kind.to_string(),
        }
    }
}

pub fn mnemonic(code: ResponseCode) -> &'static str {
    match code {
        ResponseCode::NoError => "NOERROR",
        ResponseCode::FormErr => "FORMERR",
        ResponseCode::ServFail => "SERVFAIL",
        ResponseCode::NXDomain => "NXDOMAIN",
        ResponseCode::NotImp => "NOTIMP",
        ResponseCode::Refused => "REFUSED",
        ResponseCode::YXDomain => "YXDOMAIN",
        ResponseCode::YXRRSet => "YXRRSET",
        ResponseCode::NXRRSet => "NXRRSET",
        ResponseCode::NotAuth => "NOTAUTH",
        ResponseCode::NotZone => "NOTZONE",
        ResponseCode::BADVERS => "BADVERS",
        ResponseCode::BADSIG => "BADSIG",
        ResponseCode::BADKEY => "BADKEY",
        ResponseCode::BADTIME => "BADTIME",
        ResponseCode::BADMODE => "BADMODE",
        ResponseCode::BADNAME => "BADNAME",
        ResponseCode::BADALG => "BADALG",
        ResponseCode::BADTRUNC => "BADTRUNC",
        ResponseCode::BADCOOKIE => "BADCOOKIE",
        ResponseCode::Unknown(_) => OTHER,
    }
}

pub fn answered(asked: Asked, code: ResponseCode, since: Instant) {
    let code = KeyValue::new("dns.response.code", mnemonic(code));
    INSTRUMENTS.queries.add(
        1,
        &[
            KeyValue::new("dns.question.type", asked.name()),
            code.clone(),
        ],
    );
    INSTRUMENTS
        .duration
        .record(since.elapsed().as_secs_f64(), &[code]);
}
