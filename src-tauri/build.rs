use std::path::PathBuf;

/// Directory holding the heartbeat `.proto` files (single source of truth).
const PROTO_DIR: &str = "../proto";

fn main() {
    compile_heartbeat_protos();
    tauri_build::build()
}

/// Generate Rust types for every `proto/*.proto` into `OUT_DIR`, one file
/// per protobuf package (e.g. `eedclogger.v1.rs`). See `src/proto.rs`.
fn compile_heartbeat_protos() {
    println!("cargo:rerun-if-changed={PROTO_DIR}");

    let mut protos: Vec<PathBuf> = std::fs::read_dir(PROTO_DIR)
        .expect("read heartbeat proto directory")
        .map(|e| e.expect("read dir entry").path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "proto"))
        .collect();
    protos.sort();
    for p in &protos {
        println!("cargo:rerun-if-changed={}", p.display());
    }

    let fds = protox::compile(&protos, [PROTO_DIR]).expect("compile heartbeat protos");
    prost_build::Config::new()
        // Generated messages are sent to the frontend as camelCase JSON.
        .type_attribute(
            ".",
            "#[derive(serde::Serialize)] #[serde(rename_all = \"camelCase\")]",
        )
        .compile_fds(fds)
        .expect("generate Rust code from heartbeat protos");
}
