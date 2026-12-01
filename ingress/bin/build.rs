fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo::rerun-if-changed=../../worker/bin/proto");
    let files = protox::compile(["virtax/worker/reach.proto"], ["../../worker/bin/proto"])?;
    tonic_prost_build::configure()
        .generate_default_stubs(true)
        .compile_fds(files)?;
    Ok(())
}
