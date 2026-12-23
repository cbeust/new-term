use vizia::prelude::{ContextProxy, Entity};

#[cfg(windows)]
use crate::TerminalEvent;

pub const EDIT_CONFIG_LABEL: &str = "Edit config.json";
/// Custom `WM_SYSCOMMAND` identifier: must be `< 0xF000` with the low 4 bits cleared.
pub const IDM_EDIT_CONFIG: usize = 0x1010;

pub fn is_edit_config_syscommand(wparam: usize) -> bool {
    (wparam & 0xFFF0) == IDM_EDIT_CONFIG
}

#[cfg(windows)]
pub(crate) fn install_edit_config_item(output_entity: Entity, proxy: ContextProxy) -> bool {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    type Hwnd = *mut core::ffi::c_void;
    type Hmenu = *mut core::ffi::c_void;
    type Bool = i32;
    type Uint = u32;
    type UintPtr = usize;
    type Lparam = isize;
    type Wparam = usize;
    type Lresult = isize;

    const GW_OWNER: Uint = 4;
    const MF_STRING: Uint = 0x0000;
    const MF_SEPARATOR: Uint = 0x0800;
    const WM_SYSCOMMAND: Uint = 0x0112;
    const WM_NCDESTROY: Uint = 0x0082;
    const SUBCLASS_ID: UintPtr = 0x4E54_534D; // "NTSM"

    type EnumWndProc = unsafe extern "system" fn(Hwnd, Lparam) -> Bool;
    type SubclassProc =
        unsafe extern "system" fn(Hwnd, Uint, Wparam, Lparam, UintPtr, UintPtr) -> Lresult;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> Uint;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumThreadWindows(dw_thread_id: Uint, lpfn: EnumWndProc, lparam: Lparam) -> Bool;
        fn GetWindow(hwnd: Hwnd, u_cmd: Uint) -> Hwnd;
        fn IsWindowVisible(hwnd: Hwnd) -> Bool;
        fn GetSystemMenu(hwnd: Hwnd, b_revert: Bool) -> Hmenu;
        fn AppendMenuW(
            hmenu: Hmenu,
            u_flags: Uint,
            u_id_new_item: UintPtr,
            lp_new_item: *const u16,
        ) -> Bool;
    }

    #[link(name = "comctl32")]
    unsafe extern "system" {
        fn SetWindowSubclass(
            hwnd: Hwnd,
            pfn_subclass: SubclassProc,
            u_id_subclass: UintPtr,
            dw_ref_data: UintPtr,
        ) -> Bool;
        fn RemoveWindowSubclass(
            hwnd: Hwnd,
            pfn_subclass: SubclassProc,
            u_id_subclass: UintPtr,
        ) -> Bool;
        fn DefSubclassProc(hwnd: Hwnd, u_msg: Uint, wparam: Wparam, lparam: Lparam) -> Lresult;
    }

    struct SysMenuCallback {
        output_entity: Entity,
        proxy: ContextProxy,
    }

    struct FindWindowState {
        fallback: Hwnd,
        visible: Hwnd,
    }

    unsafe extern "system" fn enum_thread_proc(hwnd: Hwnd, lparam: Lparam) -> Bool {
        unsafe {
            let state = &mut *(lparam as *mut FindWindowState);
            if !GetWindow(hwnd, GW_OWNER).is_null() {
                return 1;
            }
            if GetSystemMenu(hwnd, 0).is_null() {
                return 1;
            }
            if IsWindowVisible(hwnd) != 0 {
                state.visible = hwnd;
                return 0;
            }
            if state.fallback.is_null() {
                state.fallback = hwnd;
            }
            1
        }
    }

    unsafe extern "system" fn sys_menu_subclass_proc(
        hwnd: Hwnd,
        u_msg: Uint,
        wparam: Wparam,
        lparam: Lparam,
        u_id_subclass: UintPtr,
        dw_ref_data: UintPtr,
    ) -> Lresult {
        unsafe {
            if u_msg == WM_SYSCOMMAND && is_edit_config_syscommand(wparam) {
                let cb = &mut *(dw_ref_data as *mut SysMenuCallback);
                let _ = cb.proxy.emit_to(cb.output_entity, TerminalEvent::EditConfig);
                return 0;
            }
            if u_msg == WM_NCDESTROY {
                let _ = RemoveWindowSubclass(hwnd, sys_menu_subclass_proc, u_id_subclass);
                if dw_ref_data != 0 {
                    drop(Box::from_raw(dw_ref_data as *mut SysMenuCallback));
                }
            }
            DefSubclassProc(hwnd, u_msg, wparam, lparam)
        }
    }

    unsafe {
        let mut find_state = FindWindowState {
            fallback: ptr::null_mut(),
            visible: ptr::null_mut(),
        };
        EnumThreadWindows(
            GetCurrentThreadId(),
            enum_thread_proc,
            (&mut find_state as *mut FindWindowState) as Lparam,
        );
        let hwnd = if !find_state.visible.is_null() {
            find_state.visible
        } else {
            find_state.fallback
        };
        if hwnd.is_null() {
            return false;
        }

        let hmenu = GetSystemMenu(hwnd, 0);
        if hmenu.is_null() {
            return false;
        }

        let cb_ptr = Box::into_raw(Box::new(SysMenuCallback {
            output_entity,
            proxy,
        }));
        if SetWindowSubclass(hwnd, sys_menu_subclass_proc, SUBCLASS_ID, cb_ptr as UintPtr) == 0 {
            drop(Box::from_raw(cb_ptr));
            return false;
        }

        let wide_label: Vec<u16> = OsStr::new(EDIT_CONFIG_LABEL)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, ptr::null());
        let _ = AppendMenuW(hmenu, MF_STRING, IDM_EDIT_CONFIG, wide_label.as_ptr());
        true
    }
}

#[cfg(not(windows))]
pub(crate) fn install_edit_config_item(_output_entity: Entity, _proxy: ContextProxy) -> bool {
    true
}
