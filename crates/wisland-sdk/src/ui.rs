//! Declarative UI building blocks for Wisland plugins.
//!
//! Plugins describe their interface with [`UiNode`] trees instead of issuing
//! raw Direct2D calls. The host renderer (`wisland-render`) paints every node
//! natively with Wisland's frosted-glass cards, active theme palette, hover
//! feedback, and DirectWrite typography.

/// Semantic color tone mapped to the active Wisland [`wisland_core::theme::Palette`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UiTone {
    #[default]
    Neutral,
    Accent,
    Success,
    Warning,
    Danger,
    Muted,
}

/// Typography size preset matching Wisland's built-in text hierarchy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextSize {
    /// Large hero numbers / timers (e.g. `25:00`).
    Display,
    /// Section or card headline.
    Title,
    /// Default body copy.
    #[default]
    Body,
    /// Secondary caption / helper text.
    Caption,
}

/// Horizontal text alignment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextAlign {
    #[default]
    Start,
    Center,
    End,
}

/// Declarative view returned by [`crate::IslandPlugin::view`].
#[derive(Clone, Debug, PartialEq)]
pub struct PluginView {
    /// Optional dynamic height override for the expanded island body.
    /// When `None`, `PluginMeta::preferred_height` is used.
    pub preferred_height: Option<f32>,
    /// Root UI node rendered inside the plugin tab's content area.
    pub root: UiNode,
}

impl PluginView {
    pub fn new(root: UiNode) -> Self {
        Self {
            preferred_height: None,
            root,
        }
    }

    pub fn with_height(mut self, height: f32) -> Self {
        self.preferred_height = Some(height.max(120.0));
        self
    }
}

/// Composable UI primitives rendered natively by Wisland.
#[derive(Clone, Debug, PartialEq)]
pub enum UiNode {
    /// Vertical stack of child nodes.
    Column {
        gap: f32,
        padding: f32,
        children: Vec<UiNode>,
    },
    /// Horizontal row of child nodes (shares available width evenly or by flex).
    Row {
        gap: f32,
        padding: f32,
        children: Vec<UiNode>,
    },
    /// Translucent glass card matching Wisland's built-in cards.
    Card {
        title: Option<String>,
        subtitle: Option<String>,
        tone: UiTone,
        padding: f32,
        child: Box<UiNode>,
    },
    /// Styled text label.
    Text {
        text: String,
        size: TextSize,
        tone: UiTone,
        align: TextAlign,
    },
    /// Compact rounded pill tag.
    Badge {
        text: String,
        tone: UiTone,
    },
    /// Interactive rounded button. Emits [`crate::PluginEvent::Click`] with `id`.
    Button {
        id: String,
        label: String,
        glyph: Option<char>,
        tone: UiTone,
        active: bool,
        disabled: bool,
    },
    /// Interactive on/off switch row. Emits [`crate::PluginEvent::Click`] with `id`.
    Toggle {
        id: String,
        label: String,
        description: Option<String>,
        checked: bool,
    },
    /// Smooth rounded progress bar (`value` clamped to `0.0..=1.0`).
    Progress {
        value: f32,
        label: Option<String>,
        tone: UiTone,
    },
    /// Interactive horizontal slider (`value` in `0.0..=1.0`).
    /// Emits [`crate::PluginEvent::SliderChange`] with `id` and normalized value.
    Slider {
        id: String,
        label: String,
        value: f32,
        display: Option<String>,
    },
    /// Subtle horizontal separator line.
    Divider,
    /// Flexible empty space inside a `Row` or `Column`.
    Spacer {
        flex: f32,
    },
    /// Fixed pixel gap.
    FixedSpace {
        size: f32,
    },
}

impl UiNode {
    pub fn column(gap: f32, children: Vec<UiNode>) -> Self {
        Self::Column {
            gap,
            padding: 0.0,
            children,
        }
    }

    pub fn row(gap: f32, children: Vec<UiNode>) -> Self {
        Self::Row {
            gap,
            padding: 0.0,
            children,
        }
    }

    pub fn card(child: UiNode) -> Self {
        Self::Card {
            title: None,
            subtitle: None,
            tone: UiTone::Neutral,
            padding: 12.0,
            child: Box::new(child),
        }
    }

    pub fn titled_card(title: impl Into<String>, subtitle: Option<String>, child: UiNode) -> Self {
        Self::Card {
            title: Some(title.into()),
            subtitle,
            tone: UiTone::Neutral,
            padding: 12.0,
            child: Box::new(child),
        }
    }

    pub fn display_text(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            size: TextSize::Display,
            tone: UiTone::Neutral,
            align: TextAlign::Center,
        }
    }

    pub fn title(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            size: TextSize::Title,
            tone: UiTone::Neutral,
            align: TextAlign::Start,
        }
    }

    pub fn text(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            size: TextSize::Body,
            tone: UiTone::Neutral,
            align: TextAlign::Start,
        }
    }

    pub fn caption(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            size: TextSize::Caption,
            tone: UiTone::Muted,
            align: TextAlign::Start,
        }
    }

    pub fn badge(text: impl Into<String>, tone: UiTone) -> Self {
        Self::Badge {
            text: text.into(),
            tone,
        }
    }

    pub fn button(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self::Button {
            id: id.into(),
            label: label.into(),
            glyph: None,
            tone: UiTone::Neutral,
            active: false,
            disabled: false,
        }
    }

    pub fn accent_button(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self::Button {
            id: id.into(),
            label: label.into(),
            glyph: None,
            tone: UiTone::Accent,
            active: true,
            disabled: false,
        }
    }

    pub fn toggle(id: impl Into<String>, label: impl Into<String>, checked: bool) -> Self {
        Self::Toggle {
            id: id.into(),
            label: label.into(),
            description: None,
            checked,
        }
    }

    pub fn progress(value: f32, tone: UiTone) -> Self {
        Self::Progress {
            value: value.clamp(0.0, 1.0),
            label: None,
            tone,
        }
    }

    pub fn slider(
        id: impl Into<String>,
        label: impl Into<String>,
        value: f32,
        display: impl Into<String>,
    ) -> Self {
        Self::Slider {
            id: id.into(),
            label: label.into(),
            value: value.clamp(0.0, 1.0),
            display: Some(display.into()),
        }
    }

    pub fn spacer(flex: f32) -> Self {
        Self::Spacer { flex: flex.max(0.0) }
    }

    pub fn space(size: f32) -> Self {
        Self::FixedSpace { size: size.max(0.0) }
    }
}
