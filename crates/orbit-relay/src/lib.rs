//! Orbit Relay — zero-knowledge WebSocket relay server for Orbit Remote.
//!
//! Routes end-to-end encrypted envelopes between an Orbit desktop host
//! (`/ws/desktop`) and its paired mobile devices (`/ws/device`), handles
//! single-use QR pairing codes, enforces per-connection limits, serves static
//! web assets from `ORBIT_RELAY_WEB_DIR`, sends content-free Web Push (VAPID)
//! wake-ups, and exposes `GET /healthz`, `GET /api/version` and
//! `GET /push/public-key`.

pub mod config;
pub mod push;
pub mod rate_limit;
pub mod server;
pub mod state;
mod version;

pub use config::RelayConfig;
pub use rate_limit::TokenBucket;
pub use server::{build_router, RelayServer};
pub use state::{RawFrameTap, RelayState};
