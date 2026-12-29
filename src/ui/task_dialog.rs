//! Native dialog with one button per choice. It blocks its caller, so it is for
//! questions the user asked for and for people using a screen reader, which
//! cannot read the painted windows.

use windows::core::{w, BOOL, HRESULT, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Controls::{
    TASKDIALOGCONFIG, TASKDIALOG_BUTTON, TASKDIALOG_NOTIFICATIONS, TDF_ALLOW_DIALOG_CANCELLATION,
    TDF_CALLBACK_TIMER, TDF_USE_COMMAND_LINKS, TDN_CREATED, TDN_TIMER,
};
use windows::Win32::UI::WindowsAndMessaging::{
    PostMessageW, SetForegroundWindow, SetWindowPos, HWND_TOPMOST, SWP_NOMOVE, SWP_NOSIZE, WM_CLOSE,
};

use super::window::wide;

const FIRST_BUTTON: i32 = 100;

type TaskDialogIndirectFn =
    unsafe extern "system" fn(*const TASKDIALOGCONFIG, *mut i32, *mut i32, *mut BOOL) -> HRESULT;

/// Resolved at runtime: only Common-Controls v6 exports it, and a missing manifest
/// must not stop the app from launching.
fn task_dialog_indirect() -> Option<TaskDialogIndirectFn> {
    unsafe {
        let module = LoadLibraryW(w!("comctl32.dll")).ok()?;
        let proc = GetProcAddress(module, windows::core::s!("TaskDialogIndirect"))?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            TaskDialogIndirectFn,
        >(proc))
    }
}

/// Raises the dialog, and closes it once `still_open` says it is out of date.
unsafe extern "system" fn callback(
    hwnd: HWND,
    msg: TASKDIALOG_NOTIFICATIONS,
    _wparam: WPARAM,
    _lparam: LPARAM,
    data: isize,
) -> HRESULT {
    if msg == TDN_CREATED {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE,
        );
        let _ = SetForegroundWindow(hwnd);
    } else if msg == TDN_TIMER {
        let still_open = *(data as *const &dyn Fn() -> bool);
        if !still_open() {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    HRESULT(0)
}

/// Show the dialog and wait. A label may have a second line after `\n`.
/// Returns the chosen index, or `None` when it was closed without a choice.
pub fn choose(
    instruction: &str,
    content: &str,
    labels: &[String],
    still_open: &dyn Fn() -> bool,
) -> windows::core::Result<Option<usize>> {
    let Some(dialog) = task_dialog_indirect() else {
        return Err(windows::core::Error::from_thread());
    };
    let instruction = wide(instruction);
    let content = wide(content);
    let labels: Vec<Vec<u16>> = labels.iter().map(|label| wide(label)).collect();
    let buttons: Vec<TASKDIALOG_BUTTON> = labels
        .iter()
        .zip(FIRST_BUTTON..)
        .map(|(label, id)| TASKDIALOG_BUTTON {
            nButtonID: id,
            pszButtonText: PCWSTR(label.as_ptr()),
        })
        .collect();
    let config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TDF_USE_COMMAND_LINKS | TDF_ALLOW_DIALOG_CANCELLATION | TDF_CALLBACK_TIMER,
        pszWindowTitle: w!("clocked"),
        pszMainInstruction: PCWSTR(instruction.as_ptr()),
        pszContent: PCWSTR(content.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        pfCallback: Some(callback),
        lpCallbackData: &still_open as *const &dyn Fn() -> bool as isize,
        ..Default::default()
    };
    let mut clicked = 0;
    unsafe {
        dialog(
            &config,
            &mut clicked,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
        .ok()?;
    }
    Ok(usize::try_from(clicked - FIRST_BUTTON)
        .ok()
        .filter(|i| *i < buttons.len()))
}
