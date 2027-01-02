//! 창: 포커스를 받지 않고 늘 위에 있으며, 정해진 자리에 놓인다.

#[cfg(windows)]
mod win32;
#[cfg(target_os = "linux")]
mod x11;

#[cfg(windows)]
pub use win32::*;
#[cfg(target_os = "linux")]
pub use x11::*;

use crate::settings::Dock;

/// 물리 픽셀 사각형.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    #[must_use]
    pub fn contains(self, (x, y): (i32, i32)) -> bool {
        (self.x..self.x + self.w).contains(&x) && (self.y..self.y + self.h).contains(&y)
    }
}

/// 가장자리와의 간격.
const MARGIN: i32 = 8;

/// 정해진 자리의 왼쪽 위 좌표.
#[must_use]
pub fn dock_position(area: Rect, size: (i32, i32), dock: Dock) -> (i32, i32) {
    let (w, h) = size;
    let bottom = area.y + area.h - h - MARGIN;
    let center = area.x + (area.w - w) / 2;
    match dock {
        Dock::Bottom => (center, bottom),
        Dock::Top => (center, area.y + MARGIN),
        Dock::BottomLeft => (area.x + MARGIN, bottom),
        Dock::BottomRight => (area.x + area.w - w - MARGIN, bottom),
    }
}

/// 끌어 옮긴 자리를 화면 안으로 되돌린다 — 화면 구성이 바뀌어도 도구 단추를 잃지 않는다.
#[must_use]
pub fn keep_inside(area: Rect, size: (i32, i32), pos: (i32, i32)) -> (i32, i32) {
    let fit = |p: i32, start: i32, len: i32, size: i32| p.min(start + len - size).max(start);
    (fit(pos.0, area.x, area.w, size.0), fit(pos.1, area.y, area.h, size.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_stay_on_screen() {
        let area = Rect { x: 100, y: 0, w: 1000, h: 600 };
        assert_eq!(dock_position(area, (400, 200), Dock::Bottom), (400, 392));
        assert_eq!(dock_position(area, (400, 200), Dock::BottomRight), (692, 392));
        assert_eq!(keep_inside(area, (400, 200), (5000, -50)), (700, 0));
        assert_eq!(keep_inside(area, (2000, 200), (5000, 0)), (100, 0), "화면보다 크면 왼쪽 위를 지킨다");
    }
}
