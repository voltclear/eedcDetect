//! Rust types generated from `proto/*.proto` by `build.rs`.
//! Add a module here for each new protobuf package.

pub mod can2modbus {
    pub mod v1 {
        include!(concat!(env!("OUT_DIR"), "/can2modbus.v1.rs"));
    }
}

pub mod modbustcp2tcp {
    pub mod v1 {
        include!(concat!(env!("OUT_DIR"), "/modbustcp2tcp.v1.rs"));
    }
}
