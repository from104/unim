//! `IClassFactory` 구현

#![allow(clippy::ref_as_ptr, clippy::inline_always, reason = "windows-rs #[implement] 매크로가 만든 코드에서 나는 경고라 항목에 달 수 없다")]
use windows::core::{implement, Interface, Ref, IUnknown, GUID, Result, BOOL};
use windows::Win32::Foundation::{E_INVALIDARG, CLASS_E_NOAGGREGATION};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};

use crate::text_service::UnimTextService;

#[implement(IClassFactory)]
pub struct UnimClassFactory;

impl UnimClassFactory {
    pub fn new() -> Self {
        Self
    }
}

impl IClassFactory_Impl for UnimClassFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Ref<'_, IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut core::ffi::c_void,
    ) -> Result<()> {
        unsafe {
            if ppvobject.is_null() {
                return Err(E_INVALIDARG.into());
            }
            *ppvobject = std::ptr::null_mut();

            if !punkouter.is_null() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }

            let service = UnimTextService::new();
            let unknown: IUnknown = service.into();
            let hr = unknown.query(&raw const *riid, ppvobject);
            hr.ok()
        }
    }

    fn LockServer(&self, flock: BOOL) -> Result<()> {
        if flock.as_bool() {
            crate::dll_add_ref();
        } else {
            crate::dll_release();
        }
        Ok(())
    }
}
