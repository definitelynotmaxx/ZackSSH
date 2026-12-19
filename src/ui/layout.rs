//! Responsive layout geometry shared by the renderer and the app.
//!
//! Two layouts exist:
//!
//! * **Wide** (`cols >= WIDE_MIN_WIDTH`): a Termius-style shell with a host
//!   sidebar on the left, a one-column divider, a tab bar on top of the main
//!   area and a status bar at the bottom of the main area.
//! * **Compact**: the sidebar and tab bar collapse; the host list fills the
//!   screen and the terminal uses every row except the status bar.
//!
//! The app uses [`terminal_viewport`] to size the emulator and the remote PTY,
//! so the SSH session always matches what is actually visible.

use ratatui::layout::Rect;

/// Minimum terminal width (columns) for the wide (Termius-style) layout.
pub const WIDE_MIN_WIDTH: u16 = 88;
/// Width of the host sidebar in the wide layout.
pub const SIDEBAR_WIDTH: u16 = 30;
/// Width of the divider column between the sidebar and the main area.
pub const DIVIDER_WIDTH: u16 = 1;
/// Height of the tab bar at the top of the main area.
pub const TAB_BAR_HEIGHT: u16 = 1;
/// Height of the status bar.
pub const STATUS_BAR_HEIGHT: u16 = 1;

/// Whether a terminal of `cols` columns uses the wide layout.
pub fn is_wide(cols: u16) -> bool {
    cols >= WIDE_MIN_WIDTH
}

/// Viewport `(cols, rows)` of the terminal emulator for a full window size.
pub fn terminal_viewport(cols: u16, rows: u16) -> (u16, u16) {
    let cols = cols.max(1);
    let rows = rows.max(1);
    if is_wide(cols) {
        let width = cols.saturating_sub(SIDEBAR_WIDTH + DIVIDER_WIDTH).max(1);
        let height = rows.saturating_sub(TAB_BAR_HEIGHT + STATUS_BAR_HEIGHT).max(1);
        (width, height)
    } else {
        (cols, rows.saturating_sub(STATUS_BAR_HEIGHT).max(1))
    }
}

/// Rectangles of the wide layout, relative to the full frame `area`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WideLayout {
    /// Host sidebar on the left (full height).
    pub sidebar: Rect,
    /// Vertical divider column between sidebar and main area.
    pub divider: Rect,
    /// Tab bar at the top of the main area.
    pub tab_bar: Rect,
    /// Main content below the tab bar and above the status bar.
    pub content: Rect,
    /// Status bar at the bottom of the main area.
    pub status_bar: Rect,
}

/// Split `area` into the wide-layout regions. Every rectangle is clamped to
/// `area`, so this is safe for tiny sizes too (some regions may be empty).
pub fn wide_layout(area: Rect) -> WideLayout {
    let height = area.height;
    let sidebar_width = SIDEBAR_WIDTH.min(area.width);
    let sidebar = Rect::new(area.x, area.y, sidebar_width, height);

    let divider_x = area.x.saturating_add(sidebar_width);
    let divider_width = if sidebar_width == SIDEBAR_WIDTH {
        DIVIDER_WIDTH.min(area.width.saturating_sub(sidebar_width))
    } else {
        0
    };
    let divider = Rect::new(divider_x, area.y, divider_width, height);

    let main_x = divider_x.saturating_add(divider_width);
    let main_right = area.x.saturating_add(area.width);
    let main_width = main_right.saturating_sub(main_x);

    let tab_height = TAB_BAR_HEIGHT.min(height);
    let tab_bar = Rect::new(main_x, area.y, main_width, tab_height);

    let status_height =
        if height > tab_height { STATUS_BAR_HEIGHT.min(height - tab_height) } else { 0 };
    let status_y = area.y.saturating_add(height.saturating_sub(status_height));
    let status_bar = Rect::new(main_x, status_y, main_width, status_height);

    let content_y = area.y.saturating_add(tab_height);
    let content_height = status_y.saturating_sub(content_y);
    let content = Rect::new(main_x, content_y, main_width, content_height);

    WideLayout { sidebar, divider, tab_bar, content, status_bar }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_and_wide_viewports_match_the_layout() {
        assert!(!is_wide(87));
        assert!(is_wide(88));
        // Compact: full width, last row reserved for the status bar.
        assert_eq!(terminal_viewport(80, 24), (80, 23));
        assert_eq!(terminal_viewport(1, 1), (1, 1));
        assert_eq!(terminal_viewport(0, 0), (1, 1));
        // Wide: sidebar + divider on the left, tab bar and status bar on top
        // and bottom of the main area.
        assert_eq!(terminal_viewport(88, 24), (57, 22));
        assert_eq!(terminal_viewport(120, 32), (89, 30));
    }

    #[test]
    fn wide_layout_regions_tile_the_frame() {
        let area = Rect::new(0, 0, 120, 32);
        let layout = wide_layout(area);
        assert_eq!(layout.sidebar, Rect::new(0, 0, 30, 32));
        assert_eq!(layout.divider, Rect::new(30, 0, 1, 32));
        assert_eq!(layout.tab_bar, Rect::new(31, 0, 89, 1));
        assert_eq!(layout.content, Rect::new(31, 1, 89, 30));
        assert_eq!(layout.status_bar, Rect::new(31, 31, 89, 1));
        assert_eq!((layout.content.width, layout.content.height), terminal_viewport(120, 32));
    }

    #[test]
    fn wide_layout_is_safe_for_tiny_areas() {
        for (width, height) in [(0, 0), (1, 1), (1, 10), (10, 1), (2, 2), (88, 1), (88, 2), (30, 0)]
        {
            let area = Rect::new(0, 0, width, height);
            let layout = wide_layout(area);
            assert!(layout.sidebar.right() <= width);
            assert!(layout.tab_bar.right() <= width);
            assert!(layout.content.right() <= width);
            assert!(layout.content.bottom() <= height);
            assert!(layout.status_bar.bottom() <= height);
            assert!(layout.content.y >= layout.tab_bar.bottom());
            assert!(layout.content.bottom() <= layout.status_bar.y);
        }
        let one_row = wide_layout(Rect::new(0, 0, 100, 1));
        assert_eq!(one_row.tab_bar.height, 1);
        assert_eq!(one_row.status_bar.height, 0);
        assert_eq!(one_row.content.height, 0);
    }
}
