//! egui widgets: the highlight layout, the editor, the passphrase prompt,
//! and the read-only/edit-mode visuals.
//!
//! Layout code is declarative: state lives in [`crate::app`]; functions here
//! take `&mut` state and the egui context and draw. Pure text logic lives in
//! [`highlight`].

pub mod about;
pub mod editor;
pub mod highlight;
pub mod passphrase;
pub mod theme;
pub mod view;
