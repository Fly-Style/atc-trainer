use atc_shared::{ids::AtcCallsign, session::AtcPosition};
use gpui::{point, px, size, Bounds, Pixels, Point, SharedString, Size};

pub(crate) const HEADER_HEIGHT: Pixels = px(28.0);
pub(crate) const ROW_HEIGHT: Pixels = px(28.0);
const CURSOR_GAP: Pixels = px(8.0);

/// Visual tone hint shared by instructor and student aircraft context menus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuTone {
    Normal,
    AccentGreen,
    AccentAmber,
    AccentOrange,
    AccentCyan,
    Muted,
}

/// Read-only context menu row parameterized by the menu's action enum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuRow<A> {
    pub label: SharedString,
    pub detail: Option<SharedString>,
    pub action: Option<A>,
    pub tone: MenuTone,
    pub indented: bool,
    pub section_break: bool,
}

impl<A> MenuRow<A> {
    #[must_use]
    pub fn item(label: impl Into<SharedString>, tone: MenuTone, action: Option<A>) -> Self {
        Self {
            label: label.into(),
            detail: None,
            action,
            tone,
            indented: false,
            section_break: false,
        }
    }

    #[must_use]
    pub fn with_detail(mut self, detail: Option<SharedString>) -> Self {
        self.detail = detail;
        self
    }

    #[must_use]
    pub const fn indented(mut self) -> Self {
        self.indented = true;
        self
    }

    #[must_use]
    pub const fn with_section_break(mut self, section_break: bool) -> Self {
        self.section_break = section_break;
        self
    }
}

/// Positions a floating popover near `cursor` inside `map`, flipping across `cursor` when there is
/// not enough room on the preferred side.
#[must_use]
pub(crate) fn popover_offset(
    cursor: Point<Pixels>,
    map: Bounds<Pixels>,
    menu: Size<Pixels>,
) -> Point<Pixels> {
    fn axis(cursor: Pixels, space: Pixels, extent: Pixels) -> Pixels {
        let last = (space - extent).max(px(0.0));
        let preferred = cursor + CURSOR_GAP;
        let flipped = cursor - CURSOR_GAP - extent;
        if preferred > last && flipped >= px(0.0) {
            flipped.min(last)
        } else {
            preferred.clamp(px(0.0), last)
        }
    }

    let cursor = cursor - map.origin;
    point(
        axis(cursor.x, map.size.width, menu.width),
        axis(cursor.y, map.size.height, menu.height),
    )
}

/// Computes clamped bounds for a context menu anchored at `cursor` inside `map`.
#[must_use]
pub(crate) fn menu_bounds(
    cursor: Point<Pixels>,
    map: Bounds<Pixels>,
    width: Pixels,
    row_count: usize,
    extra_height: Pixels,
) -> Bounds<Pixels> {
    let count = f32::from(u16::try_from(row_count).unwrap_or(u16::MAX));
    let dimensions = size(
        width.min(map.size.width),
        (HEADER_HEIGHT + ROW_HEIGHT * count + extra_height).min(map.size.height),
    );
    Bounds::new(popover_offset(cursor, map, dimensions), dimensions)
}

/// Looks up the display frequency for an emulated `[ATC]` neighbor callsign.
#[must_use]
pub(crate) fn neighbor_frequency(
    atc_positions: &[AtcPosition],
    callsign: &AtcCallsign,
) -> Option<SharedString> {
    atc_positions
        .iter()
        .find(|pos| {
            pos.callsign
                .as_str()
                .eq_ignore_ascii_case(callsign.as_str())
        })
        .map(|pos| SharedString::from(pos.frequency_mhz.clone()))
}

#[cfg(test)]
mod tests {
    use gpui::{point, px, size, Bounds};

    use super::popover_offset;

    #[test]
    fn popover_offset_flips_inside_map_bounds() {
        let map = Bounds::new(point(px(10.0), px(20.0)), size(px(400.0), px(300.0)));
        let menu = size(px(120.0), px(100.0));

        // Room to right and below -> offset by CURSOR_GAP.
        let top_left = popover_offset(point(px(50.0), px(60.0)), map, menu);
        assert_eq!(top_left, point(px(48.0), px(48.0)));

        // Near bottom-right corner -> flips left and above cursor.
        let bottom_right = popover_offset(point(px(390.0), px(300.0)), map, menu);
        assert!(bottom_right.x + menu.width <= map.size.width);
        assert!(bottom_right.y + menu.height <= map.size.height);
    }
}
