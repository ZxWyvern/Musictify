//! Crisp 24x24 vector SVG icons for `rustune-gui`.
//!
//! Rendered directly via `iced::widget::svg` with dynamic tinting so icons
//! stay sharp at every DPI with zero external asset files or icon fonts.

use std::sync::OnceLock;

use iced::widget::svg::{self, Handle};
use iced::widget::Svg;
use iced::{Color, Length};

fn render<'a>(handle: Handle, size: f32, color: Color) -> Svg<'a> {
    Svg::new(handle)
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(move |_, _| svg::Style { color: Some(color) })
}

macro_rules! icon_svg {
    ($bytes:expr, $size:expr, $color:expr) => {{
        static HANDLE: OnceLock<Handle> = OnceLock::new();
        let h = HANDLE.get_or_init(|| Handle::from_memory($bytes)).clone();
        render(h, $size, $color)
    }};
}

pub fn home<'a>(size: f32, color: Color, filled: bool) -> Svg<'a> {
    if filled {
        icon_svg!(
            br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M12.7 3.3a1 1 0 0 0-1.4 0l-7.5 6.8a1 1 0 0 0-.3.7V20a1 1 0 0 0 1 1h5v-6h5v6h5a1 1 0 0 0 1-1v-9.2a1 1 0 0 0-.3-.7l-7.5-6.8z"/></svg>"##,
            size,
            color
        )
    } else {
        icon_svg!(
            br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 10.5 12 3l9 7.5V20a1 1 0 0 1-1 1h-5v-6H9v6H4a1 1 0 0 1-1-1v-9.5z"/></svg>"##,
            size,
            color
        )
    }
}

pub fn search<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>"##,
        size,
        color
    )
}

pub fn library<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 19V5M9 19V5M14 6l5 13"/></svg>"##,
        size,
        color
    )
}

pub fn plus<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><path d="M12 5v14M5 12h14"/></svg>"##,
        size,
        color
    )
}

pub fn plus_circle<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"><circle cx="12" cy="12" r="9"/><path d="M12 8v8M8 12h8"/></svg>"##,
        size,
        color
    )
}

pub fn close<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M6 6l12 12M18 6 6 18"/></svg>"##,
        size,
        color
    )
}

pub fn play<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M8 5.2v13.6a.8.8 0 0 0 1.2.7l10.6-6.8a.8.8 0 0 0 0-1.4L9.2 4.5a.8.8 0 0 0-1.2.7z"/></svg>"##,
        size,
        color
    )
}

pub fn pause<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><rect x="6" y="4.5" width="4.5" height="15" rx="1.2"/><rect x="13.5" y="4.5" width="4.5" height="15" rx="1.2"/></svg>"##,
        size,
        color
    )
}

pub fn prev<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><rect x="5" y="5" width="2.5" height="14" rx="1"/><path d="M18.5 5.4a.8.8 0 0 0-1.2-.7L8.2 11.3a.8.8 0 0 0 0 1.4l9.1 6.6a.8.8 0 0 0 1.2-.7V5.4z"/></svg>"##,
        size,
        color
    )
}

pub fn next<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><rect x="16.5" y="5" width="2.5" height="14" rx="1"/><path d="M5.5 5.4a.8.8 0 0 1 1.2-.7l9.1 6.6a.8.8 0 0 1 0 1.4l-9.1 6.6a.8.8 0 0 1-1.2-.7V5.4z"/></svg>"##,
        size,
        color
    )
}

pub fn shuffle<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M16 3h5v5M4 20 21 3M21 16v5h-5M15 15l6 6M4 4l5 5"/></svg>"##,
        size,
        color
    )
}

pub fn repeat<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m17 2 4 4-4 4"/><path d="M3 11V9a3 3 0 0 1 3-3h15M7 22l-4-4 4-4"/><path d="M21 13v2a3 3 0 0 1-3 3H3"/></svg>"##,
        size,
        color
    )
}

pub fn queue<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M4 6h16M4 11h12M4 16h16M4 20h10"/></svg>"##,
        size,
        color
    )
}

pub fn volume<'a>(size: f32, color: Color, muted: bool) -> Svg<'a> {
    if muted {
        icon_svg!(
            br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M11 5 6 9H3v6h3l5 4V5zM22 9l-6 6M16 9l6 6"/></svg>"##,
            size,
            color
        )
    } else {
        icon_svg!(
            br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M11 5 6 9H3v6h3l5 4V5zM15.5 8.5a5 5 0 0 1 0 7M19 5a9.5 9.5 0 0 1 0 14"/></svg>"##,
            size,
            color
        )
    }
}

pub fn download<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3v12m0 0-4-4m4 4 4-4M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/></svg>"##,
        size,
        color
    )
}

pub fn chart<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M5 20V11M12 20V4M19 20v-7"/></svg>"##,
        size,
        color
    )
}

pub fn refresh<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 12a9 9 0 1 1-2.6-6.4L21 8"/><path d="M21 3v5h-5"/></svg>"##,
        size,
        color
    )
}

pub fn shield<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3 4 6v6c0 5 3.4 8.7 8 10 4.6-1.3 8-5 8-10V6l-8-3z"/></svg>"##,
        size,
        color
    )
}

pub fn layers<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m12 3 9 5-9 5-9-5 9-5z"/><path d="m3 12 9 5 9-5"/><path d="m3 16.5 9 5 9-5"/></svg>"##,
        size,
        color
    )
}

pub fn music<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/></svg>"##,
        size,
        color
    )
}

pub fn folder<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z"/></svg>"##,
        size,
        color
    )
}

pub fn minimize<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"><path d="M6 12h12"/></svg>"##,
        size,
        color
    )
}

pub fn maximize<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"><rect x="6" y="6" width="12" height="12" rx="2.2"/></svg>"##,
        size,
        color
    )
}

pub fn trash<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M4 7h16M10 11v6M14 11v6M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12M9 7V4h6v3"/></svg>"##,
        size,
        color
    )
}

pub fn grip<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><circle cx="9" cy="6" r="1.6"/><circle cx="15" cy="6" r="1.6"/><circle cx="9" cy="12" r="1.6"/><circle cx="15" cy="12" r="1.6"/><circle cx="9" cy="18" r="1.6"/><circle cx="15" cy="18" r="1.6"/></svg>"##,
        size,
        color
    )
}

pub fn lyrics<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M12 15a4 4 0 0 0 4-4V6a4 4 0 0 0-8 0v5a4 4 0 0 0 4 4Z"/><path d="M19 11a7 7 0 0 1-14 0M12 18v3M8 21h8"/></svg>"##,
        size,
        color
    )
}

pub fn settings<'a>(size: f32, color: Color) -> Svg<'a> {
    icon_svg!(
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.6 1.6 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.6 1.6 0 0 0-1.8-.3 1.6 1.6 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.2a1.6 1.6 0 0 0-1-1.5 1.6 1.6 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.6 1.6 0 0 0 .3-1.8 1.6 1.6 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.2a1.6 1.6 0 0 0 1.5-1 1.6 1.6 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.6 1.6 0 0 0 1.8.3h.1a1.6 1.6 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.2a1.6 1.6 0 0 0 1 1.5 1.6 1.6 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.6 1.6 0 0 0-.3 1.8v.1a1.6 1.6 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.2a1.6 1.6 0 0 0-1.5 1Z"/></svg>"##,
        size,
        color
    )
}
