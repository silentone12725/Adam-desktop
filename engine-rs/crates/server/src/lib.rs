//! Port of `engine/cmd`: the engine's HTTP server. This crate holds the pieces of it that do not depend on the HTTP stack
//! (the request guard, the event bus, the circuit breaker, the gates, the loopback certificate and the peer check); the
//! binary in `main.rs` assembles them.

pub mod adapters;
pub mod app;
pub mod assemble;
pub mod breaker;
pub mod captions;
pub mod direct;
pub mod engine;
pub mod events;
pub mod gates;
pub mod guard;
pub mod handlers;
pub mod headguard;
mod hrirs;
pub mod httpdate;
pub mod hwinfo;
mod jsonin;
pub mod lifecycle;
#[cfg(test)]
mod live_tests;
pub mod livebuf;
pub mod logcolor;
pub(crate) mod mvbuf;
pub mod mvplay;
mod netstream;
pub mod nosecretlog;
pub mod peercred;
#[cfg(test)]
mod player_route_tests;
pub mod progressive;
#[cfg(test)]
mod route_fake_tests;
#[cfg(test)]
mod route_inventory_tests;
pub mod router;
pub mod serve;
pub mod servecontent;
pub mod source;
pub mod spatial;
pub mod stream;
#[cfg(test)]
pub(crate) mod testutil;
pub mod tls;
pub mod vaapi;
pub mod wavstream;
mod xfade;
