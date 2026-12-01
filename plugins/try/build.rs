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
    tonic_prost_build::configure()
        .generate_default_stubs(true)
        .compile_fds(files)?;
    Ok(())
}
