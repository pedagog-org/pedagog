//! The contract between Pedagog and registry programs, one module per contract
//! version. A registry program is
//! `fn main() { pedagog_registry::v1::serve(MyRegistry::new()) }`; Pedagog
//! calls it through [`v1::Client`].

pub mod v1;
