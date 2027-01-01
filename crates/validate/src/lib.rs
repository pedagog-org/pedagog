//! Validating an assignment on this machine, as jobs validates an upload: the
//! upload's checks ([`check`]), its image built with a container engine, and
//! its reference solution run against its tests there, judged by
//! [`pedagog_core::results::judge`] ([`engine`]). `cargo xtask validate` runs it
//! over the examples ([`select`]) and prints a line each ([`report`]).

pub mod check;
pub mod engine;
pub mod report;
pub mod select;
