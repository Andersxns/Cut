//! Shortcuts that carry Cut Browser's app ID, so a pinned taskbar icon and
//! the running browser group together.

use std::path::Path;

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemAlloc, IPersistFile};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{IShellLinkW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, ShellLink};
use windows::core::{GUID, HSTRING, Interface, PWSTR};

/// System.AppUserModel.ID
const PKEY_APP_USER_MODEL_ID: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 5 };

pub fn create(lnk: &Path, target: &Path, work_dir: &Path, app_id: &str, description: &str) -> windows::core::Result<()> {
    unsafe {
        // Already initialised on this thread is fine too.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(target.as_os_str()))?;
        link.SetWorkingDirectory(&HSTRING::from(work_dir.as_os_str()))?;
        link.SetDescription(&HSTRING::from(description))?;
        link.SetIconLocation(&HSTRING::from(target.as_os_str()), 0)?;

        let store: IPropertyStore = link.cast()?;
        let wide: Vec<u16> = app_id.encode_utf16().chain(std::iter::once(0)).collect();
        let memory = CoTaskMemAlloc(wide.len() * 2) as *mut u16;
        std::ptr::copy_nonoverlapping(wide.as_ptr(), memory, wide.len());
        let mut value = PROPVARIANT::default();
        (*value.Anonymous.Anonymous).vt = VT_LPWSTR;
        (*value.Anonymous.Anonymous).Anonymous.pwszVal = PWSTR(memory);
        let result = store.SetValue(&PKEY_APP_USER_MODEL_ID, &value).and_then(|_| store.Commit());
        let _ = PropVariantClear(&mut value);
        result?;

        if let Some(parent) = lnk.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let file: IPersistFile = link.cast()?;
        file.Save(&HSTRING::from(lnk.as_os_str()), true)?;
    }
    Ok(())
}

pub fn notify_associations_changed() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}
