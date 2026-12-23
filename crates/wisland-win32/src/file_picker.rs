//! Native file and folder selection. Keep the COM apartment alive until all
//! returned shell items and the dialog have been released.
use windows::Win32::{
    Foundation::{HWND, RPC_E_CHANGED_MODE},
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    },
    UI::Shell::{
        FILEOPENDIALOGOPTIONS, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
        FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem,
        SIGDN_FILESYSPATH,
    },
};
use windows::core::PCWSTR;

pub fn pick_open_file(owner: isize, title: &str) -> Option<String> {
    pick(owner, title, FOS_FILEMUSTEXIST)?.pop()
}

pub fn pick_folder(owner: isize, title: &str) -> Option<String> {
    pick(owner, title, FOS_PICKFOLDERS | FOS_PATHMUSTEXIST)?.pop()
}

pub fn pick_open_files(owner: isize, title: &str) -> Vec<String> {
    pick(owner, title, FOS_FILEMUSTEXIST | FOS_ALLOWMULTISELECT).unwrap_or_default()
}

fn item_path(item: &IShellItem) -> Option<String> {
    unsafe {
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        path
    }
}

fn pick(owner: isize, title: &str, options: FILEOPENDIALOGOPTIONS) -> Option<Vec<String>> {
    struct Apartment(bool);
    impl Drop for Apartment {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if init.is_err() && init != RPC_E_CHANGED_MODE {
            return None;
        }
        let _apartment = Apartment(init.is_ok());
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let wide_title: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let _ = dialog.SetTitle(PCWSTR(wide_title.as_ptr()));
        let opts = dialog.GetOptions().unwrap_or_default();
        dialog
            .SetOptions(opts | options | FOS_FORCEFILESYSTEM)
            .ok()?;
        dialog.Show(HWND(owner as *mut _)).ok()?;
        if !options.contains(FOS_ALLOWMULTISELECT) {
            return Some(vec![item_path(&dialog.GetResult().ok()?)?]);
        }
        let items = dialog.GetResults().ok()?;
        let count = items.GetCount().ok()?;
        Some(
            (0..count)
                .filter_map(|i| item_path(&items.GetItemAt(i).ok()?))
                .collect(),
        )
    }
}
