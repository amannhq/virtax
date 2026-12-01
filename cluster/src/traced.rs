use tonic::transport::Channel;
use virtax_program::TraceContext;

#[cfg(feature = "telemetry")]
pub type Up = virtax_program::telemetry::grpc::GrpcClientService<Channel>;
#[cfg(not(feature = "telemetry"))]
pub type Up = Channel;

#[cfg(feature = "telemetry")]
pub fn up(channel: Channel) -> Up {
    virtax_program::telemetry::grpc::traced_channel(
        channel,
        crate::proto::METHODS,
        virtax_program::telemetry::grpc::nodes_trace_mode,
    )
}

#[cfg(not(feature = "telemetry"))]
pub fn up(channel: Channel) -> Up {
    channel
}

#[cfg(feature = "telemetry")]
pub fn current() -> Option<TraceContext> {
    virtax_program::telemetry::propagate::current_trace_context()
}

#[cfg(not(feature = "telemetry"))]
pub fn current() -> Option<TraceContext> {
    None
}
