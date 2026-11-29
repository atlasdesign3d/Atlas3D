//! ATLAS 3D core library: everything that is not drawing or windows.
//! It has no GUI dependencies so it can be tested on its own.

pub mod addon;
pub mod anim;
pub mod batch_backup;
pub mod timeline;
pub mod curve;
pub mod deform;
pub mod audio;
pub mod camera_fx;
pub mod cinema;
pub mod constraints;
pub mod csg;
pub mod decimate;
pub mod expr;
pub mod bake;
pub mod fluid;
pub mod forces;
pub mod history;
pub mod incoming;
pub mod text3d;
pub mod i18n;
pub mod io;
pub mod lens;
pub mod look;
pub mod material_lib;
pub mod metaball;
pub mod nodes;
pub mod joints;
pub mod mesh;
pub mod mesh_ops;
pub mod mesh_tools;
pub mod onion;
pub mod modifiers;
pub mod paint;
pub mod particles;
pub mod pattern;
pub mod perf;
pub mod shared;
pub mod viewcost;
pub mod physics;
pub mod realism;
pub mod primitives;
pub mod projects;
pub mod report;
pub mod rig;
pub mod scene;
pub mod script;
pub mod sculpt;
pub mod shapegen;
pub mod stability;
pub mod stats;
pub mod surface;
pub mod sim;
pub mod softbody;
pub mod texture;
pub mod touch;
pub mod ux;
pub mod uv;
pub mod video;
pub mod world;

pub use glam;

pub mod remesh;
pub mod multires;

pub mod secondary;
pub mod weights;
pub mod selection;
pub mod expressions;
pub mod quickchar;
pub mod autorig;
pub mod retarget;

pub mod attachments;
pub mod lipsync;
