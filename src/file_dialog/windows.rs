use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};

use anyhow::Result;
use easy_imgui_window::winit::{
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::Window,
};
use tr::tr;
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
        },
        UI::{
            Shell::{
                Common::COMDLG_FILTERSPEC, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR,
                FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, FileOpenDialog, FileSaveDialog,
                IFileDialog, IFileDialogCustomize, IShellItem, SHCreateItemFromParsingName,
                SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::{
                IDYES, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONWARNING, MB_OK, MB_YESNO, MessageBoxW,
            },
        },
    },
    core::{HSTRING, Interface, PCWSTR},
};

use crate::{ConfirmableAction, FileAction, FileOperation, filters};

use super::Request;

const READ_ONLY_CONTROL: u32 = 100;

struct ComApartment;

impl ComApartment {
    fn initialize() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()? };
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn owner(window: &Window) -> Result<HWND> {
    let RawWindowHandle::Win32(handle) = window.window_handle()?.as_raw() else {
        anyhow::bail!("expected a Win32 window handle");
    };
    Ok(HWND(handle.hwnd.get() as _))
}

pub fn confirm(window: &Window, action: &ConfirmableAction) -> Result<bool> {
    let owner = owner(window)?;
    let response = unsafe {
        MessageBoxW(
            Some(owner),
            &HSTRING::from(&action.message),
            &HSTRING::from(&action.title),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        )
    };
    if response.0 == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(response == IDYES)
}

pub fn show_error(window: &Window, message: &str) {
    let Ok(owner) = owner(window) else {
        log::error!("{message}");
        return;
    };
    if unsafe {
        MessageBoxW(
            Some(owner),
            &HSTRING::from(message),
            &HSTRING::from(tr!("Error")),
            MB_OK | MB_ICONERROR,
        )
    }
    .0 == 0
    {
        log::error!("{message}");
    }
}

pub fn show(window: &Window, request: &Request) -> Result<Option<FileOperation>> {
    let owner = owner(window)?;
    // Drop dialog interfaces before releasing the COM apartment on this thread.
    let _apartment = ComApartment::initialize()?;
    let (dialog, read_only) = create_dialog(request)?;
    unsafe {
        match dialog.Show(Some(owner)) {
            Ok(()) => {}
            Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => return Ok(None),
            Err(error) => return Err(error.into()),
        }

        let index = dialog.GetFileTypeIndex()?;
        let format = index
            .checked_sub(1)
            .and_then(|index| request.filters.get(index as usize))
            .map(|filter| filter.id);
        let action = match read_only {
            Some(control) if control.GetCheckButtonState(READ_ONLY_CONTROL)?.as_bool() => {
                FileAction::OpenCraftReadOnly
            }
            _ => request.action,
        };
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let file_name = PathBuf::from(OsString::from_wide(path.as_wide()));
        CoTaskMemFree(Some(path.0.cast()));
        Ok(Some(FileOperation::new_with_file_format(
            action, file_name, format,
        )))
    }
}

fn create_dialog(request: &Request) -> Result<(IFileDialog, Option<IFileDialogCustomize>)> {
    let save = request.action.is_save();
    let class = if save { FileSaveDialog } else { FileOpenDialog };
    let dialog: IFileDialog = unsafe { CoCreateInstance(&class, None, CLSCTX_INPROC_SERVER)? };
    let filter_text: Vec<_> = request
        .filters
        .iter()
        .map(|filter| {
            let patterns = if filter.globs.is_empty() {
                "*.*".to_owned()
            } else {
                filter
                    .globs
                    .iter()
                    .map(|glob| glob.as_str())
                    .collect::<Vec<_>>()
                    .join(";")
            };
            (HSTRING::from(&filter.text), HSTRING::from(patterns))
        })
        .collect();
    let filter_specs: Vec<_> = filter_text
        .iter()
        .map(|(name, patterns)| COMDLG_FILTERSPEC {
            pszName: PCWSTR(name.as_ptr()),
            pszSpec: PCWSTR(patterns.as_ptr()),
        })
        .collect();
    let index = request
        .filters
        .iter()
        .position(|filter| Some(filter.id) == request.selected_filter)
        .unwrap_or(0);

    unsafe {
        let options =
            dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | FOS_PATHMUSTEXIST;
        dialog.SetOptions(
            options
                | if save {
                    FOS_OVERWRITEPROMPT
                } else {
                    FOS_FILEMUSTEXIST
                },
        )?;
        dialog.SetTitle(&HSTRING::from(&request.title))?;
        dialog.SetFileTypes(&filter_specs)?;
        dialog.SetFileTypeIndex((index + 1) as u32)?;
        if let Some(extension) = filters::ext(Some(request.filters[index].id)) {
            dialog.SetDefaultExtension(&HSTRING::from(extension))?;
        }
        if !request.folder.as_os_str().is_empty()
            && let Ok(folder) = SHCreateItemFromParsingName::<_, _, IShellItem>(
                &HSTRING::from(request.folder.as_os_str()),
                None,
            )
        {
            let _ = dialog.SetFolder(&folder);
        }
        if !request.name.is_empty() {
            dialog.SetFileName(&HSTRING::from(request.name.as_os_str()))?;
        }
        let read_only = if request.action == FileAction::OpenCraft {
            let control: IFileDialogCustomize = dialog.cast()?;
            control.AddCheckButton(READ_ONLY_CONTROL, &HSTRING::from(tr!("Read only")), false)?;
            Some(control)
        } else {
            None
        };
        Ok((dialog, read_only))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_dialogs_configure_read_only_and_preserve_export_filter() {
        // Configure the actual Shell dialog objects without showing either dialog.
        let _apartment = ComApartment::initialize().unwrap();
        let open = Request::new(FileAction::OpenCraft, PathBuf::new(), OsString::new(), None);
        let (open_dialog, read_only) = create_dialog(&open).unwrap();
        let read_only = read_only.unwrap();
        let export = Request::new(
            FileAction::GeneratePrintable,
            PathBuf::new(),
            OsString::from("pattern.svg"),
            Some(filters::SVG_MULTIPAGE),
        );
        let (save_dialog, no_read_only) = create_dialog(&export).unwrap();
        assert!(no_read_only.is_none());
        unsafe {
            assert!(
                open_dialog
                    .GetOptions()
                    .unwrap()
                    .contains(FOS_FILEMUSTEXIST)
            );
            assert!(
                !read_only
                    .GetCheckButtonState(READ_ONLY_CONTROL)
                    .unwrap()
                    .as_bool()
            );
            assert!(
                save_dialog
                    .GetOptions()
                    .unwrap()
                    .contains(FOS_OVERWRITEPROMPT)
            );
            let index = save_dialog.GetFileTypeIndex().unwrap() as usize - 1;
            assert_eq!(export.filters[index].id, filters::SVG_MULTIPAGE);
        }
    }
}
