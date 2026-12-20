//! ant: framed transport, per-connection handling and authorized push.
#[cfg(feature = "local-tls")]
pub mod local_tls;
mod push;
mod session;
mod wire;

pub use push::{
    LatestOutcome, LatestReceipt, PUSH_CAPACITY, PushBinding, PushConnection, PushError,
    PushReceipt, PushTarget,
};
pub use session::{
    ConnectionEnd, Denied, Handler, Reply, ServeOptions, serve, serve_until, serve_with,
    serve_with_push,
};
pub(crate) use wire::invalid;
pub use wire::{
    ERROR, Frame, HEADER, HELLO, MAX_FRAME, PUSH, REQUEST, RESPONSE, VERSION, read_frame,
    write_frame,
};
