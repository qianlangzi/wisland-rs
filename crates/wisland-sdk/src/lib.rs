//! Wisland Plugin SDK (`wisland-sdk`).
//!
//! Provides reusable animation primitives, declarative UI building blocks, and
//! the [`IslandPlugin`] trait so contributors can build new feature tabs for
//! Wisland without modifying the core island body or Direct2D renderer.

pub mod anim;
pub mod plugin;
pub mod ui;

pub use anim::{AnimatedValue, Spring, clamp, ease_out, lerp, smooth};
pub use plugin::{
    AudioRequest, IslandPlugin, PluginContext, PluginEffect, PluginEvent, PluginMeta,
    PluginTabInfo, intern_plugin_id,
};
pub use ui::{PluginView, TextAlign, TextSize, UiNode, UiTone};
pub use wisland_core::shape::{PointF, RectF};
pub use wisland_core::theme::{Glyphs, Palette, Rgba};

/// Convenient glob import for plugin authors: `use wisland_sdk::prelude::*;`
pub mod prelude {
    pub use crate::anim::{AnimatedValue, Spring, clamp, ease_out, lerp, smooth};
    pub use crate::plugin::{
        AudioRequest, IslandPlugin, PluginContext, PluginEffect, PluginEvent, PluginMeta,
        PluginTabInfo,
    };
    pub use crate::ui::{PluginView, TextAlign, TextSize, UiNode, UiTone};
    pub use wisland_core::theme::Glyphs;
}
