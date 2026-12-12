//! 회전 삼각형 spinner — DESIGN.md §7.2 `tri-flip`.
//!
//! 14×14 영역의 SVG polygon `3,2 12,7 3,12` 를 X축 회전(rotateX) 시키는 효과.
//! cairo 의 `scale(1, cos(θ))` 로 평면 흉내. glib::timeout 으로 16ms 마다 갱신.

use std::cell::Cell;
use std::f64::consts::PI;
use std::rc::Rc;
use std::time::Instant;

use gtk4::prelude::*;
use gtk4::{self as gtk, glib};

const SIZE: i32 = 14;
const PERIOD_MS: u64 = 1100;

pub struct TriangleSpinner {
    area: gtk::DrawingArea,
    running: Rc<Cell<bool>>,
    start: Rc<Cell<Instant>>,
    timeout_armed: Rc<Cell<bool>>,
}

impl TriangleSpinner {
    pub fn new() -> Rc<Self> {
        let area = gtk::DrawingArea::new();
        area.set_content_width(SIZE);
        area.set_content_height(SIZE);
        area.set_halign(gtk::Align::Center);
        area.set_valign(gtk::Align::Center);

        let running: Rc<Cell<bool>> = Rc::new(Cell::new(false));
        let start: Rc<Cell<Instant>> = Rc::new(Cell::new(Instant::now()));

        let timeout_armed: Rc<Cell<bool>> = Rc::new(Cell::new(false));

        let running_c = running.clone();
        let start_c = start.clone();
        area.set_draw_func(move |_area, cr, w, h| {
            let cx = w as f64 / 2.0;
            let cy = h as f64 / 2.0;

            let scale_y = if running_c.get() {
                let elapsed = start_c.get().elapsed().as_millis() as f64;
                let t = (elapsed % PERIOD_MS as f64) / PERIOD_MS as f64;
                (t * 2.0 * PI).cos()
            } else {
                1.0
            };
            let sy = scale_y.abs().max(0.05) * if scale_y >= 0.0 { 1.0 } else { -1.0 };

            cr.translate(cx, cy);
            cr.scale(1.0, sy);
            cr.translate(-7.0, -7.0);

            cr.move_to(3.0, 2.0);
            cr.line_to(12.0, 7.0);
            cr.line_to(3.0, 12.0);
            cr.close_path();

            // accent #1c66c9
            cr.set_source_rgba(0.11, 0.4, 0.79, 1.0);
            let _ = cr.fill();
        });

        // 타이머는 unmap 때 멈춘다 — 다시 map 되면 실행 중일 때 재가동한다
        // (탭 전환·창 최소화 뒤 삼각형이 멈춰 있지 않도록).
        let running_m = running.clone();
        let armed_m = timeout_armed.clone();
        area.connect_map(move |a| {
            if running_m.get() {
                arm_timer(a, &running_m, &armed_m);
            }
        });

        Rc::new(Self {
            area,
            running,
            start,
            timeout_armed,
        })
    }

    pub fn root(&self) -> &gtk::DrawingArea {
        &self.area
    }

    pub fn start(self: &Rc<Self>) {
        self.running.set(true);
        self.start.set(Instant::now());
        arm_timer(&self.area, &self.running, &self.timeout_armed);
    }

    pub fn stop(&self) {
        self.running.set(false);
        self.area.queue_draw();
    }
}

/// 16ms 갱신 타이머를 (이미 돌고 있지 않을 때만) 건다.
/// 위젯은 약한 참조로만 잡아 위젯이 사라지면 타이머가 스스로 끝난다.
fn arm_timer(area: &gtk::DrawingArea, running: &Rc<Cell<bool>>, armed: &Rc<Cell<bool>>) {
    if armed.get() {
        return;
    }
    armed.set(true);
    let area = area.downgrade();
    let running = running.clone();
    let armed = armed.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
        let Some(area) = area.upgrade() else {
            armed.set(false);
            return glib::ControlFlow::Break;
        };
        if running.get() && area.is_mapped() {
            area.queue_draw();
            glib::ControlFlow::Continue
        } else {
            armed.set(false);
            glib::ControlFlow::Break
        }
    });
}
