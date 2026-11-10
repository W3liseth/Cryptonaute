//! Windows : déplacement de fenêtre sans redessin.
//!
//! Pendant un déplacement, winit signale chaque nouvelle position et egui
//! redessine alors toute l'interface (plusieurs centaines de fois par seconde),
//! alors que le contenu ne change pas : la fenêtre saccade. Ici, les positions
//! intermédiaires restent entre Windows et la fenêtre ; seule la position finale
//! est transmise à la fin du déplacement.

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetWindowRect, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WINDOWPOS, WM_ENTERSIZEMOVE,
    WM_EXITSIZEMOVE, WM_WINDOWPOSCHANGED,
};

const SUBCLASS_ID: usize = 0x4352_4e54; // « CRNT »

pub fn install(window: &impl HasWindowHandle) {
    let Ok(handle) = window.window_handle() else { return };
    if let RawWindowHandle::Win32(h) = handle.as_raw() {
        // SAFETY : appelé depuis le thread de la fenêtre, qui vit jusqu'à la fin du programme.
        unsafe { SetWindowSubclass(h.hwnd.get() as HWND, Some(proc), SUBCLASS_ID, 0) };
    }
}

/// `data` : vrai entre WM_ENTERSIZEMOVE et WM_EXITSIZEMOVE.
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, data: usize) -> LRESULT {
    match msg {
        WM_ENTERSIZEMOVE => {
            unsafe { SetWindowSubclass(hwnd, Some(proc), SUBCLASS_ID, 1) };
        }
        WM_EXITSIZEMOVE => {
            unsafe { SetWindowSubclass(hwnd, Some(proc), SUBCLASS_ID, 0) };
            // Position finale, transmise comme un déplacement ordinaire.
            let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            if unsafe { GetWindowRect(hwnd, &mut r) } != 0 {
                let pos = WINDOWPOS {
                    hwnd,
                    hwndInsertAfter: std::ptr::null_mut(),
                    x: r.left,
                    y: r.top,
                    cx: r.right - r.left,
                    cy: r.bottom - r.top,
                    flags: SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                };
                unsafe { DefSubclassProc(hwnd, WM_WINDOWPOSCHANGED, 0, &pos as *const _ as LPARAM) };
            }
        }
        WM_WINDOWPOSCHANGED if data == 1 => {
            let pos = unsafe { &*(lparam as *const WINDOWPOS) };
            // Simple déplacement (pas de redimensionnement) : winit n'en saura rien.
            if pos.flags & SWP_NOSIZE != 0 && pos.flags & SWP_NOMOVE == 0 {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            }
        }
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}
