fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo::rerun-if-changed=../../proto");
    let files = protox::compile(
        ["headroom/headroom.proto", "virtax/init/guest.proto", "virtax/cluster/hosted.proto"],
        ["../../proto"],
    )?;
    tonic_prost_build::configure().compile_fds(files)?;
    Ok(())
}
