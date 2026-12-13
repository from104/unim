//! 음성 막대의 순수 로직 — GTK·D-Bus 와 떼어 놓아 단위 시험으로 덮는다.
//!
//! - 위치 기억: 상태 파일 `voice-bar.json` 읽기·쓰기(원자적), 모니터·화면 안 고정
//! - 끌기 판정: 임계값 8px 미만은 클릭
//! - 상태 → 모양(숨김·작은 막대·큰 막대)
//! - 톱니 창의 장치 목록 → 항목 변환, 창 놓을 자리

use std::io::Write as _;
use std::path::{Path, PathBuf};

use unim_gui_common::audio_devices::AudioSource;

use super::voice::Look;

/// 이 거리(px) 미만으로 움직이면 클릭, 이상이면 끌기 — 발로 마우스를 쓰는 손떨림 여유.
pub const DRAG_THRESHOLD: f64 = 8.0;
/// 톱니 창이 입력 없이 이만큼 지나면 닫힌다(초). 막대가 듣는 중이면 닫지 않는다.
pub const MENU_IDLE_CLOSE_SECS: u64 = 8;

/// 정수 사각형(논리 px).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
    /// 점에서 사각형까지의 제곱 거리(안이면 0).
    fn dist2(&self, px: i32, py: i32) -> i64 {
        let dx = (self.x - px).max(0).max(px - (self.x + self.w - 1)) as i64;
        let dy = (self.y - py).max(0).max(py - (self.y + self.h - 1)) as i64;
        dx * dx + dy * dy
    }
}

/// 모니터 한 대. 목록은 **주 모니터가 맨 앞**이어야 한다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorInfo {
    /// 연결 이름(예: `DP-1`). 알 수 없으면 None.
    pub name: Option<String>,
    pub rect: Rect,
}

/// 기억하는 자리 — 막대 **중심**의, 모니터 왼쪽 위 기준 좌표(논리 px).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedPos {
    pub x: i32,
    pub y: i32,
    pub monitor: Option<String>,
}

// ── 상태 파일 ────────────────────────────────────────────────────────

/// `$XDG_STATE_HOME/unim/voice-bar.json`, 없으면 `~/.local/state/unim/voice-bar.json`.
/// XDG 규약대로 절대 경로가 아닌 `XDG_STATE_HOME` 은 무시한다.
pub fn state_file_path(xdg_state_home: Option<&str>, home: Option<&Path>) -> Option<PathBuf> {
    let base = match xdg_state_home.filter(|s| Path::new(s).is_absolute()) {
        Some(s) => PathBuf::from(s),
        None => home?.join(".local").join("state"),
    };
    Some(base.join("unim").join("voice-bar.json"))
}

/// 실제 환경에서의 상태 파일 경로.
pub fn default_state_file() -> Option<PathBuf> {
    let xdg = std::env::var("XDG_STATE_HOME").ok();
    state_file_path(xdg.as_deref(), dirs::home_dir().as_deref())
}

/// `{"x":..,"y":..,"monitor":".."}` 해석. 손상(JSON 아님·좌표 없음·숫자 아님)이면 None.
pub fn parse_saved_pos(text: &str) -> Option<SavedPos> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let obj = v.as_object()?;
    let coord = |k: &str| -> Option<i32> {
        let n = obj.get(k)?;
        let f = n.as_f64()?;
        (f.is_finite() && f.abs() < 1.0e6).then_some(f.round() as i32)
    };
    let monitor = obj
        .get("monitor")
        .and_then(|m| m.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Some(SavedPos { x: coord("x")?, y: coord("y")?, monitor })
}

pub fn serialize_saved_pos(p: &SavedPos) -> String {
    let mut v = serde_json::json!({ "x": p.x, "y": p.y });
    if let Some(m) = &p.monitor {
        v["monitor"] = serde_json::Value::String(m.clone());
    }
    v.to_string()
}

/// 파일을 읽는다. 없거나 손상이면 None(= 기본 자리).
pub fn load_pos(path: &Path) -> Option<SavedPos> {
    parse_saved_pos(&std::fs::read_to_string(path).ok()?)
}

/// 임시 파일에 쓴 뒤 이름을 바꿔 원자적으로 저장한다(쓰다 끊겨도 옛 파일이 남는다).
pub fn save_pos(path: &Path, pos: &SavedPos) -> std::io::Result<()> {
    let dir = path.parent().ok_or_else(|| std::io::Error::other("상위 폴더 없음"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".voice-bar.json.tmp.{}", std::process::id()));
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(serialize_saved_pos(pos).as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

// ── 모니터·위치 ───────────────────────────────────────────────────────

/// 이름이 맞는 모니터, 없으면 맨 앞(주 모니터).
pub fn pick_monitor<'a>(mons: &'a [MonitorInfo], wanted: Option<&str>) -> Option<&'a MonitorInfo> {
    wanted
        .and_then(|w| mons.iter().find(|m| m.name.as_deref() == Some(w)))
        .or_else(|| mons.first())
}

/// 점이 놓인 모니터의 번호, 어디에도 없으면 가장 가까운 모니터.
pub fn monitor_index_at(mons: &[MonitorInfo], px: i32, py: i32) -> Option<usize> {
    mons.iter()
        .position(|m| m.rect.contains(px, py))
        .or_else(|| (0..mons.len()).min_by_key(|&i| mons[i].rect.dist2(px, py)))
}

/// 점이 놓인 모니터, 어디에도 없으면 가장 가까운 모니터.
pub fn monitor_at(mons: &[MonitorInfo], px: i32, py: i32) -> Option<&MonitorInfo> {
    monitor_index_at(mons, px, py).map(|i| &mons[i])
}

/// 창 왼쪽 위(`origin`)를 `area` 안으로 끌어들인다. 창이 영역보다 크면 왼쪽·위 가장자리를 맞춘다.
pub fn clamp_origin(origin: (i32, i32), size: (i32, i32), area: &Rect) -> (i32, i32) {
    let max_x = (area.x + area.w - size.0).max(area.x);
    let max_y = (area.y + area.h - size.1).max(area.y);
    (origin.0.clamp(area.x, max_x), origin.1.clamp(area.y, max_y))
}

/// 기본 자리 — 화면 아래 가운데. 모니터 기준 중심 좌표.
pub fn default_center_rel(mon: &Rect, bar_h: i32, bottom_margin: i32) -> (i32, i32) {
    (mon.w / 2, mon.h - bottom_margin - bar_h / 2)
}

/// 기억한 자리(없거나 모니터를 못 찾으면 기본)를 전체 데스크톱 좌표의 중심으로 바꾼다.
/// 저장 때와 모니터 구성이 달라져 이름이 사라진 경우엔 주 모니터 기준으로 읽는다.
pub fn global_center(
    saved: Option<&SavedPos>,
    mons: &[MonitorInfo],
    bar_h: i32,
    bottom_margin: i32,
) -> Option<(i32, i32)> {
    let mon = pick_monitor(mons, saved.and_then(|s| s.monitor.as_deref()))?;
    let (rx, ry) = match saved {
        Some(s) => (s.x, s.y),
        None => default_center_rel(&mon.rect, bar_h, bottom_margin),
    };
    Some((mon.rect.x + rx, mon.rect.y + ry))
}

/// 중심 `center`·크기 `size` 인 창의 왼쪽 위 — 놓인 모니터 안으로 당겨 고정한다.
pub fn place_origin(center: (i32, i32), size: (i32, i32), mons: &[MonitorInfo]) -> (i32, i32) {
    let origin = (center.0 - size.0 / 2, center.1 - size.1 / 2);
    match monitor_at(mons, center.0, center.1) {
        Some(m) => clamp_origin(origin, size, &m.rect),
        None => origin,
    }
}

/// 전체 좌표 중심을 저장 형식(모니터 기준)으로 바꾼다.
pub fn to_saved(center: (i32, i32), mons: &[MonitorInfo]) -> Option<SavedPos> {
    let m = monitor_at(mons, center.0, center.1)?;
    Some(SavedPos {
        x: center.0 - m.rect.x,
        y: center.1 - m.rect.y,
        monitor: m.name.clone(),
    })
}

/// 두 사각형이 겹치는가.
fn overlaps(a: &Rect, b: &Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

/// 톱니 창을 놓을 왼쪽 위 — 막대 위쪽에 막대와 가운데를 맞춰 붙이고, 막대를 가리게 되면 아래쪽 → 오른쪽 → 왼쪽 순으로
/// 비켜 놓는다(막대를 가리면 톱니 버튼을 다시 눌러 닫을 수 없다). 어디도 안 맞으면 위쪽을 모니터 안으로 고정한다.
pub fn menu_origin(bar: &Rect, menu: (i32, i32), mons: &[MonitorInfo], gap: i32) -> (i32, i32) {
    let cx = bar.x + bar.w / 2;
    let cy = bar.y + bar.h / 2;
    let candidates = [
        (cx - menu.0 / 2, bar.y - gap - menu.1),
        (cx - menu.0 / 2, bar.y + bar.h + gap),
        (bar.x + bar.w + gap, cy - menu.1 / 2),
        (bar.x - gap - menu.0, cy - menu.1 / 2),
    ];
    let Some(area) = monitor_at(mons, cx, cy).map(|m| m.rect) else {
        return candidates[0];
    };
    let placed: Vec<(i32, i32)> = candidates.iter().map(|&c| clamp_origin(c, menu, &area)).collect();
    placed
        .iter()
        .copied()
        .find(|&(x, y)| !overlaps(&Rect::new(x, y, menu.0, menu.1), bar))
        .unwrap_or(placed[0])
}

// ── 끌기 ─────────────────────────────────────────────────────────────

/// 눌렀다 뗄 때까지 클릭인지 끌기인지 판정한다.
#[derive(Debug, Default)]
pub struct DragTracker {
    dragging: bool,
}

impl DragTracker {
    pub fn new() -> Self {
        Self::default()
    }
    /// 누른 자리에서 (dx, dy) 만큼 움직였다. 임계값에 닿으면 그때부터 끌기이고, 한번 끌기가 되면 되돌아와도 끌기다.
    /// 끌기 중이면 true.
    pub fn update(&mut self, dx: f64, dy: f64) -> bool {
        if !self.dragging && dx.hypot(dy) >= DRAG_THRESHOLD {
            self.dragging = true;
        }
        self.dragging
    }
    pub fn is_dragging(&self) -> bool {
        self.dragging
    }
}

// ── 상태 → 모양 ───────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarMode {
    Hidden,
    Small,
    Big(Look),
}

/// 큰 막대로 보일 것이 있으면 큰 막대, 없으면(= idle) `bar_visible` 에 따라 작은 막대 또는 숨김.
pub fn mode_for(look: Option<Look>, bar_visible: bool) -> BarMode {
    match look {
        Some(l) => BarMode::Big(l),
        None if bar_visible => BarMode::Small,
        None => BarMode::Hidden,
    }
}

// ── 톱니 창 항목 ──────────────────────────────────────────────────────

/// 마이크 라디오 한 줄. `value` 가 빈 문자열이면 시스템 기본.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicChoice {
    pub value: String,
    pub label: String,
}

/// 마이크 목록 → 라디오 항목(맨 앞이 시스템 기본)과 지금 고른 줄의 번호.
/// 고른 장치가 지금 목록에 없으면(뽑혀 있음) 줄을 하나 더해 선택을 잃지 않는다.
pub fn mic_choices(
    sources: &[AudioSource],
    selected: &str,
    default_label: &str,
) -> (Vec<MicChoice>, usize) {
    let mut v = vec![MicChoice { value: String::new(), label: default_label.to_string() }];
    v.extend(
        sources
            .iter()
            .map(|s| MicChoice { value: s.name.clone(), label: s.description.clone() }),
    );
    let idx = match v.iter().position(|c| c.value == selected) {
        Some(i) => i,
        None => {
            v.push(MicChoice { value: selected.to_string(), label: selected.to_string() });
            v.len() - 1
        }
    };
    (v, idx)
}

/// 연산 장치 세 가지(값, 눌러도 되는가). GPU 없음이 **확인**된 때만 gpu 를 잠근다.
pub fn backend_choices(gpu_blocked: bool) -> [(&'static str, bool); 3] {
    [("auto", true), ("gpu", !gpu_blocked), ("cpu", true)]
}

/// 소리 크기(0~1) → 막대 값. 범위 밖·NaN 을 걸러 낸다.
pub fn level_value(level: f64) -> f64 {
    if level.is_finite() {
        level.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// 설정 문자열 불리언(`true`/`false`).
pub fn parse_bool(s: &str, default: bool) -> bool {
    match s.trim() {
        "true" => true,
        "false" => false,
        _ => default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(name: &str, x: i32, y: i32, w: i32, h: i32) -> MonitorInfo {
        MonitorInfo { name: Some(name.into()), rect: Rect::new(x, y, w, h) }
    }

    #[test]
    fn state_path_prefers_absolute_xdg() {
        let home = PathBuf::from("/home/u");
        assert_eq!(
            state_file_path(Some("/x/state"), Some(&home)),
            Some(PathBuf::from("/x/state/unim/voice-bar.json"))
        );
        // 상대 경로·빈 값은 규약상 무시
        for bad in [Some("rel/state"), Some(""), None] {
            assert_eq!(
                state_file_path(bad, Some(&home)),
                Some(PathBuf::from("/home/u/.local/state/unim/voice-bar.json"))
            );
        }
        assert_eq!(state_file_path(None, None), None);
    }

    #[test]
    fn parse_tolerates_corruption() {
        let p = parse_saved_pos(r#"{"x": 100, "y": 200, "monitor": "DP-1"}"#).unwrap();
        assert_eq!(p, SavedPos { x: 100, y: 200, monitor: Some("DP-1".into()) });
        // 모니터 없음·빈 이름은 None
        assert_eq!(parse_saved_pos(r#"{"x":1,"y":2}"#).unwrap().monitor, None);
        assert_eq!(parse_saved_pos(r#"{"x":1,"y":2,"monitor":""}"#).unwrap().monitor, None);
        // 소수는 반올림
        assert_eq!(parse_saved_pos(r#"{"x":1.6,"y":2.4}"#).unwrap().x, 2);
        for bad in ["", "{", "[]", "null", r#"{"x":1}"#, r#"{"x":"a","y":2}"#, r#"{"x":1e30,"y":2}"#] {
            assert_eq!(parse_saved_pos(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn save_then_load_roundtrip_is_atomic() {
        let dir = std::env::temp_dir().join(format!("unim-voicebar-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("unim").join("voice-bar.json");
        assert_eq!(load_pos(&path), None); // 없음
        let p = SavedPos { x: 640, y: 420, monitor: Some("HDMI-A-1".into()) };
        save_pos(&path, &p).unwrap();
        assert_eq!(load_pos(&path), Some(p.clone()));
        // 덮어쓰기 + 임시 파일이 남지 않음
        let p2 = SavedPos { x: -5, y: 7, monitor: None };
        save_pos(&path, &p2).unwrap();
        assert_eq!(load_pos(&path), Some(p2));
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["voice-bar.json".to_string()]);
        // 손상 파일은 None
        std::fs::write(&path, "{깨짐").unwrap();
        assert_eq!(load_pos(&path), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clamp_keeps_window_inside() {
        let area = Rect::new(0, 0, 1920, 1080);
        assert_eq!(clamp_origin((-50, -20), (116, 64), &area), (0, 0));
        assert_eq!(clamp_origin((1900, 1070), (116, 64), &area), (1920 - 116, 1080 - 64));
        assert_eq!(clamp_origin((500, 500), (116, 64), &area), (500, 500));
        // 영역보다 큰 창은 왼쪽 위에 맞춘다
        assert_eq!(clamp_origin((300, 300), (2000, 1200), &area), (0, 0));
        // 두 번째 모니터(음수 좌표 포함)
        let left = Rect::new(-1280, 0, 1280, 1024);
        assert_eq!(clamp_origin((-1400, 2000), (100, 50), &left), (-1280, 1024 - 50));
    }

    #[test]
    fn default_is_bottom_center() {
        let m = Rect::new(0, 0, 1920, 1080);
        assert_eq!(default_center_rel(&m, 64, 72), (960, 1080 - 72 - 32));
        let mons = vec![mon("DP-1", 0, 0, 1920, 1080)];
        assert_eq!(global_center(None, &mons, 64, 72), Some((960, 976)));
        assert_eq!(global_center(None, &[], 64, 72), None);
    }

    #[test]
    fn monitor_change_pulls_back_inside() {
        // 저장 때는 오른쪽 4K 모니터 맨 끝이었는데 지금은 1080p 하나만 있다.
        let saved = SavedPos { x: 3800, y: 2100, monitor: Some("DP-2".into()) };
        let mons = vec![mon("DP-1", 0, 0, 1920, 1080)];
        let c = global_center(Some(&saved), &mons, 64, 72).unwrap(); // 이름 없음 → 주 모니터 기준
        let o = place_origin(c, (116, 64), &mons);
        assert!(Rect::new(0, 0, 1920, 1080).contains(o.0, o.1));
        assert_eq!(o, (1920 - 116, 1080 - 64));
        // 이름이 맞는 모니터가 있으면 그 모니터 기준
        let two = vec![mon("DP-1", 0, 0, 1920, 1080), mon("DP-2", 1920, 0, 3840, 2160)];
        let c = global_center(Some(&saved), &two, 64, 72).unwrap();
        assert_eq!(c, (1920 + 3800, 2100));
        // 4K 모니터 오른쪽 끝에 걸치면 그 모니터 안으로만 당긴다
        assert_eq!(place_origin(c, (116, 64), &two), (1920 + 3840 - 116, 2100 - 32));
        let mid = SavedPos { x: 1000, y: 1000, monitor: Some("DP-2".into()) };
        let c = global_center(Some(&mid), &two, 64, 72).unwrap();
        assert_eq!(place_origin(c, (116, 64), &two), (2920 - 58, 1000 - 32));
    }

    #[test]
    fn center_survives_mode_change_and_saves_relative() {
        let two = vec![mon("L", -1280, 0, 1280, 1024), mon("R", 0, 0, 1920, 1080)];
        let s = to_saved((-100, 500), &two).unwrap();
        assert_eq!(s, SavedPos { x: 1180, y: 500, monitor: Some("L".into()) });
        assert_eq!(global_center(Some(&s), &two, 64, 72), Some((-100, 500)));
        // 어느 모니터에도 안 걸친 점은 가장 가까운 모니터에 붙는다
        assert_eq!(monitor_at(&two, 5000, 5).unwrap().name.as_deref(), Some("R"));
        assert_eq!(monitor_at(&two, -5000, 5).unwrap().name.as_deref(), Some("L"));
        assert_eq!(to_saved((0, 0), &[]), None);
    }

    #[test]
    fn menu_goes_above_then_below_then_clamped() {
        let mons = vec![mon("DP-1", 0, 0, 1920, 1080)];
        let bar = Rect::new(900, 980, 116, 64);
        let (x, y) = menu_origin(&bar, (320, 400), &mons, 8);
        assert_eq!((x, y), (958 - 160, 980 - 8 - 400));
        // 위쪽 자리가 없으면 아래로
        let top = Rect::new(900, 10, 116, 64);
        assert_eq!(menu_origin(&top, (320, 400), &mons, 8).1, 10 + 64 + 8);
        // 가장자리에 붙으면 옆으로 밀려 들어온다
        let corner = Rect::new(0, 980, 116, 64);
        assert_eq!(menu_origin(&corner, (320, 400), &mons, 8), (0, 980 - 8 - 400));
        // 위·아래 다 모자라면(키 큰 창, 낮은 화면) 막대를 가리지 않게 옆으로 — 가리면 톱니 버튼으로 못 닫는다
        let small = vec![mon("S", 0, 0, 1280, 800)];
        let bar = Rect::new(680, 564, 120, 64);
        let o = menu_origin(&bar, (340, 636), &small, 8);
        assert_eq!(o, (808, 800 - 636));
        assert!(!overlaps(&Rect::new(o.0, o.1, 340, 636), &bar));
        // 오른쪽 끝에 붙은 막대는 왼쪽으로
        let bar = Rect::new(1160, 564, 120, 64);
        let o = menu_origin(&bar, (340, 636), &small, 8);
        assert_eq!(o, (1160 - 8 - 340, 800 - 636));
        // 어디도 안 맞는 작은 화면에서는 위쪽을 고정(겹침 불가피)
        let tiny = vec![mon("T", 0, 0, 400, 300)];
        assert_eq!(menu_origin(&Rect::new(100, 200, 120, 64), (340, 636), &tiny, 8), (0, 0));
    }

    #[test]
    fn drag_threshold_is_eight_pixels() {
        let mut d = DragTracker::new();
        assert!(!d.update(7.0, 0.0));
        assert!(!d.update(5.0, 5.0)); // hypot 7.07
        assert!(!d.is_dragging());
        assert!(d.update(8.0, 0.0));
        // 한번 끌기가 되면 제자리로 돌아와도 끌기 — 놓을 때 클릭으로 오인하지 않게
        assert!(d.update(0.0, 0.0));
        let mut d = DragTracker::new();
        assert!(d.update(0.0, -8.0));
        let mut d = DragTracker::new();
        assert!(d.update(6.0, 6.0)); // 8.48
    }

    #[test]
    fn mode_follows_look_and_visibility() {
        assert_eq!(mode_for(None, true), BarMode::Small);
        assert_eq!(mode_for(None, false), BarMode::Hidden);
        assert_eq!(mode_for(Some(Look::Listening), true), BarMode::Big(Look::Listening));
        // 작은 막대를 꺼 놔도 듣는 동안의 큰 막대는 뜬다
        assert_eq!(mode_for(Some(Look::Done), false), BarMode::Big(Look::Done));
    }

    #[test]
    fn mic_items_default_first_and_keep_missing_selection() {
        let src = vec![
            AudioSource { name: "usb".into(), description: "USB Mic".into() },
            AudioSource { name: "pci".into(), description: "Built-in".into() },
        ];
        let (v, i) = mic_choices(&src, "", "시스템 기본");
        assert_eq!(v.len(), 3);
        assert_eq!((v[0].value.as_str(), v[0].label.as_str()), ("", "시스템 기본"));
        assert_eq!(i, 0);
        let (_, i) = mic_choices(&src, "pci", "시스템 기본");
        assert_eq!(i, 2);
        // 뽑힌 장치가 설정에 남아 있어도 선택이 사라지지 않는다
        let (v, i) = mic_choices(&src, "gone", "시스템 기본");
        assert_eq!(v.len(), 4);
        assert_eq!(v[i].value, "gone");
        let (v, i) = mic_choices(&[], "", "시스템 기본");
        assert_eq!((v.len(), i), (1, 0));
    }

    #[test]
    fn backend_lock_only_when_gpu_known_absent() {
        assert_eq!(backend_choices(false), [("auto", true), ("gpu", true), ("cpu", true)]);
        assert_eq!(backend_choices(true), [("auto", true), ("gpu", false), ("cpu", true)]);
    }

    #[test]
    fn level_and_bool_helpers() {
        assert_eq!(level_value(2.0), 1.0);
        assert_eq!(level_value(-1.0), 0.0);
        assert_eq!(level_value(f64::NAN), 0.0);
        assert!(parse_bool("true", false));
        assert!(!parse_bool("false", true));
        assert!(parse_bool("엉뚱", true));
    }
}
