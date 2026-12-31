//! Moheng (墨衡) core library — Markdown/LaTeX layout, GPU scene generation,
//! bidirectional source↔layout mapping, post-edit anchor relocation, and
//! traceable offscreen screenshot excerpts.

pub mod atlas;
pub mod batch;
pub mod chunks;
pub mod color;
pub mod config;
pub mod contract;
pub mod culling;
pub mod excerpt;
pub mod fonts;
pub mod highlight;
pub mod images;
pub mod index;
pub mod layout;
pub mod mapping;
pub mod markdown;
pub mod math;
pub mod scene;
pub mod scrollbar;
pub mod search;
pub mod source;
pub mod span;
pub mod theme;
pub mod viewport;
pub mod worker;
