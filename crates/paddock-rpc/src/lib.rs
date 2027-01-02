//! A trial that never lands (roadmap 2113): gRPC over our own pipes and sockets.
//!
//! The order on each connection: our own first message ([`first`]), then the same handle goes to the async side ([`handover`]), then HTTP/2 and gRPC
//! ([`rpc`]). A stranger is refused before HTTP/2 has read one byte of theirs.

pub mod counted;
pub mod first;
pub mod handover;
pub mod helper;
pub mod load;
pub mod pair;
pub mod rights;
pub mod rpc;
pub mod work;
