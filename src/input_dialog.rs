//! Ultra-lightweight pure Win32 modal text input dialog used for naming saved custom EQ profiles.
//!
//! Creates a small themed popup with native `EDIT` and `BUTTON` controls, consuming zero memory
//! once dismissed.

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    COLOR_WINDOW, CreateFontW, CreateSolidBrush, DeleteObject, FW_NORMAL, GetSysColorBrush, HBRUSH,
    HFONT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BM_SETSTYLE, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CS_HREDRAW, CS_VREDRAW,
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL,
    GWLP_USERDATA, GetMessageW, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, IDC_ARROW, IDOK, IsDialogMessageW, LoadCursorW, MSG, PostQuitMessage,
    RegisterClassW, SW_SHOW, SendMessageW, SetWindowLongPtrW, ShowWindow,
    TranslateMessage, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_SETFONT, WNDCLASSW, WS_BORDER,
    WS_CAPTION, WS_CHILD, WS_EX_DLGMODALFRAME, WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU, WS_TABSTOP,
    WS_VISIBLE,
};

use crate::config::to_wide_null;

const INPUT_DIALOG_CLASS: &str = "SoundcoreQ21iInputDialog";
const ID_EDIT: isize = 101;
const ID_OK: isize = 1;
const ID_CANCEL: isize = 2;

/// Internal state stored on the modal input window via `GWLP_USERDATA`.
struct DialogState {
    edit_hwnd: HWND,
    result: Option<String>,
    done: bool,
}

/// Prompts the user for a custom EQ profile name using a tiny native Win32 dialog.
/// Returns `Some(trimmed_name)` if confirmed, or `None` if cancelled.
pub fn prompt_profile_name(owner: HWND, initial_text: &str, dark_mode: bool) -> Option<String> {
    let hinstance = unsafe { GetModuleHandleW(std::ptr::null()) };
    let class_w = to_wide_null(INPUT_DIALOG_CLASS);

    // Register class once (ignoring already-registered error).
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(dialog_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: std::ptr::null_mut(),
        hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
        hbrBackground: unsafe { GetSysColorBrush(COLOR_WINDOW) },
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_w.as_ptr(),
    };
    unsafe {
        RegisterClassW(&wc);
    }

    let width = 320;
    let height = 148;
    let mut owner_rect = RECT {
        left: 200,
        top: 200,
        right: 520,
        bottom: 400,
    };
    if !owner.is_null() {
        unsafe {
            GetWindowRect(owner, &mut owner_rect);
        }
    }
    let x = owner_rect.left + ((owner_rect.right - owner_rect.left) - width) / 2;
    let y = owner_rect.top + ((owner_rect.bottom - owner_rect.top) - height) / 2;

    let title_w = to_wide_null("Özel EQ Profilini Kaydet");
    let dlg_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_DLGMODALFRAME | WS_EX_TOPMOST,
            class_w.as_ptr(),
            title_w.as_ptr(),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            x.max(40),
            y.max(40),
            width,
            height,
            owner,
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        )
    };
    if dlg_hwnd.is_null() {
        return None;
    }

    // Apply dark title bar on Windows 11 when dark mode is enabled.
    let dark_val: i32 = if dark_mode { 1 } else { 0 };
    unsafe {
        DwmSetWindowAttribute(
            dlg_hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&dark_val as *const i32) as *const _,
            std::mem::size_of::<i32>() as u32,
        );
    }

    // Create a crisp Segoe UI font shared by controls and freed on exit.
    let font_face = to_wide_null("Segoe UI");
    let hfont: HFONT = unsafe {
        CreateFontW(
            -14,
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            font_face.as_ptr(),
        )
    };

    let static_cls = to_wide_null("STATIC");
    let edit_cls = to_wide_null("EDIT");
    let btn_cls = to_wide_null("BUTTON");
    let label_txt = to_wide_null("Profil adı:");
    let init_txt = to_wide_null(initial_text);
    let ok_txt = to_wide_null("Kaydet");
    let cancel_txt = to_wide_null("İptal");

    let lbl_hwnd = unsafe {
        CreateWindowExW(
            0,
            static_cls.as_ptr(),
            label_txt.as_ptr(),
            WS_CHILD | WS_VISIBLE,
            16,
            12,
            272,
            20,
            dlg_hwnd,
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        )
    };
    let edit_hwnd = unsafe {
        CreateWindowExW(
            0,
            edit_cls.as_ptr(),
            init_txt.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL as u32,
            16,
            36,
            272,
            26,
            dlg_hwnd,
            ID_EDIT as _,
            hinstance,
            std::ptr::null(),
        )
    };
    let ok_hwnd = unsafe {
        CreateWindowExW(
            0,
            btn_cls.as_ptr(),
            ok_txt.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
            124,
            74,
            78,
            28,
            dlg_hwnd,
            ID_OK as _,
            hinstance,
            std::ptr::null(),
        )
    };
    let cancel_hwnd = unsafe {
        CreateWindowExW(
            0,
            btn_cls.as_ptr(),
            cancel_txt.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
            210,
            74,
            78,
            28,
            dlg_hwnd,
            ID_CANCEL as _,
            hinstance,
            std::ptr::null(),
        )
    };

    unsafe {
        if !hfont.is_null() {
            for ctrl in [lbl_hwnd, edit_hwnd, ok_hwnd, cancel_hwnd] {
                SendMessageW(ctrl, WM_SETFONT, hfont as WPARAM, 1);
            }
        }
        SendMessageW(ok_hwnd, BM_SETSTYLE, BS_DEFPUSHBUTTON as WPARAM, 1);
    }

    let mut state = Box::new(DialogState {
        edit_hwnd,
        result: None,
        done: false,
    });
    let state_ptr: *mut DialogState = &mut *state;

    unsafe {
        SetWindowLongPtrW(dlg_hwnd, GWLP_USERDATA, state_ptr as isize);
        ShowWindow(dlg_hwnd, SW_SHOW);
        SetFocus(edit_hwnd);
    }

    // Dedicated modal message loop until confirmed or cancelled.
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while !state.done {
        let gm = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if gm <= 0 {
            break;
        }
        unsafe {
            if IsDialogMessageW(dlg_hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    unsafe {
        SetWindowLongPtrW(dlg_hwnd, GWLP_USERDATA, 0);
        DestroyWindow(dlg_hwnd);
        if !hfont.is_null() {
            DeleteObject(hfont as _);
        }
    }

    let _ = CreateSolidBrush;
    let _ = std::ptr::null_mut::<HBRUSH>();

    state
        .result
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Window procedure for the modal custom EQ profile name input dialog.
unsafe extern "system" fn dialog_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DialogState };
    match msg {
        WM_COMMAND => {
            let cmd_id = (wparam & 0xFFFF) as isize;
            if !state_ptr.is_null() {
                let state = unsafe { &mut *state_ptr };
                if cmd_id == ID_OK || cmd_id == IDOK as isize {
                    let len = unsafe { GetWindowTextLengthW(state.edit_hwnd) };
                    if len > 0 {
                        let mut buf = vec![0u16; (len + 1) as usize];
                        unsafe {
                            GetWindowTextW(state.edit_hwnd, buf.as_mut_ptr(), buf.len() as i32);
                        }
                        state.result = Some(String::from_utf16_lossy(&buf[..len as usize]));
                    }
                    state.done = true;
                    return 0;
                } else if cmd_id == ID_CANCEL {
                    state.result = None;
                    state.done = true;
                    return 0;
                }
            }
        }
        WM_CLOSE => {
            if !state_ptr.is_null() {
                let state = unsafe { &mut *state_ptr };
                state.result = None;
                state.done = true;
            }
            return 0;
        }
        WM_DESTROY => {
            // Do not call PostQuitMessage because the parent tray loop must continue running.
            let _ = PostQuitMessage;
            return 0;
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
