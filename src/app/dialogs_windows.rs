use super::*;

/// Shows Windows' native folder picker (`IFileOpenDialog`) on a dedicated STA thread without
/// cross-thread owner attachment, and sends the picked path before releasing COM objects or
/// calling `CoUninitialize()` so Shell namespace teardown never stalls project import.
#[cfg(all(target_os = "windows", not(test)))]
pub(super) fn pick_folder_windows(
    prompt: String,
    wake: Arc<WakeSignal>,
) -> Option<mpsc::Receiver<Option<PathBuf>>> {
    use windows::Win32::Foundation::ERROR_CANCELLED;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog,
        IFileOpenDialog, SIGDN_FILESYSPATH,
    };
    use windows::core::{HRESULT, HSTRING};

    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("saio-folder-dialog".into())
        .spawn(move || {
            let com_ok = unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok()
            };
            if !com_ok {
                let _ = tx.send(None);
                wake.notify();
                return;
            }

            let dialog: Option<IFileOpenDialog> =
                unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok() };
            let Some(dialog) = dialog else {
                let _ = tx.send(None);
                wake.notify();
                unsafe { CoUninitialize() };
                return;
            };

            let (picked, item_guard) = unsafe {
                let options =
                    FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR;
                if dialog.SetOptions(options).is_ok() {
                    let _ = dialog.SetTitle(&HSTRING::from(prompt.as_str()));
                    match dialog.Show(None) {
                        Ok(()) => match dialog.GetResult() {
                            Ok(item) => {
                                let path =
                                    item.GetDisplayName(SIGDN_FILESYSPATH)
                                        .ok()
                                        .and_then(|pwstr| {
                                            let text = pwstr.to_string().ok();
                                            CoTaskMemFree(Some(pwstr.0 as _));
                                            text.map(PathBuf::from)
                                        });
                                (path, Some(item))
                            }
                            Err(_) => (None, None),
                        },
                        Err(err) if err.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => {
                            (None, None)
                        }
                        Err(_) => (None, None),
                    }
                } else {
                    (None, None)
                }
            };

            let _ = tx.send(picked);
            wake.notify();

            drop(item_guard);
            drop(dialog);
            unsafe { CoUninitialize() };
        })
        .ok()
        .map(|_| rx)
}

#[cfg(all(target_os = "windows", not(test)))]
pub(super) fn pick_file_windows(
    prompt: String,
    wake: Arc<WakeSignal>,
) -> Option<mpsc::Receiver<Option<PathBuf>>> {
    use windows::Win32::Foundation::ERROR_CANCELLED;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FileOpenDialog,
        IFileOpenDialog, SIGDN_FILESYSPATH,
    };
    use windows::core::{HRESULT, HSTRING};

    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("saio-file-open-dialog".into())
        .spawn(move || {
            let com_ok = unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok()
            };
            if !com_ok {
                let _ = tx.send(None);
                wake.notify();
                return;
            }
            let dialog: Option<IFileOpenDialog> =
                unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok() };
            let Some(dialog) = dialog else {
                let _ = tx.send(None);
                wake.notify();
                unsafe { CoUninitialize() };
                return;
            };
            let (picked, item_guard) = unsafe {
                let options =
                    FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR;
                if dialog.SetOptions(options).is_ok() {
                    let _ = dialog.SetTitle(&HSTRING::from(prompt.as_str()));
                    match dialog.Show(None) {
                        Ok(()) => match dialog.GetResult() {
                            Ok(item) => {
                                let path =
                                    item.GetDisplayName(SIGDN_FILESYSPATH)
                                        .ok()
                                        .and_then(|pwstr| {
                                            let text = pwstr.to_string().ok();
                                            CoTaskMemFree(Some(pwstr.0 as _));
                                            text.map(PathBuf::from)
                                        });
                                (path, Some(item))
                            }
                            Err(_) => (None, None),
                        },
                        Err(err) if err.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => {
                            (None, None)
                        }
                        Err(_) => (None, None),
                    }
                } else {
                    (None, None)
                }
            };
            let _ = tx.send(picked);
            wake.notify();
            drop(item_guard);
            drop(dialog);
            unsafe { CoUninitialize() };
        })
        .ok()
        .map(|_| rx)
}

#[cfg(all(target_os = "windows", not(test)))]
pub(super) fn save_file_windows(
    prompt: String,
    default_name: String,
    wake: Arc<WakeSignal>,
) -> Option<mpsc::Receiver<Option<PathBuf>>> {
    use windows::Win32::Foundation::ERROR_CANCELLED;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_OVERWRITEPROMPT, FileSaveDialog, IFileSaveDialog,
        SIGDN_FILESYSPATH,
    };
    use windows::core::{HRESULT, HSTRING};

    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("saio-file-save-dialog".into())
        .spawn(move || {
            let com_ok = unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok()
            };
            if !com_ok {
                let _ = tx.send(None);
                wake.notify();
                return;
            }
            let dialog: Option<IFileSaveDialog> =
                unsafe { CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL).ok() };
            let Some(dialog) = dialog else {
                let _ = tx.send(None);
                wake.notify();
                unsafe { CoUninitialize() };
                return;
            };
            let (picked, item_guard) = unsafe {
                let options = FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | FOS_OVERWRITEPROMPT;
                if dialog.SetOptions(options).is_ok() {
                    let _ = dialog.SetTitle(&HSTRING::from(prompt.as_str()));
                    let _ = dialog.SetFileName(&HSTRING::from(default_name.as_str()));
                    let _ = dialog.SetDefaultExtension(&HSTRING::from("md"));
                    match dialog.Show(None) {
                        Ok(()) => match dialog.GetResult() {
                            Ok(item) => {
                                let path =
                                    item.GetDisplayName(SIGDN_FILESYSPATH)
                                        .ok()
                                        .and_then(|pwstr| {
                                            let text = pwstr.to_string().ok();
                                            CoTaskMemFree(Some(pwstr.0 as _));
                                            text.map(PathBuf::from)
                                        });
                                (path, Some(item))
                            }
                            Err(_) => (None, None),
                        },
                        Err(err) if err.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => {
                            (None, None)
                        }
                        Err(_) => (None, None),
                    }
                } else {
                    (None, None)
                }
            };
            let _ = tx.send(picked);
            wake.notify();
            drop(item_guard);
            drop(dialog);
            unsafe { CoUninitialize() };
        })
        .ok()
        .map(|_| rx)
}
