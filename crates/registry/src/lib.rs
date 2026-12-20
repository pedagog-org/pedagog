//! The contract between Pedagog and registry interfaces, one module per contract
//! version. A registry interface is
//! `fn main() { pedagog_registry::v1::serve(MyRegistry::new()) }`; Pedagog
//! calls it through [`v1::Client`].

pub mod v1;
