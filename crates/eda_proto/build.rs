//! Compiles the contract without `protoc`, which is not on a stock Windows machine.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=proto/eda.proto");
    let descriptors = protox::compile(["proto/eda.proto"], ["proto"])?;
    tonic_prost_build::configure()
        .bytes(".eda.v1.DeltaChunk")
        // Connections, and with them the TLS setup, are the business of the two programs.
        .build_transport(false)
        .compile_fds(descriptors)?;
    Ok(())
}
