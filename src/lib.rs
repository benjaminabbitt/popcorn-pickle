//! popcorn-pickle: a passing scenario's real run, as an asciicast v2.
//!
//! Invariant: a cast exists only because the scenario it shows passed. The
//! [`capture::Recorder`] is fed what a real run did (the input of each
//! step's command, the output it printed) and [`capture::Recorder::finish`]
//! yields no cast for a scenario that did not pass. Nothing here runs a
//! command or invents output; timing alone is synthesised, because a test
//! run is instant. Declared secrets are removed, and a cast that could
//! contain a secret is never produced ([`secret`]).

pub mod capture;
pub mod cast;
pub mod secret;
pub mod sink;
pub mod timing;
