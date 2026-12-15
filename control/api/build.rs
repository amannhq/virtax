fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut roots = vec!["proto"];
    if !std::path::Path::new("proto/virtax/machine").is_dir() {
        roots.push("../../machine/proto");
    }
    if !std::path::Path::new("proto/virtax/cluster").is_dir() {
        roots.push("../../cluster/proto");
    }
    for root in &roots {
        println!("cargo::rerun-if-changed={root}");
    }
    let files = protox::compile(
        [
            "virtax/control/cluster.proto",
            "virtax/control/network.proto",
            "virtax/control/disk.proto",
            "virtax/control/machine.proto",
            "virtax/control/point.proto",
            "virtax/control/range.proto",
            "virtax/control/port.proto",
            "virtax/control/gateway.proto",
            "virtax/control/host.proto",
            "virtax/control/zone.proto",
            "virtax/control/issuer.proto",
            "virtax/control/certificate.proto",
            "virtax/control/secret.proto",
            "virtax/control/registry.proto",
            "virtax/control/access.proto",
            "virtax/control/host_service.proto",
            "virtax/control/guest_service.proto",
            "virtax/control/inside.proto",
            "virtax/control/fs.proto",
            "virtax/control/license.proto",
            "virtax/control/usage_reports.proto",
        ],
        &roots,
    )?;
    methods(&files)?;
    no_state_field(&files)?;
    tonic_prost_build::configure()
        .generate_default_stubs(true)
        .type_attribute(
            ".virtax.control.cluster.NodeAnswer.node",
            "#[allow(clippy::large_enum_variant)]",
        )
        .extern_path(".virtax.machine", "::virtax_machine::proto")
        .extern_path(".virtax.cluster", "::virtax_cluster_proto")
        .compile_fds(files)?;
    Ok(())
}

fn methods(files: &protox::prost_reflect::prost_types::FileDescriptorSet) -> std::io::Result<()> {
    let mut table = String::from("&[\n");
    for file in &files.file {
        for service in &file.service {
            table.push_str(&format!(
                "    (\"{}.{}\", &[",
                file.package(),
                service.name()
            ));
            for method in &service.method {
                table.push_str(&format!("\"{}\", ", method.name()));
            }
            table.push_str("]),\n");
        }
    }
    table.push(']');
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    std::fs::write(out.join("methods.rs"), table)
}

/// Refuses a field of type virtax.cluster.State in any message, and a
/// method that takes or answers one: the generated type of the agreed state
/// lacks the kinds held as tables, so the whole state travels and is kept
/// only as the bytes `virtax_cluster::state::State` writes and reads (a
/// `bytes` field).
fn no_state_field(
    files: &protox::prost_reflect::prost_types::FileDescriptorSet,
) -> std::io::Result<()> {
    fn refused(
        within: &str,
        message: &protox::prost_reflect::prost_types::DescriptorProto,
    ) -> Option<String> {
        let name = format!("{within}.{}", message.name());
        message
            .field
            .iter()
            .find(|field| field.type_name() == ".virtax.cluster.State")
            .map(|field| format!("{name}.{}", field.name()))
            .or_else(|| {
                message
                    .nested_type
                    .iter()
                    .find_map(|nested| refused(&name, nested))
            })
    }
    let method = files.file.iter().find_map(|file| {
        file.service.iter().find_map(|service| {
            service.method.iter().find_map(|method| {
                [method.input_type(), method.output_type()]
                    .contains(&".virtax.cluster.State")
                    .then(|| format!("{}.{}.{}", file.package(), service.name(), method.name()))
            })
        })
    });
    match method.or_else(|| {
        files.file.iter().find_map(|file| {
            file.message_type
                .iter()
                .find_map(|message| refused(file.package(), message))
        })
    }) {
        Some(field) => Err(std::io::Error::other(format!(
            "{field} carries virtax.cluster.State: the agreed state travels and is kept only as the bytes virtax_cluster::state::State writes, in a bytes field"
        ))),
        None => Ok(()),
    }
}
