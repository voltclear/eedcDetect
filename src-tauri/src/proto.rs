//! Rust types generated from `proto/*.proto` by `build.rs`.
//! Add a module here for each new protobuf package.

pub mod can2modbus {
    pub mod v1 {
        include!(concat!(env!("OUT_DIR"), "/can2modbus.v1.rs"));
    }
}

pub mod modbusrtu2tcp {
    pub mod v1 {
        include!(concat!(env!("OUT_DIR"), "/modbusrtu2tcp.v1.rs"));
    }
}
