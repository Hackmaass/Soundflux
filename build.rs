//! Puts the icon and the app's name into the exe.
fn main() {
    println!("cargo:rerun-if-changed=assets");
    let version = env!("CARGO_PKG_VERSION").replace('.', ",");
    embed_resource::compile("assets/soundflux.rc", [format!("SF_VERSION={version},0")])
        .manifest_required()
        .unwrap();
}
