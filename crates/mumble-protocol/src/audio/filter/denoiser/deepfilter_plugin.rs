//! Dynamic `DeepFilterNet3` plugin backend loaded on demand via `libloading`.
//!
//! Keeps `tract-onnx` and the neural network weights out of the main binary so
//! routine UI/app updates stay small and never re-download the denoiser unless
//! the plugin itself is missing or updated.

#![allow(unsafe_code, reason = "dynamic library loading via libloading and C FFI calls")]

use std::ffi::c_void;
use std::path::Path;
use std::sync::{Arc, OnceLock, RwLock};

use libloading::Library;

use super::params::{algorithm_param_specs, read_param, DenoiserParams};
use super::{DenoiserBackend, NoiseSuppressionAlgorithm};

const EXPECTED_ABI_VERSION: u32 = 1;

type AbiVersionFn = unsafe extern "C" fn() -> u32;
type CreateFn = unsafe extern "C" fn(f32, f32, f32, f32) -> *mut c_void;
type SetAttenFn = unsafe extern "C" fn(*mut c_void, f32);
type ProcessFn = unsafe extern "C" fn(*mut c_void, *mut f32, usize);
type ResetFn = unsafe extern "C" fn(*mut c_void);
type DestroyFn = unsafe extern "C" fn(*mut c_void);

struct DeepFilterSymbols {
    _lib: Library,
    create: CreateFn,
    set_attenuation: SetAttenFn,
    process: ProcessFn,
    reset: ResetFn,
    destroy: DestroyFn,
}

// SAFETY: Loaded symbol function pointers remain valid for the lifetime of `_lib`
// and all exported C entry points are re-entrant / operate on independent handles.
unsafe impl Send for DeepFilterSymbols {}
unsafe impl Sync for DeepFilterSymbols {}

fn plugin_slot() -> &'static RwLock<Option<Arc<DeepFilterSymbols>>> {
    static SLOT: OnceLock<RwLock<Option<Arc<DeepFilterSymbols>>>> = OnceLock::new();
    SLOT.get_or_init(|| RwLock::new(None))
}

/// Load and register the `DeepFilterNet3` dynamic library from `path`.
///
/// # Errors
///
/// Returns a human-readable error if the library cannot be opened, its ABI
/// version does not match, or any required symbol is missing.
pub fn register_deepfilter_plugin_path(path: &Path) -> Result<(), String> {
    let lib = unsafe { Library::new(path) }
        .map_err(|e| format!("failed to load DeepFilterNet plugin {}: {e}", path.display()))?;

    let abi_version = unsafe {
        let f = lib
            .get::<AbiVersionFn>(b"fancy_df_abi_version\0")
            .map_err(|e| format!("missing fancy_df_abi_version: {e}"))?;
        f()
    };
    if abi_version != EXPECTED_ABI_VERSION {
        return Err(format!(
            "incompatible DeepFilterNet plugin ABI version {abi_version} (expected {EXPECTED_ABI_VERSION})"
        ));
    }

    let create = *unsafe {
        lib.get::<CreateFn>(b"fancy_df_create\0")
            .map_err(|e| format!("missing fancy_df_create: {e}"))?
    };
    let set_attenuation = *unsafe {
        lib.get::<SetAttenFn>(b"fancy_df_set_attenuation\0")
            .map_err(|e| format!("missing fancy_df_set_attenuation: {e}"))?
    };
    let process = *unsafe {
        lib.get::<ProcessFn>(b"fancy_df_process\0")
            .map_err(|e| format!("missing fancy_df_process: {e}"))?
    };
    let reset = *unsafe {
        lib.get::<ResetFn>(b"fancy_df_reset\0")
            .map_err(|e| format!("missing fancy_df_reset: {e}"))?
    };
    let destroy = *unsafe {
        lib.get::<DestroyFn>(b"fancy_df_destroy\0")
            .map_err(|e| format!("missing fancy_df_destroy: {e}"))?
    };

    let syms = Arc::new(DeepFilterSymbols {
        _lib: lib,
        create,
        set_attenuation,
        process,
        reset,
        destroy,
    });

    if let Ok(mut guard) = plugin_slot().write() {
        *guard = Some(syms);
    }
    Ok(())
}

/// Returns `true` if the `DeepFilterNet3` dynamic plugin is currently loaded.
#[must_use]
pub fn is_deepfilter_plugin_loaded() -> bool {
    plugin_slot().read().is_ok_and(|g| g.is_some())
}

pub(super) struct DeepFilterPluginBackend {
    syms: Arc<DeepFilterSymbols>,
    handle: *mut c_void,
}

// SAFETY: `handle` is exclusively owned by this `DeepFilterPluginBackend` and
// is moved once to the dedicated audio capture thread, never aliased.
unsafe impl Send for DeepFilterPluginBackend {}

impl Drop for DeepFilterPluginBackend {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { (self.syms.destroy)(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}

impl DeepFilterPluginBackend {
    pub(super) fn try_new(params: &DenoiserParams) -> Option<Self> {
        let syms = plugin_slot().read().ok()?.as_ref().cloned()?;
        let specs = algorithm_param_specs(NoiseSuppressionAlgorithm::DeepFilterNet);
        let lookup = |id: &str, fallback: f32| {
            specs
                .iter()
                .find(|s| s.id == id)
                .map_or(fallback, |s| read_param(params, s))
        };
        let handle = unsafe {
            (syms.create)(
                1.0,
                lookup("atten_lim_db", 24.0),
                lookup("post_filter_beta", 0.0),
                lookup("min_db_thresh", -10.0),
            )
        };
        if handle.is_null() {
            tracing::error!("DeepFilterNet plugin fancy_df_create returned null");
            return None;
        }
        Some(Self { syms, handle })
    }
}

impl DenoiserBackend for DeepFilterPluginBackend {
    fn process(&mut self, samples: &mut [f32], attenuation: f32) {
        if !self.handle.is_null() && !samples.is_empty() {
            unsafe {
                (self.syms.set_attenuation)(self.handle, attenuation);
                (self.syms.process)(self.handle, samples.as_mut_ptr(), samples.len());
            }
        }
    }

    fn reset(&mut self) {
        if !self.handle.is_null() {
            unsafe { (self.syms.reset)(self.handle) };
        }
    }
}
