//! Libraries: fetch, verify, extract, build and cache dependency sources.
#[allow(dead_code)] // wired up by tasks 5-9
pub mod archive;
#[allow(dead_code)] // wired up by tasks 5-9
pub mod fetch;
#[cfg(test)]
#[allow(dead_code)] // `hits` is used by the cache tests (task 5)
pub mod testserver;
