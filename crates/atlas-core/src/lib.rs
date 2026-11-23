//! ATLAS 3D core library: everything that is not drawing or windows.
//! It has no GUI dependencies so it can be tested on its own.

pub mod anim;
pub mod curve;
pub mod history;
pub mod text3d;
pub mod i18n;
pub mod io;
pub mod mesh;
pub mod modifiers;
pub mod primitives;
pub mod scene;

pub use glam;
