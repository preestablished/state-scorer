#![forbid(unsafe_code)]

pub fn health_version() -> &'static str {
    determinism_proto_tag()
}

fn determinism_proto_tag() -> &'static str {
    "proto-v0.1.0"
}
