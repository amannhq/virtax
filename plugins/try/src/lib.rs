pub mod proto {
    pub mod init {
        tonic::include_proto!("virtax.init");
    }

    pub mod cluster {
        tonic::include_proto!("virtax.cluster");
    }

    #[allow(
        clippy::large_enum_variant,
        reason = "the machine's protocol is generated as it is"
    )]
    pub mod machine {
        tonic::include_proto!("virtax.machine");
    }

    pub mod echo {
        tonic::include_proto!("virtax.echo");
    }
}
