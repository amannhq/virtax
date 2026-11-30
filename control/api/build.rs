fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo::rerun-if-changed=proto");
    println!("cargo::rerun-if-changed=../../machine/proto");
    let files = protox::compile(
        [
            "virtax/control/cluster.proto",
            "virtax/control/network.proto",
            "virtax/control/disk.proto",
            "virtax/control/machine.proto",
            "virtax/control/point.proto",
        ],
        ["proto", "../../machine/proto"],
    )?;
    tonic_prost_build::configure()
        .generate_default_stubs(true)
        .extern_path(".virtax.machine", "::virtax_machine::proto")
        .compile_fds(files)?;
    Ok(())
}
