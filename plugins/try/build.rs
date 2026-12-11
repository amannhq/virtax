fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo::rerun-if-changed=proto");
    let files = protox::compile(
        [
            "virtax/echo/echo.proto",
            "virtax/init/guest.proto",
            "virtax/cluster/hosted.proto",
        ],
        [
            "proto",
            "../../guest/init/proto",
            "../../cluster/proto",
            "../../machine/proto",
        ],
    )?;
    no_state_field(&files)?;
    let files = without_the_agreed_state(files);
    tonic_prost_build::configure()
        .generate_default_stubs(true)
        .compile_fds(files)?;
    Ok(())
}

/// The protocol's files without the agreed state, which hosted.proto's
/// import of the cluster's protocol would otherwise generate here again,
/// whole: only the protocol crate's type of it lacks the kinds held as
/// tables, so it stays the only one (`virtax-cluster`'s source test).
fn without_the_agreed_state(
    mut files: protox::prost_reflect::prost_types::FileDescriptorSet,
) -> protox::prost_reflect::prost_types::FileDescriptorSet {
    for file in &mut files.file {
        if file.package() == "virtax.cluster" {
            file.message_type
                .retain(|message| message.name() != "State");
            file.source_code_info = None;
        }
    }
    files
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
