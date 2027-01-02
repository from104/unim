//! 한자 입력 모듈
//!
//! 한자 사전(`hanja.txt`) 로딩·검색과 사용자 즐겨찾기 저장을 담당한다.

pub mod bookmark;
pub mod dict;
mod format;
pub mod user_dict;

pub use bookmark::HanjaBookmarkStore;
pub use dict::{HanjaDictionary, HanjaEntry};
pub use user_dict::{EntryError, HanjaUserDict, HanjaUserEntry, HanjaUserIndex, LoadError};
