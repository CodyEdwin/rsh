//! Powerlevel10k-style prompt engine: configuration, segments, themes, git
//! integration, asynchronous worker snapshots and rendering.

pub mod config;
pub mod info;
pub mod render;
pub mod worker;

pub use config::{Glyphs, PromptConfig, SEGMENT_NAMES, Theme};
pub use info::{BatteryInfo, GitInfo, battery_info, git_info};
pub use render::{
    PromptFacts, RenderedPrompt, colors_enabled, render_indicator, render_prompt, strip_ansi,
    visible_width,
};
pub use worker::{PromptShared, PromptUpdater};
