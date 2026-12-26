//! Everything that uses the network: terminology servers, packages, and resources on the web.
//!
//! Nothing here is used unless the application asks for it. The rest of the crate never opens a
//! connection by itself: it works through the traits [`Server`](crate::terminology::Server),
//! [`Fetcher`](crate::validator::advisor::Fetcher), [`Web`](crate::formats::web::Web) and others, and
//! this module has the implementations of them that go to the network.
//!
//! All connections go through [`Access`], which decides what may be fetched, as Java's
//! `ManagedWebAccess` does, and then through an [`Http`] client. The crate has one, [`Client`], if the
//! feature `http-client` is on; an application that has its own only needs to implement [`Http`].

pub mod access;
#[cfg(feature = "http-client")]
mod client;
pub mod fetcher;
pub mod files;
pub mod http;
pub mod log;
pub mod packages;
#[cfg(feature = "tape")]
pub mod tape;
pub mod terminology;
pub mod url;

pub use access::{Access, Settings};
#[cfg(feature = "http-client")]
pub use client::Client;
pub use http::Http;
