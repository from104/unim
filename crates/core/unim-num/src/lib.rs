//! 수 형 변환 도우미.
//!
//! `as` 로 부동소수↔정수를 바꾸는 곳마다 clippy pedantic 의 `cast_*` 경고가 난다. 부동소수를
//! 정수로 바꾸는 안전한 표준 변환(`TryFrom`)은 없으므로, 그런 변환을 여기 한곳에 모으고 뜻을
//! 밝힌다. 동작은 Rust `as` 와 같다.
//!
//! - 부동소수 → 정수: 소수부를 버리고(0 쪽으로), 범위를 넘으면 그 형의 최솟값·최댓값으로
//!   포화하며, NaN 은 0 이 된다. 반올림이 필요하면 부르기 전에 `.round()` 한다.
//! - 정수 → 부동소수: 가장 가까운 값으로 반올림한다. `f32` 는 2^24, `f64` 는 2^53 을 넘는
//!   정수에서 정밀도를 잃는다(UI 크기·개수·표본 수 같은 값에는 문제가 없다).
//! - `f64` → `f32`: 가장 가까운 `f32` 로 반올림하고, 범위를 넘으면 무한대가 된다.

macro_rules! conv {
    ($($name:ident: $from:ty => $to:ty;)*) => {$(
        #[doc = concat!("`", stringify!($from), "` → `", stringify!($to), "` (`as` 와 같은 뜻, 모듈 문서 참고).")]
        #[inline]
        #[must_use]
        // 이 함수가 바로 그 변환을 밝혀 두는 자리다. 함수마다 해당하는 경고만 나지만 매크로라 셋을 함께 연다.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss)]
        pub fn $name(v: $from) -> $to {
            v as $to
        }
    )*};
}

conv! {
    f32_to_i16: f32 => i16;
    f32_to_i32: f32 => i32;
    f32_to_u8: f32 => u8;
    f32_to_u16: f32 => u16;
    f32_to_u32: f32 => u32;
    f32_to_usize: f32 => usize;
    f64_to_i32: f64 => i32;
    f64_to_u32: f64 => u32;
    f64_to_u64: f64 => u64;
    f64_to_usize: f64 => usize;
    f64_to_f32: f64 => f32;
    i32_to_f32: i32 => f32;
    i64_to_f32: i64 => f32;
    u32_to_f32: u32 => f32;
    u64_to_f32: u64 => f32;
    u64_to_f64: u64 => f64;
    usize_to_f32: usize => f32;
    usize_to_f64: usize => f64;
}

/// 형 `T` 의 크기를 `u32` 로. Win32 구조체의 `cbSize`·`dwSize` 처럼 크기 필드를 채울 때 쓴다.
///
/// 구조체 크기는 수 KB 를 넘지 않아 `u32` 에 늘 들어간다.
#[inline]
#[must_use]
#[allow(clippy::cast_possible_truncation, reason = "구조체 크기는 u32 범위를 넘지 않는다")]
pub const fn size_u32<T>() -> u32 {
    size_of::<T>() as u32
}

/// 형 `T` 의 크기를 `i32` 로(`SendInput` 의 `cbsize`·`cbWndExtra` 처럼 부호 있는 크기 인자용).
#[inline]
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap, reason = "구조체 크기는 i32 범위를 넘지 않는다")]
pub const fn size_i32<T>() -> i32 {
    size_of::<T>() as i32
}

/// 낮은 16비트(Win32 `LOWORD`). 윗비트를 버리는 것이 뜻이다(`WPARAM` 의 가상 키 코드 등).
#[inline]
#[must_use]
#[allow(clippy::cast_possible_truncation, reason = "낮은 16비트만 쓰는 것이 LOWORD 의 뜻이다")]
pub const fn loword(v: usize) -> u16 {
    (v & 0xFFFF) as u16
}

/// 16~31비트(Win32 `HIWORD`).
#[inline]
#[must_use]
#[allow(clippy::cast_possible_truncation, reason = "16~31비트만 쓰는 것이 HIWORD 의 뜻이다")]
pub const fn hiword(v: usize) -> u16 {
    ((v >> 16) & 0xFFFF) as u16
}

/// 두 16비트 값을 `LPARAM` 하나로(Win32 `MAKELPARAM(lo, hi)`).
#[inline]
#[must_use]
#[allow(clippy::cast_possible_wrap, reason = "32비트 Windows 에서 hi 의 최상위 비트가 부호 비트가 되는 것이 MAKELPARAM 의 뜻이다")]
pub const fn make_lparam(lo: u16, hi: u16) -> isize {
    (((hi as u32) << 16) | lo as u32) as isize
}

/// 낮은 32비트를 부호 있는 값으로(`WM_GETOBJECT` 의 객체 id 처럼 윗비트가 정해지지 않은 `LPARAM`).
#[inline]
#[must_use]
#[allow(clippy::cast_possible_truncation, reason = "낮은 32비트만 쓰는 것이 뜻이다")]
pub const fn low_i32(v: isize) -> i32 {
    v as i32
}

/// `LPARAM` 의 x 좌표(Win32 `GET_X_LPARAM`): 낮은 16비트를 부호 있는 값으로 읽는다.
#[inline]
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_possible_wrap, reason = "낮은 16비트를 i16 으로 읽는 것이 GET_X_LPARAM 의 뜻이다")]
pub const fn get_x_lparam(v: isize) -> i32 {
    (v & 0xFFFF) as u16 as i16 as i32
}

/// `LPARAM` 의 y 좌표(Win32 `GET_Y_LPARAM`): 16~31비트를 부호 있는 값으로 읽는다.
#[inline]
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_possible_wrap, reason = "16~31비트를 i16 으로 읽는 것이 GET_Y_LPARAM 의 뜻이다")]
pub const fn get_y_lparam(v: isize) -> i32 {
    ((v >> 16) & 0xFFFF) as u16 as i16 as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win32_word_helpers_match_macros() {
        assert_eq!(size_u32::<u64>(), 8);
        assert_eq!(size_i32::<[u8; 40]>(), 40);
        assert_eq!(loword(0x1234_ABCD), 0xABCD);
        assert_eq!(hiword(0x1234_ABCD), 0x1234);
        // 부호 확장이 됐든 안 됐든 같은 객체 id(-25)로 읽어야 한다.
        assert_eq!(low_i32(-25), -25);
        #[cfg(target_pointer_width = "64")]
        assert_eq!(low_i32(0xFFFF_FFE7), -25);
        assert_eq!(make_lparam(10, 300), 0x012C_000A);
        // 음수 좌표(왼쪽 보조 모니터)는 부호가 살아야 한다.
        let lp = isize::from(-5_i16) << 16 | 0xFFEC; // y=-5, x=-20
        assert_eq!(get_x_lparam(lp), -20);
        assert_eq!(get_y_lparam(lp), -5);
        assert_eq!(get_x_lparam(0x0010_0020), 0x20);
        assert_eq!(get_y_lparam(0x0010_0020), 0x10);
    }

    #[test]
    fn float_to_int_saturates_and_nan_is_zero() {
        assert_eq!(f32_to_u8(300.0), 255);
        assert_eq!(f32_to_u8(-1.0), 0);
        assert_eq!(f64_to_i32(f64::NAN), 0);
        assert_eq!(f64_to_i32(1.0e12), i32::MAX);
        assert_eq!(f32_to_i32(-2.7), -2);
        assert_eq!(f64_to_u64(3.9), 3);
    }

    #[test]
    fn int_to_float_rounds_to_nearest() {
        assert_eq!(usize_to_f32(16_777_217), 16_777_216.0);
        assert_eq!(usize_to_f64(1_000), 1_000.0);
        assert_eq!(u32_to_f32(48_000), 48_000.0);
    }
}
