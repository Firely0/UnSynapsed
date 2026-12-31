//! Windows shell dialogs. The launcher must see the shortcut itself so its
//! arguments, target type and location can be checked before user approval.
use super::{Kind, PathBuf, Selection};
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize,
        },
        UI::Shell::{
            Common::COMDLG_FILTERSPEC, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR,
            FOS_NODEREFERENCELINKS, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog,
            IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
        },
    },
    core::{HSTRING, PCWSTR},
};

pub(super) fn owner() -> usize {
    // SAFETY: query the UI thread's own active HWND, never another program.
    unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow() as usize }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: created only after CoInitializeEx succeeded on this thread.
        unsafe { CoUninitialize() }
    }
}

pub(super) fn pick(mode: Kind, start: Option<PathBuf>, owner: usize) -> Selection {
    // SAFETY: initialize STA on the dedicated worker, drop every COM object
    // before the apartment, and keep filter strings alive through Show().
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _apartment = Apartment;
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let mut options =
            dialog.GetOptions()? | FOS_NOCHANGEDIR | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
        if mode.is_folder() {
            options |= FOS_PICKFOLDERS;
        } else {
            options |= FOS_FILEMUSTEXIST;
            if mode == Kind::Launch {
                options |= FOS_NODEREFERENCELINKS;
            }
        }
        dialog.SetOptions(options)?;
        let title = HSTRING::from(mode.title());
        dialog.SetTitle(&title)?;
        let pattern = HSTRING::from(format!("*.{}", mode.extensions().join(";*.")));
        if !mode.extensions().is_empty() {
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                pszName: PCWSTR(title.as_ptr()),
                pszSpec: PCWSTR(pattern.as_ptr()),
            }])?;
        }
        if let Some(start) = start {
            let folder = HSTRING::from(start.as_os_str());
            // Missing starting folders should not prevent browsing other drives.
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&folder, None) {
                let _ = dialog.SetFolder(&item);
            }
        }
        let owner = (owner != 0).then_some(HWND(owner as _));
        if let Err(e) = dialog.Show(owner) {
            if e.code() == ERROR_CANCELLED.to_hresult() {
                return Ok(None);
            }
            return Err(e.into());
        }
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let selected = path.to_string();
        CoTaskMemFree(Some(path.0.cast()));
        Ok(Some(PathBuf::from(selected?)))
    }
}
