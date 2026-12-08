//! S0 の試作: Swift から素の C ABI で呼ぶ小さな Rust ライブラリ。
//! 版の文字列と、ファイルの読み出し（読み取り専用）だけを返す。
#![allow(unsafe_code)] // C ABI の境界。ポインタの扱いはこのファイルに閉じ込める

use std::ffi::{CStr, c_char};
use std::fs::File;
use std::io::Read;

/// 試作が表示する版（本体の tv-core の VERSION に相当）。
static VERSION: &[u8] = concat!("teraviewer S0 SwiftUI ", env!("CARGO_PKG_VERSION"), "\0").as_bytes();

/// 版の文字列（NUL 終端・静的領域。解放しない）。
#[unsafe(no_mangle)]
pub extern "C" fn tv_version() -> *const c_char {
    VERSION.as_ptr().cast()
}

/// 読み出したバイト列。`ptr` は `tv_bytes_free` で解放する。
#[repr(C)]
pub struct TvBytes {
    pub ptr: *mut u8,
    pub len: usize,
    /// 0 = 成功、それ以外は errno 相当（-1 は引数の誤り、-2 は上限超過）
    pub err: i32,
}

/// 読み出しの上限（巨大なファイルで止まらないように。S1 で本格的に決める）
const MAX_READ: u64 = 512 * 1024 * 1024;

/// `path`（UTF-8・NUL 終端）のファイルを読み取り専用で全部読む。
///
/// # Safety
/// `path` は有効な NUL 終端の文字列であること。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tv_read_file(path: *const c_char) -> TvBytes {
    let fail = |err| TvBytes { ptr: std::ptr::null_mut(), len: 0, err };
    if path.is_null() {
        return fail(-1);
    }
    // SAFETY: 呼び出し側が NUL 終端を保証する
    let Ok(p) = (unsafe { CStr::from_ptr(path) }).to_str() else {
        return fail(-1);
    };
    let mut f = match File::open(p) {
        Ok(f) => f,
        Err(e) => return fail(e.raw_os_error().unwrap_or(-3)),
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if len > MAX_READ {
        return fail(-2);
    }
    let mut buf = Vec::with_capacity(len as usize);
    if let Err(e) = f.by_ref().take(MAX_READ).read_to_end(&mut buf) {
        return fail(e.raw_os_error().unwrap_or(-3));
    }
    let mut boxed = buf.into_boxed_slice();
    let out = TvBytes { ptr: boxed.as_mut_ptr(), len: boxed.len(), err: 0 };
    std::mem::forget(boxed);
    out
}

/// `tv_read_file` が返したバイト列を解放する。
///
/// # Safety
/// `b` は `tv_read_file` が返したもので、まだ解放していないこと。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tv_bytes_free(b: TvBytes) {
    if !b.ptr.is_null() {
        // SAFETY: tv_read_file で Box<[u8]> から作ったポインタと長さ
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(b.ptr, b.len)) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_is_nul_terminated() {
        assert_eq!(VERSION.last(), Some(&0));
    }
    #[test]
    fn read_roundtrip() {
        let p = std::ffi::CString::new(file!()).unwrap();
        let b = unsafe { tv_read_file(p.as_ptr()) };
        assert_eq!(b.err, 0);
        assert!(b.len > 0);
        unsafe { tv_bytes_free(b) };
        let missing = std::ffi::CString::new("/nonexistent/x").unwrap();
        let b = unsafe { tv_read_file(missing.as_ptr()) };
        assert_ne!(b.err, 0);
    }
}
