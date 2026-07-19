//! takein-core — the engine behind Shmoogl Take-In.
//! Reads Google Takeout archives in place (never extracts, never mutates),
//! indexes everything into a disposable SQLite database, and serves paged
//! queries plus organized exports.

pub mod db;
pub mod detect;
pub mod export;
pub mod ingest;
pub mod parsers;
pub mod progress;
pub mod query;
pub mod source;
pub mod thumbs;
pub mod util;

pub use progress::{Progress, Reporter};
pub use rusqlite;
