//! Minimal C ABI for loading `fancy_deepfilter` dynamically as an on-demand plugin.

#![allow(unsafe_code, reason = "C FFI boundary for dynamic plugin loading")]

use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::slice;

use crate::{DeepFilterConfig, DeepFilterDenoiser};

/// ABI version checked by the host before calling any other symbol.
pub const FANCY_DF_ABI_VERSION: u32 = 1;

/// Return the plugin C ABI version.
#[no_mangle]
pub extern "C" fn fancy_df_abi_version() -> u32 {
    FANCY_DF_ABI_VERSION
}

/// Create a new denoiser instance. Returns null on failure.
#[no_mangle]
pub extern "C" fn fancy_df_create(
    attenuation: f32,
    attenuation_limit_db: f32,
    post_filter_beta: f32,
    min_db_thresh: f32,
) -> *mut c_void {
    let cfg = DeepFilterConfig {
        attenuation,
        attenuation_limit_db,
        post_filter_beta,
        min_db_thresh,
    };
    match catch_unwind(|| DeepFilterDenoiser::new(cfg)) {
        Ok(Ok(denoiser)) => Box::into_raw(Box::new(denoiser)).cast::<c_void>(),
        _ => std::ptr::null_mut(),
    }
}

/// Return the model hop size (samples), or 480 if `handle` is null.
#[no_mangle]
pub unsafe extern "C" fn fancy_df_hop_size(handle: *const c_void) -> usize {
    if handle.is_null() {
        return 480;
    }
    let denoiser = &*handle.cast::<DeepFilterDenoiser>();
    denoiser.hop_size()
}

/// Update wet/dry attenuation in `[0.0, 1.0]`.
#[no_mangle]
pub unsafe extern "C" fn fancy_df_set_attenuation(handle: *mut c_void, attenuation: f32) {
    if handle.is_null() {
        return;
    }
    let denoiser = &mut *handle.cast::<DeepFilterDenoiser>();
    denoiser.set_attenuation(attenuation);
}

/// Process `len` mono 48 kHz f32 samples in place.
#[no_mangle]
pub unsafe extern "C" fn fancy_df_process(handle: *mut c_void, ptr: *mut f32, len: usize) {
    if handle.is_null() || ptr.is_null() || len == 0 {
        return;
    }
    let denoiser = &mut *handle.cast::<DeepFilterDenoiser>();
    let samples = slice::from_raw_parts_mut(ptr, len);
    let _ = catch_unwind(AssertUnwindSafe(|| denoiser.process(samples)));
}

/// Reset internal ring/STFT state.
#[no_mangle]
pub unsafe extern "C" fn fancy_df_reset(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    let denoiser = &mut *handle.cast::<DeepFilterDenoiser>();
    denoiser.reset();
}

/// Destroy a denoiser instance created by [`fancy_df_create`].
#[no_mangle]
pub unsafe extern "C" fn fancy_df_destroy(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    drop(Box::from_raw(handle.cast::<DeepFilterDenoiser>()));
}
