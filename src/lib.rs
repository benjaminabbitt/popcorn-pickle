//! popcorn-pickle: a scenario's real run, as an asciicast v2.
//!
//! Invariant: a cast shows what the run really did, passing or failing. The
//! [`capture::Recorder`] is fed what a real run did (the input of each
//! step's command, the output it printed; or a terminal session's real
//! reads and input, with when they happened). A failed run's cast is marked
//! failed, and [`capture::Recorder::finish`] returns it inside an error
//! unless the failure was expected (a deliberate demo). Nothing here runs a
//! command or invents output; timing alone is synthesised, because a test
//! run is instant (a session keeps its real timing, its long pauses cut
//! and its echoed input typed out). Declared secrets are removed, and a cast that could
//! contain a secret is never produced ([`secret`]).

pub mod capture;
pub mod cast;
pub mod secret;
mod screen;
pub mod sink;
pub mod timing;
