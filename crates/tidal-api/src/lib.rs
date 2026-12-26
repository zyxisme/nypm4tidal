//! TIDAL client of nypm4tidal: the three logins, the server-wide sessions,
//! the legacy v1 catalog, the official OpenAPI fallback and playback
//! manifests. The HTTP layer in the server crate only wraps this.

pub mod auth;
pub mod client;
pub mod config;
pub mod error;
pub mod manifest;
pub mod normalize;
pub mod pages;
pub mod session;
pub mod v1;
pub mod v2;
pub mod xml;

pub use client::{
    AccountStatus, DeviceLoginPoll, DeviceLoginStart, LegacyKind, PkceLoginStart, Quality,
    TidalClient, VideoPlayback,
};
pub use config::Config;
pub use error::{ApiError, Result};
pub use manifest::{Playback, Segment};
pub use v1::{LikedKind, SearchKind};
