//! 편집 상태. GUI 와 무관한 버퍼(`EditorState`)만 둔다.

pub mod changes;
pub mod editor_state;

pub use editor_state::{ComboKind, EditorState};
