use vizia::prelude::{ContextProxy, Entity};

#[cfg(windows)]
use crate::TerminalEvent;

pub const EDIT_CONFIG_LABEL: &str = "Edit config.json";
/// Custom `WM_SYSCOMMAND` identifier: must be `< 0xF000` with the low 4 bits cleared.
pub const IDM_EDIT_CONFIG: usize = 0x1010;

pub fn is_edit_config_syscommand(wparam: usize) -> bool {
    (wparam & 0xFFF0) == IDM_EDIT_CONFIG
}

/// Select the best-matching image slice inside an `.ico` buffer for `target_px`:
/// prefers the smallest entry with `width >= target_px`, or the largest entry if all are smaller.
pub(crate) fn select_ico_entry(ico: &[u8], target_px: u32) -> Option<&[u8]> {
    if ico.len() < 6 {
        return None;
    }
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = usize::from(u16::from_le_bytes([ico[4], ico[5]]));
    if reserved != 0 || ico_type != 1 || count == 0 {
        return None;
    }
    let dir_end = 6usize.checked_add(count.checked_mul(16)?)?;
    if ico.len() < dir_end {
        return None;
    }

    let mut best_ge: Option<(u32, &[u8])> = None;
    let mut best_lt: Option<(u32, &[u8])> = None;

    for i in 0..count {
        let off = 6 + i * 16;
        let width = match ico[off] {
            0 => 256u32,
            w => u32::from(w),
        };
        let bytes_len = u32::from_le_bytes([
            ico[off + 8],
            ico[off + 9],
            ico[off + 10],
            ico[off + 11],
        ]) as usize;
        let img_offset = u32::from_le_bytes([
            ico[off + 12],
            ico[off + 13],
            ico[off + 14],
            ico[off + 15],
        ]) as usize;
        let img_end = img_offset.checked_add(bytes_len)?;
        if bytes_len == 0 || img_end > ico.len() {
            continue;
        }
        let slice = &ico[img_offset..img_end];

        if width >= target_px {
            if best_ge.is_none_or(|(best_w, _)| width < best_w) {
                best_ge = Some((width, slice));
            }
        } else if best_lt.is_none_or(|(best_w, _)| width > best_w) {
            best_lt = Some((width, slice));
        }
    }

    best_ge.or(best_lt).map(|(_, slice)| slice)
}

#[cfg(windows)]
pub(crate) fn install_edit_config_item(output_entity: Entity, proxy: ContextProxy) -> bool {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    const APP_ICON_ICO: &[u8] = include_bytes!("../assets/icon.ico");

    type Hwnd = *mut core::ffi::c_void;
    type Hmenu = *mut core::ffi::c_void;
    type Hicon = *mut core::ffi::c_void;
    type Bool = i32;
    type Uint = u32;
    type UintPtr = usize;
    type Lparam = isize;
    type Wparam = usize;
    type Lresult = isize;

    const GW_OWNER: Uint = 4;
    const MF_STRING: Uint = 0x0000;
    const MF_SEPARATOR: Uint = 0x0800;
    const WM_SETICON: Uint = 0x0080;
    const WM_SYSCOMMAND: Uint = 0x0112;
    const WM_NCDESTROY: Uint = 0x0082;
    const ICON_SMALL: Wparam = 0;
    const ICON_BIG: Wparam = 1;
    const SM_CXSMICON: i32 = 49;
    const SM_CYSMICON: i32 = 50;
    const ICON_RES_VER: Uint = 0x0003_0000;
    const LR_DEFAULTCOLOR: Uint = 0x0000;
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
        fn GetSystemMetrics(n_index: i32) -> i32;
        fn CreateIconFromResourceEx(
            presbits: *const u8,
            dw_res_size: Uint,
            f_icon: Bool,
            dw_ver: Uint,
            cx_desired: i32,
            cy_desired: i32,
            flags: Uint,
        ) -> Hicon;
        fn SendMessageW(hwnd: Hwnd, msg: Uint, wparam: Wparam, lparam: Lparam) -> Lresult;
        fn DestroyIcon(hicon: Hicon) -> Bool;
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
        big_icon: Hicon,
        small_icon: Hicon,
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
                    let cb = Box::from_raw(dw_ref_data as *mut SysMenuCallback);
                    if !cb.big_icon.is_null() {
                        let _ = DestroyIcon(cb.big_icon);
                    }
                    if !cb.small_icon.is_null() {
                        let _ = DestroyIcon(cb.small_icon);
                    }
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

        // Load full-resolution ICON_BIG (256x256) so Windows DWM scales crisply for the
        // taskbar and Alt+Tab; vizia_winit only sets ICON_SMALL and winit clears ICON_BIG.
        let big_icon = select_ico_entry(APP_ICON_ICO, 256)
            .map(|bytes| {
                CreateIconFromResourceEx(
                    bytes.as_ptr(),
                    bytes.len() as Uint,
                    1,
                    ICON_RES_VER,
                    0,
                    0,
                    LR_DEFAULTCOLOR,
                )
            })
            .unwrap_or(ptr::null_mut());

        let sm_cx = GetSystemMetrics(SM_CXSMICON).max(16);
        let sm_cy = GetSystemMetrics(SM_CYSMICON).max(16);
        let small_icon = select_ico_entry(APP_ICON_ICO, sm_cx as u32)
            .map(|bytes| {
                CreateIconFromResourceEx(
                    bytes.as_ptr(),
                    bytes.len() as Uint,
                    1,
                    ICON_RES_VER,
                    sm_cx,
                    sm_cy,
                    LR_DEFAULTCOLOR,
                )
            })
            .unwrap_or(ptr::null_mut());

        let cb_ptr = Box::into_raw(Box::new(SysMenuCallback {
            output_entity,
            proxy,
            big_icon,
            small_icon,
        }));
        if SetWindowSubclass(hwnd, sys_menu_subclass_proc, SUBCLASS_ID, cb_ptr as UintPtr) == 0 {
            let cb = Box::from_raw(cb_ptr);
            if !cb.big_icon.is_null() {
                let _ = DestroyIcon(cb.big_icon);
            }
            if !cb.small_icon.is_null() {
                let _ = DestroyIcon(cb.small_icon);
            }
            return false;
        }

        if !big_icon.is_null() {
            let _ = SendMessageW(hwnd, WM_SETICON, ICON_BIG, big_icon as Lparam);
        }
        if !small_icon.is_null() {
            let _ = SendMessageW(hwnd, WM_SETICON, ICON_SMALL, small_icon as Lparam);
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
