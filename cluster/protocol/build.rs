fn main() -> Result<(), Box<dyn std::error::Error>> {
    let roots: &[&str] = if std::path::Path::new("proto").is_dir() {
        &["proto"]
    } else {
        &["../proto", "../../machine/proto"]
    };
    for root in roots {
        println!("cargo::rerun-if-changed={root}");
    }
    let files = protox::compile(
        [
            "virtax/cluster/cluster.proto",
            "virtax/cluster/ingress.proto",
            "virtax/cluster/services.proto",
            "virtax/cluster/hosted.proto",
            "virtax/cluster/access.proto",
            "virtax/cluster/storage.proto",
            "virtax/cluster/replica.proto",
            "virtax/cluster/nodes.proto",
            "virtax/cluster/changes.proto",
        ],
        roots,
    )?;
    methods(&files)?;
    state_fields(&files)?;
    tonic_prost_build::configure()
        .field_attribute(
            "virtax.cluster.State.segments",
            "#[deprecated(note = \"the pool's places are read through virtax_cluster::state::State::segments and written only by apply::pool\")]",
        )
        .field_attribute(
            "virtax.cluster.State.accounts",
            "#[deprecated(note = \"a kind held as a table: read and written through virtax_cluster::state::State's table, put and delete\")]",
        )
        .generate_default_stubs(true)
        .extern_path(".virtax.machine", "::virtax_machine::proto")
        .compile_fds(files)?;
    Ok(())
}

/// The agreed state's fields as the descriptor declares them: name and field
/// number, for the one encoder that writes a kind held as a table at its place.
fn state_fields(
    files: &protox::prost_reflect::prost_types::FileDescriptorSet,
) -> std::io::Result<()> {
    let mut table = String::from("&[\n");
    for file in files
        .file
        .iter()
        .filter(|file| file.package() == "virtax.cluster")
    {
        for message in file
            .message_type
            .iter()
            .filter(|message| message.name() == "State")
        {
            if !message.oneof_decl.is_empty() {
                return Err(std::io::Error::other(
                    "the agreed state has a oneof: prost writes it at its lowest number whatever variant is set, which the one encoder of the kinds held as tables does not follow",
                ));
            }
            for field in &message.field {
                table.push_str(&format!(
                    "    (\"{}\", {}),\n",
                    field.name(),
                    field.number()
                ));
            }
        }
    }
    table.push(']');
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    std::fs::write(out.join("state_fields.rs"), table)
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
