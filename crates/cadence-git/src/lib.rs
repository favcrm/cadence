//! Shared Git checkout identity and GitHub verdict status operations.
//! The native callers supply process supervision and keep their own policy.

#![forbid(unsafe_code)]

pub mod github;
pub mod origin;
