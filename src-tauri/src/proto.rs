//! Rust types generated from `proto/*.proto` by `build.rs`.
//! Add a module here for each new protobuf package.

pub mod eedclogger {
    pub mod v1 {
        include!(concat!(env!("OUT_DIR"), "/eedclogger.v1.rs"));
    }
}
