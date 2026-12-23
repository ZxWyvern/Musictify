//! iOS Liquid Glass tokens and Iced 0.14 widget styles for Rustune.
//!
//! No harsh white wireframe outlines: depth comes from luminous multi-stop
//! ambient gradients, low-opacity translucent frosted sheets with diagonal
//! specular sheen, generous continuous radii, and soft ambient drop shadows.
//! All dynamic tokens come from [`Palette`] so live hot reload tunes the look
//! immediately.

use iced::gradient;
use iced::widget::{button, container, progress_bar, rule, scrollable, slider, text_input};
use iced::{Background, Border, Color, Radians, Shadow};

use crate::hot_reload::Palette;

// ---------------------------------------------------------------------------
// Static constants
// ---------------------------------------------------------------------------

/// Solid fallback background when Reduce Blur (Performance Mode) is on.
pub const CANVAS_BLACK: Color = Color::from_rgb(11.0 / 255.0, 13.0 / 255.0, 20.0 / 255.0);

/// Soft frosted glass fill for pills, search bar, and circular controls.
pub const SURFACE_ELEVATED: Color = Color::from_rgba(1.0, 1.0, 1.0, 0.10);

/// Soft translucent fill for quick-pick tiles and inactive chips.
pub const SURFACE_TILE: Color = Color::from_rgba(1.0, 1.0, 1.0, 0.085);

/// Active/hover frosted glass sheen (matches the iOS active capsule).
pub const SURFACE_TILE_HOVER: Color = Color::from_rgba(1.0, 1.0, 1.0, 0.17);

/// Gentle hover wash for rows.
pub const SURFACE_HOVER: Color = Color::from_rgba(1.0, 1.0, 1.0, 0.09);

/// Semantic confirmation color.
pub const STATUS_OK: Color = Color::from_rgb(48.0 / 255.0, 209.0 / 255.0, 88.0 / 255.0);

/// Semantic error color.
pub const STATUS_ERR: Color = Color::from_rgb(1.0, 105.0 / 255.0, 97.0 / 255.0);

/// Full circular/pill radius.
pub const RADIUS_PILL: f32 = 999.0;

// ---------------------------------------------------------------------------
// Container styles
// ---------------------------------------------------------------------------

/// Full-window ambient backdrop tinted smoothly by the active cover color
/// and darkened by a WCAG contrast-safe scrim (`scrim_alpha`).
pub fn ambient_backdrop(
    p: &Palette,
    ambient: Color,
    scrim_alpha: f32,
    performance_mode: bool,
) -> container::Style {
    let background = if performance_mode {
        Background::Color(p.perf_bg)
    } else {
        let keep = (1.0 - scrim_alpha.clamp(0.35, 0.92)).max(0.12);
        let pool = Color::from_rgba(
            (0.05 + ambient.r * keep * 0.72).clamp(0.04, 0.42),
            (0.05 + ambient.g * keep * 0.72).clamp(0.04, 0.42),
            (0.065 + ambient.b * keep * 0.75).clamp(0.05, 0.45),
            0.34,
        );
        let mist = Color::from_rgba(
            (0.045 + ambient.r * keep * 0.36).clamp(0.035, 0.28),
            (0.048 + ambient.g * keep * 0.36).clamp(0.035, 0.28),
            (0.060 + ambient.b * keep * 0.38).clamp(0.045, 0.32),
            0.24,
        );
        let deep = Color::from_rgba(0.043, 0.045, 0.056, 0.20);
        let grad = gradient::Linear::new(Radians(2.55))
            .add_stop(0.0, pool)
            .add_stop(0.45, mist)
            .add_stop(0.82, deep)
            .add_stop(1.0, Color::from_rgba(0.065, 0.070, 0.088, 0.28));
        Background::Gradient(grad.into())
    };
    container::Style {
        background: Some(background),
        text_color: Some(p.text_primary),
        ..Default::default()
    }
}

/// Borderless translucent Liquid Glass sheet with subtle diagonal specular sheen.
fn liquid_sheet(
    r: f32,
    g: f32,
    b: f32,
    alpha: f32,
    radius: f32,
    text_color: Color,
    border: Border,
) -> container::Style {
    let bg = if alpha >= 0.99 {
        Background::Color(Color::from_rgb(r, g, b))
    } else {
        let top_sheen = Color::from_rgba(
            (r + 0.09).min(1.0),
            (g + 0.09).min(1.0),
            (b + 0.10).min(1.0),
            (alpha + 0.08).min(0.95),
        );
        let mid = Color::from_rgba(r, g, b, alpha);
        let bottom = Color::from_rgba(
            (r + 0.02).min(1.0),
            (g + 0.02).min(1.0),
            (b + 0.025).min(1.0),
            (alpha + 0.03).min(0.95),
        );
        let grad = gradient::Linear::new(Radians(2.75))
            .add_stop(0.0, top_sheen)
            .add_stop(0.45, mid)
            .add_stop(1.0, bottom);
        Background::Gradient(grad.into())
    };
    container::Style {
        background: Some(bg),
        border: Border {
            radius: radius.into(),
            ..border
        },
        text_color: Some(text_color),
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.30),
            offset: iced::Vector::new(0.0, 12.0),
            blur_radius: 28.0,
        },
        ..Default::default()
    }
}

/// Floating Liquid Glass sidebar panel (Your Library and Queue).
pub fn side_panel(p: &Palette, alpha: f32) -> container::Style {
    liquid_sheet(
        p.glass_rgb.0,
        p.glass_rgb.1,
        p.glass_rgb.2,
        alpha,
        p.radius_panel,
        p.text_primary,
        Border {
            color: p.border_subtle,
            width: if p.border_subtle.a > 0.005 { 1.0 } else { 0.0 },
            radius: p.radius_panel.into(),
        },
    )
}

/// Floating Liquid Glass center stage with simple smoked-glass sheen.
pub fn stage_panel(p: &Palette, _ambient: Color, performance_mode: bool) -> container::Style {
    if performance_mode {
        return container::Style {
            background: Some(Background::Color(Color::from_rgb(
                p.stage_bg.r,
                p.stage_bg.g,
                p.stage_bg.b,
            ))),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: p.radius_panel.into(),
            },
            text_color: Some(p.text_primary),
            ..Default::default()
        };
    }

    liquid_sheet(
        p.stage_bg.r,
        p.stage_bg.g,
        p.stage_bg.b,
        p.stage_bg.a,
        p.radius_panel,
        p.text_primary,
        Border {
            color: p.border_subtle,
            width: if p.border_subtle.a > 0.005 { 1.0 } else { 0.0 },
            radius: p.radius_panel.into(),
        },
    )
}

/// Floating Liquid Glass bottom transport capsule.
pub fn player_bar_panel(p: &Palette, alpha: f32) -> container::Style {
    liquid_sheet(
        p.glass_rgb.0,
        p.glass_rgb.1,
        p.glass_rgb.2,
        (alpha + 0.06).min(1.0),
        RADIUS_PILL,
        p.text_primary,
        Border {
            color: p.border_subtle,
            width: if p.border_subtle.a > 0.005 { 1.0 } else { 0.0 },
            radius: RADIUS_PILL.into(),
        },
    )
}

/// Borderless frosted pill wrapping the top search input.
pub fn search_bar_container(_p: &Palette) -> container::Style {
    let grad = gradient::Linear::new(Radians(std::f32::consts::PI))
        .add_stop(0.0, Color::from_rgba(1.0, 1.0, 1.0, 0.14))
        .add_stop(1.0, Color::from_rgba(1.0, 1.0, 1.0, 0.07));
    container::Style {
        background: Some(Background::Gradient(grad.into())),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: RADIUS_PILL.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.18),
            offset: iced::Vector::new(0.0, 4.0),
            blur_radius: 14.0,
        },
        ..Default::default()
    }
}

/// Cover art tile (no outline, soft shadow for lift).
pub fn cover_tile(tint: Color, radius: f32) -> container::Style {
    container::Style {
        background: Some(Background::Color(tint)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: radius.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.25),
            offset: iced::Vector::new(0.0, 4.0),
            blur_radius: 12.0,
        },
        ..Default::default()
    }
}

/// Soft recessed translucent surface for notices, empty states, and stats.
pub fn callout_surface(p: &Palette, bg: Color) -> container::Style {
    container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: p.radius_surface.into(),
        },
        text_color: Some(p.text_primary),
        ..Default::default()
    }
}

/// Borderless format tag (`FLAC`, `OPUS`, `MP3`).
pub fn format_tag(p: &Palette) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.10))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: p.radius_tag.into(),
        },
        text_color: Some(p.text_secondary),
        ..Default::default()
    }
}

/// High-contrast global warning banner for available app updates.
pub fn update_warning_banner(p: &Palette) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(0.22, 0.14, 0.03, 0.90))),
        border: Border {
            color: Color::from_rgba(1.0, 0.74, 0.24, 0.55),
            width: 1.0,
            radius: p.radius_surface.into(),
        },
        text_color: Some(p.text_primary),
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// Button styles
// ---------------------------------------------------------------------------

/// High-contrast white pill button.
pub fn white_pill_button(status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => Color::from_rgb(0.94, 0.94, 0.96),
        button::Status::Pressed => Color::from_rgb(0.84, 0.85, 0.88),
        _ => Color::WHITE,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: Color::BLACK,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: RADIUS_PILL.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.22),
            offset: iced::Vector::new(0.0, 4.0),
            blur_radius: 12.0,
        },
        ..Default::default()
    }
}

/// Borderless frosted filter chip pill (`All`, `Playlists`, `Artists`, `Genres`).
pub fn chip_button(p: &Palette, active: bool, status: button::Status) -> button::Style {
    let (bg, text_color) = if active {
        let c = match status {
            button::Status::Hovered => Color::from_rgb(0.94, 0.94, 0.96),
            _ => Color::WHITE,
        };
        (c, Color::BLACK)
    } else {
        let c = match status {
            button::Status::Hovered | button::Status::Pressed => SURFACE_TILE_HOVER,
            _ => SURFACE_TILE,
        };
        (c, p.text_primary)
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: RADIUS_PILL.into(),
        },
        ..Default::default()
    }
}

/// Circular borderless frosted glass button (top bar Home button).
pub fn circle_surface_button(p: &Palette, active: bool, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered | button::Status::Pressed => SURFACE_TILE_HOVER,
        _ => SURFACE_ELEVATED,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: if active {
            Color::WHITE
        } else {
            p.text_secondary
        },
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: RADIUS_PILL.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.16),
            offset: iced::Vector::new(0.0, 4.0),
            blur_radius: 12.0,
        },
        ..Default::default()
    }
}

/// Dynamic synced lyric line button (glowing frosted highlight when active).
pub fn lyric_line_button(p: &Palette, is_active: bool, status: button::Status) -> button::Style {
    let bg = if is_active {
        Color::from_rgba(p.accent.r, p.accent.g, p.accent.b, 0.22)
    } else {
        match status {
            button::Status::Hovered | button::Status::Pressed => SURFACE_HOVER,
            _ => Color::TRANSPARENT,
        }
    };
    let border = if is_active {
        Border {
            color: Color::from_rgba(p.accent.r, p.accent.g, p.accent.b, 0.55),
            width: 1.0,
            radius: p.radius_surface.into(),
        }
    } else {
        Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: p.radius_surface.into(),
        }
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: if is_active {
            p.text_primary
        } else {
            p.text_secondary
        },
        border,
        shadow: if is_active {
            Shadow {
                color: Color::from_rgba(p.accent.r, p.accent.g, p.accent.b, 0.24),
                offset: iced::Vector::new(0.0, 6.0),
                blur_radius: 18.0,
            }
        } else {
            Shadow::default()
        },
        ..Default::default()
    }
}

/// Borderless frosted quick-pick horizontal tile button.
pub fn quick_tile_button(p: &Palette, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered | button::Status::Pressed => SURFACE_TILE_HOVER,
        _ => SURFACE_TILE,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: p.text_primary,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: p.radius_control.into(),
        },
        ..Default::default()
    }
}

/// Card tile button for shelf items (Recents / Artists / Genres).
pub fn shelf_card_button(p: &Palette, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered | button::Status::Pressed => Some(Background::Color(SURFACE_HOVER)),
        _ => None,
    };
    button::Style {
        background: bg,
        text_color: p.text_primary,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: p.radius_surface.into(),
        },
        ..Default::default()
    }
}

/// Borderless list / sidebar row button with frosted active pill.
pub fn row_button(p: &Palette, active: bool, status: button::Status) -> button::Style {
    let background = if active {
        Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.14)))
    } else {
        match status {
            button::Status::Hovered => Some(Background::Color(SURFACE_HOVER)),
            button::Status::Pressed => {
                Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.14)))
            }
            _ => None,
        }
    };
    button::Style {
        background,
        text_color: if active { p.accent } else { p.text_primary },
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: p.radius_control.into(),
        },
        ..Default::default()
    }
}

/// Subtle ghost icon button (transport, top-right utilities, close buttons).
pub fn icon_button(p: &Palette, active: bool, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered | button::Status::Pressed => Some(Background::Color(SURFACE_HOVER)),
        _ => None,
    };
    button::Style {
        background: bg,
        text_color: if active {
            p.accent
        } else {
            match status {
                button::Status::Hovered => Color::WHITE,
                _ => p.text_secondary,
            }
        },
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: RADIUS_PILL.into(),
        },
        ..Default::default()
    }
}

/// Destructive confirm button (muted coral fill, dark ink).
pub fn danger_button(status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => Color::from_rgb(1.0, 130.0 / 255.0, 122.0 / 255.0),
        button::Status::Pressed => Color::from_rgb(230.0 / 255.0, 95.0 / 255.0, 88.0 / 255.0),
        _ => STATUS_ERR,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: Color::BLACK,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: RADIUS_PILL.into(),
        },
        ..Default::default()
    }
}

/// Custom frameless window close button with soft muted-red hover wash.
pub fn window_close_button(status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => Some(Background::Color(Color::from_rgba(
            232.0 / 255.0,
            68.0 / 255.0,
            68.0 / 255.0,
            0.78,
        ))),
        button::Status::Pressed => Some(Background::Color(Color::from_rgba(
            200.0 / 255.0,
            52.0 / 255.0,
            52.0 / 255.0,
            0.90,
        ))),
        _ => None,
    };
    button::Style {
        background: bg,
        text_color: Color::WHITE,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: RADIUS_PILL.into(),
        },
        ..Default::default()
    }
}

/// Borderless frosted pill button (`+ Create`, `Scan`).
pub fn create_pill_button(p: &Palette, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered | button::Status::Pressed => SURFACE_TILE_HOVER,
        _ => SURFACE_ELEVATED,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: p.text_primary,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: RADIUS_PILL.into(),
        },
        ..Default::default()
    }
}

/// Solid accent action button.
pub fn accent_button(p: &Palette, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => p.accent_hover,
        _ => p.accent,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: p.accent_ink,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: RADIUS_PILL.into(),
        },
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// Inputs, sliders, scrollbars, rules
// ---------------------------------------------------------------------------

/// Transparent text input inside the global frosted search pill.
pub fn bare_search_input(p: &Palette, _status: text_input::Status) -> text_input::Style {
    text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 0.0.into(),
        },
        icon: p.text_secondary,
        placeholder: p.text_secondary,
        value: p.text_primary,
        selection: Color::from_rgba(p.accent.r, p.accent.g, p.accent.b, 0.35),
    }
}

/// Borderless frosted text input (subtle accent ring only on keyboard focus).
pub fn text_field(p: &Palette, status: text_input::Status) -> text_input::Style {
    let (bg, border_color, width) = match status {
        text_input::Status::Focused { .. } => (
            Color::from_rgba(1.0, 1.0, 1.0, 0.12),
            Color::from_rgba(p.accent.r, p.accent.g, p.accent.b, 0.55),
            1.0,
        ),
        text_input::Status::Hovered => (
            Color::from_rgba(1.0, 1.0, 1.0, 0.11),
            Color::TRANSPARENT,
            0.0,
        ),
        _ => (
            Color::from_rgba(1.0, 1.0, 1.0, 0.075),
            Color::TRANSPARENT,
            0.0,
        ),
    };
    text_input::Style {
        background: Background::Color(bg),
        border: Border {
            color: border_color,
            width,
            radius: RADIUS_PILL.into(),
        },
        icon: p.text_secondary,
        placeholder: p.text_tertiary,
        value: p.text_primary,
        selection: Color::from_rgba(p.accent.r, p.accent.g, p.accent.b, 0.35),
    }
}

/// Slim rounded progress bar used for per-song download progress rows.
pub fn download_progress_bar(p: &Palette) -> progress_bar::Style {
    progress_bar::Style {
        background: Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.14)),
        bar: Background::Color(p.accent),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: RADIUS_PILL.into(),
        },
    }
}

/// Slim seek/volume slider: crisp white fill at rest, accent on hover/drag.
pub fn spotify_slider(p: &Palette, status: slider::Status) -> slider::Style {
    let (active_color, handle_radius) = match status {
        slider::Status::Hovered | slider::Status::Dragged => (p.accent, 6.0),
        slider::Status::Active => (Color::WHITE, 0.0),
    };
    slider::Style {
        rail: slider::Rail {
            backgrounds: (
                Background::Color(active_color),
                Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.22)),
            ),
            width: 4.0,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: RADIUS_PILL.into(),
            },
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle {
                radius: handle_radius,
            },
            background: Background::Color(Color::WHITE),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        },
    }
}

/// Minimal rounded scrollbar that recedes until hovered.
pub fn quiet_scrollable(p: &Palette, status: scrollable::Status) -> scrollable::Style {
    let scroller_color = match status {
        scrollable::Status::Dragged { .. } => Color::from_rgba(1.0, 1.0, 1.0, 0.42),
        scrollable::Status::Hovered { .. } => Color::from_rgba(1.0, 1.0, 1.0, 0.28),
        scrollable::Status::Active { .. } => Color::from_rgba(1.0, 1.0, 1.0, 0.12),
    };
    let rail = scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: Background::Color(scroller_color),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: RADIUS_PILL.into(),
            },
        },
    };
    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
        auto_scroll: scrollable::AutoScroll {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
            shadow: Shadow::default(),
            icon: p.text_secondary,
        },
    }
}

/// Whisper-subtle horizontal separator.
pub fn hairline_rule(_p: &Palette) -> rule::Style {
    rule::Style {
        color: Color::from_rgba(1.0, 1.0, 1.0, 0.06),
        radius: 0.0.into(),
        fill_mode: rule::FillMode::Full,
        snap: true,
    }
}
