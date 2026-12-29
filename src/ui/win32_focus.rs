use eframe::egui;

/// Flashes the taskbar / dock icon only when AiPatch is NOT the active foreground window.
pub fn flash_taskbar_if_background(ctx: &egui::Context) {
    #[cfg(windows)]
    {
        let _ = ctx;
        unsafe {
            native::flash_current_process_window_if_background();
        }
    }
    #[cfg(not(windows))]
    {
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
            egui::UserAttentionType::Informational,
        ));
    }
}

/// Brings AiPatch to the foreground without simulating an Alt (VK_MENU) keypress,
/// preventing accidental triggers of global hotkeys (like Mumble's Right Alt mute).
pub fn focus_app_window(ctx: &egui::Context, keep_always_on_top: bool) {
    #[cfg(windows)]
    {
        let _ = ctx;
        unsafe {
            native::bring_current_process_window_to_front(keep_always_on_top);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = keep_always_on_top;
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }
}

#[cfg(windows)]
mod native {
    const GW_OWNER: u32 = 4;
    const SW_RESTORE: i32 = 9;
    const HWND_TOPMOST: isize = -1;
    const HWND_NOTOPMOST: isize = -2;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_SHOWWINDOW: u32 = 0x0040;
    const FLASHW_TRAY: u32 = 0x0000_0002;
    const FLASHW_TIMERNOFG: u32 = 0x0000_000C;

    #[repr(C)]
    struct FlashInfo {
        cb_size: u32,
        hwnd: isize,
        dw_flags: u32,
        u_count: u32,
        dw_timeout: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcessId() -> u32;
        fn GetCurrentThreadId() -> u32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(
            lp_enum_func: unsafe extern "system" fn(isize, isize) -> i32,
            l_param: isize,
        ) -> i32;
        fn GetWindowThreadProcessId(hwnd: isize, lpdw_process_id: *mut u32) -> u32;
        fn IsWindowVisible(hwnd: isize) -> i32;
        fn GetWindow(hwnd: isize, u_cmd: u32) -> isize;
        fn GetForegroundWindow() -> isize;
        fn IsIconic(hwnd: isize) -> i32;
        fn ShowWindow(hwnd: isize, n_cmd_show: i32) -> i32;
        fn AttachThreadInput(id_attach: u32, id_attach_to: u32, f_attach: i32) -> i32;
        fn SetForegroundWindow(hwnd: isize) -> i32;
        fn BringWindowToTop(hwnd: isize) -> i32;
        fn SetWindowPos(
            hwnd: isize,
            hwnd_insert_after: isize,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            u_flags: u32,
        ) -> i32;
        fn FlashWindowEx(pfwi: *mut FlashInfo) -> i32;
    }

    struct SearchCtx {
        pid: u32,
        found_hwnd: isize,
    }

    unsafe extern "system" fn enum_cb(hwnd: isize, l_param: isize) -> i32 {
        let ctx = &mut *(l_param as *mut SearchCtx);
        let mut win_pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut win_pid);
        if win_pid == ctx.pid && IsWindowVisible(hwnd) != 0 && GetWindow(hwnd, GW_OWNER) == 0 {
            ctx.found_hwnd = hwnd;
            return 0;
        }
        1
    }

    pub unsafe fn bring_current_process_window_to_front(keep_always_on_top: bool) {
        let mut ctx = SearchCtx {
            pid: GetCurrentProcessId(),
            found_hwnd: 0,
        };
        EnumWindows(enum_cb, (&mut ctx as *mut SearchCtx) as isize);
        let hwnd = ctx.found_hwnd;
        if hwnd == 0 {
            return;
        }

        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }

        let fg = GetForegroundWindow();
        if fg == hwnd {
            return;
        }

        let fg_tid = if fg != 0 {
            GetWindowThreadProcessId(fg, std::ptr::null_mut())
        } else {
            0
        };
        let cur_tid = GetCurrentThreadId();
        let attached =
            fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(fg_tid, cur_tid, 1) != 0;

        let ok = SetForegroundWindow(hwnd) != 0;
        BringWindowToTop(hwnd);

        if attached {
            AttachThreadInput(fg_tid, cur_tid, 0);
        }

        if !ok && !keep_always_on_top {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
            SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags);
            SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, flags);
        }
    }

    pub unsafe fn flash_current_process_window_if_background() {
        let mut ctx = SearchCtx {
            pid: GetCurrentProcessId(),
            found_hwnd: 0,
        };
        EnumWindows(enum_cb, (&mut ctx as *mut SearchCtx) as isize);
        let hwnd = ctx.found_hwnd;
        if hwnd == 0 || GetForegroundWindow() == hwnd {
            return;
        }
        let mut info = FlashInfo {
            cb_size: std::mem::size_of::<FlashInfo>() as u32,
            hwnd,
            dw_flags: FLASHW_TRAY | FLASHW_TIMERNOFG,
            u_count: 0,
            dw_timeout: 0,
        };
        FlashWindowEx(&mut info);
    }
}
