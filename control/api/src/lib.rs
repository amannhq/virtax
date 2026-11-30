pub mod cluster {
    tonic::include_proto!("virtax.control.cluster");
}

pub mod network {
    tonic::include_proto!("virtax.control.network");
}

#[expect(
    clippy::wrong_self_convention,
    reason = "the operation fromImage is the spec's name"
)]
pub mod disk {
    tonic::include_proto!("virtax.control.disk");
}

pub mod machine {
    tonic::include_proto!("virtax.control.machine");
}

pub mod point {
    tonic::include_proto!("virtax.control.point");
}

pub const PORT: u16 = 7400;
