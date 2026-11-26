//! ATLAS 3D core library: everything that is not drawing or windows.
//! It has no GUI dependencies so it can be tested on its own.

pub mod anim;
pub mod audio;
pub mod fluid;
pub mod forces;
pub mod history;
pub mod i18n;
pub mod io;
pub mod joints;
pub mod mesh;
pub mod modifiers;
pub mod particles;
pub mod physics;
pub mod primitives;
pub mod scene;
pub mod sculpt;
pub mod sim;
pub mod softbody;
pub mod texture;
pub mod uv;
pub mod video;

pub use glam;
