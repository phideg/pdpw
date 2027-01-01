//! pdpw: an `egui` code editor over an encrypted, post-quantum-protected
//! `.pdpw` text file.
//!
//! Dependencies point inward: `ui` → `app` → (`storage`, `encryption`),
//! `cli` → `app`. `cleanup` is the end-of-process scrub and clipboard clear.
//! See the module docs for the file format and threat model.
#![forbid(unsafe_code)]

pub mod app;
pub mod cleanup;
pub mod cli;
pub mod encryption;
pub mod search;
pub mod storage;
pub mod ui;
