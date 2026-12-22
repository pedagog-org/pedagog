//! Contract 1. New optional fields and new target or signal names don't change
//! the number; anything that breaks an older peer does.

mod client;
mod error;
#[cfg(feature = "http")]
mod http;
#[cfg(feature = "listen")]
mod listen;
mod serve;
mod types;
mod wire;

use std::path::Path;

pub use client::{Call, Client, ContainerRunner, Output, ProcessRunner, Runner, Shared};
pub use error::{CallError, Error};
#[cfg(feature = "http")]
pub use http::HttpRunner;
pub use serve::serve;
pub use types::{
    Context, Download, File, Lock, Locked, Missing, Note, Opaque, Provenance, Signal, SignalKind,
    Target, Verified, Version, Wanted,
};

/// This module's contract number, carried by every request and response.
pub const CONTRACT: u32 = 1;

/// A registry: what a registry interface implements and hands to [`serve`].
/// Implement it with `async fn`s; their futures must be `Send`.
pub trait Registry {
    /// Every version of a package.
    fn versions(&self, id: &str) -> impl Future<Output = Result<Vec<Version>, Error>> + Send;

    /// The exact files for what's wanted in this context, everything they need
    /// included, each package once, with notes on anything left out.
    fn lock(
        &self,
        wanted: &[Wanted],
        context: &Context,
    ) -> impl Future<Output = Result<Lock, Error>> + Send;

    /// Whether the file downloaded to `path` matches `file`'s provenance, with
    /// its signature (when it has one apart from the file) at `signature`.
    fn verify(
        &self,
        file: &File,
        path: &Path,
        signature: Option<&Path>,
    ) -> impl Future<Output = Result<Verified, Error>> + Send;

    /// What the registry says about these packages (deprecated, delisted, …).
    fn signals(&self, ids: &[String]) -> impl Future<Output = Result<Vec<Signal>, Error>> + Send;
}

#[cfg(test)]
pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}
