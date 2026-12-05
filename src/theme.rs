//! 配色与样式：ui 与主面板内容共用的唯一来源。

use ratatui::style::{Color, Modifier, Style};

use crate::model::KeyState;

/// 配色：一个地方改，全局跟着变
pub struct Theme;

impl Theme {
    pub const ACCENT: Color = Color::Cyan;
    pub const DIM: Color = Color::DarkGray;
    pub const TEXT: Color = Color::Gray;
    pub const STRONG: Color = Color::White;
    pub const OK: Color = Color::Green;
    pub const WARN: Color = Color::Yellow;
    pub const ERR: Color = Color::Red;
    pub const INFO: Color = Color::Magenta;
    pub const MARK: Color = Color::LightCyan;

    pub fn border(focused: bool) -> Style {
        Style::default().fg(if focused { Self::ACCENT } else { Self::DIM })
    }

    pub fn title(focused: bool) -> Style {
        Style::default()
            .fg(if focused { Self::ACCENT } else { Self::DIM })
            .add_modifier(Modifier::BOLD)
    }

    pub fn label() -> Style {
        Style::default().fg(Self::DIM)
    }

    pub fn value() -> Style {
        Style::default().fg(Self::TEXT)
    }

    pub fn strong() -> Style {
        Style::default()
            .fg(Self::STRONG)
            .add_modifier(Modifier::BOLD)
    }

    pub fn hint() -> Style {
        Style::default().fg(Self::DIM)
    }

    pub fn selected() -> Style {
        Style::default()
            .fg(Color::Black)
            .bg(Self::ACCENT)
            .add_modifier(Modifier::BOLD)
    }

    pub fn key_state(state: KeyState) -> Style {
        Style::default().fg(state.color())
    }
}
