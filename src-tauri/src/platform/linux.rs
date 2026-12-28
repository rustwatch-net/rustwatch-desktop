//! Linux platform implementation: GTK3 / Wayland `zwlr_layer_shell_v1` via
//! runtime `dlopen`, WebKitGTK `< 2.52` compositor-opacity workaround, and
//! AppImage-safe `xdg-open` browser launching.

use super::{active_monitor_bounds, position_toast_window_standard, PlatformCaps};
use crate::state::{MonitorInfo, ToastCorner};
use gdk::prelude::MonitorExt;
use gtk::glib::object::ObjectType;
use gtk::prelude::{GtkWindowExt, WidgetExt};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;
use tauri::{AppHandle, Manager, WebviewWindow};
use tauri_plugin_opener::OpenerExt;

const LAYER_OVERLAY: c_int = 3;
const EDGE_LEFT: c_int = 0;
const EDGE_RIGHT: c_int = 1;
const EDGE_TOP: c_int = 2;
const EDGE_BOTTOM: c_int = 3;
const KEYBOARD_MODE_NONE: c_int = 0;

struct LayerShellApi {
    is_supported: unsafe extern "C" fn() -> c_int,
    init_for_window: unsafe extern "C" fn(*mut c_void),
    is_layer_window: unsafe extern "C" fn(*mut c_void) -> c_int,
    set_layer: unsafe extern "C" fn(*mut c_void, c_int),
    set_anchor: unsafe extern "C" fn(*mut c_void, c_int, c_int),
    set_margin: unsafe extern "C" fn(*mut c_void, c_int, c_int),
    set_exclusive_zone: unsafe extern "C" fn(*mut c_void, c_int),
    set_monitor: unsafe extern "C" fn(*mut c_void, *mut c_void),
    set_namespace: unsafe extern "C" fn(*mut c_void, *const c_char),
    set_keyboard_mode: Option<unsafe extern "C" fn(*mut c_void, c_int)>,
    set_keyboard_interactivity: Option<unsafe extern "C" fn(*mut c_void, c_int)>,
}

// Function pointers loaded from a process-lifetime `dlopen` handle are safe to share.
unsafe impl Send for LayerShellApi {}
unsafe impl Sync for LayerShellApi {}

impl LayerShellApi {
    fn load() -> Option<&'static Self> {
        static API: OnceLock<Option<LayerShellApi>> = OnceLock::new();
        API.get_or_init(|| unsafe { Self::try_dlopen() }).as_ref()
    }

    unsafe fn try_dlopen() -> Option<Self> {
        let mut candidates: Vec<CString> = Vec::new();
        if let Ok(appdir) = std::env::var("APPDIR") {
            if let Ok(c) = CString::new(format!("{appdir}/usr/lib/libgtk-layer-shell.so.0")) {
                candidates.push(c);
            }
        }
        for path in [
            "libgtk-layer-shell.so.0",
            "/usr/lib/x86_64-linux-gnu/libgtk-layer-shell.so.0",
            "/usr/lib/aarch64-linux-gnu/libgtk-layer-shell.so.0",
            "/usr/lib64/libgtk-layer-shell.so.0",
            "/usr/lib/libgtk-layer-shell.so.0",
        ] {
            if let Ok(c) = CString::new(path) {
                candidates.push(c);
            }
        }

        let mut handle: *mut c_void = std::ptr::null_mut();
        for cand in &candidates {
            let h = libc::dlopen(cand.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
            if !h.is_null() {
                handle = h;
                break;
            }
        }
        if handle.is_null() {
            return None;
        }

        macro_rules! load_sym {
            ($name:literal, $ty:ty) => {{
                let sym = libc::dlsym(handle, concat!($name, "\0").as_ptr() as *const c_char);
                if sym.is_null() {
                    return None;
                }
                std::mem::transmute::<*mut c_void, $ty>(sym)
            }};
        }

        macro_rules! load_opt_sym {
            ($name:literal, $ty:ty) => {{
                let sym = libc::dlsym(handle, concat!($name, "\0").as_ptr() as *const c_char);
                if sym.is_null() {
                    None
                } else {
                    Some(std::mem::transmute::<*mut c_void, $ty>(sym))
                }
            }};
        }

        Some(Self {
            is_supported: load_sym!("gtk_layer_is_supported", unsafe extern "C" fn() -> c_int),
            init_for_window: load_sym!(
                "gtk_layer_init_for_window",
                unsafe extern "C" fn(*mut c_void)
            ),
            is_layer_window: load_sym!(
                "gtk_layer_is_layer_window",
                unsafe extern "C" fn(*mut c_void) -> c_int
            ),
            set_layer: load_sym!(
                "gtk_layer_set_layer",
                unsafe extern "C" fn(*mut c_void, c_int)
            ),
            set_anchor: load_sym!(
                "gtk_layer_set_anchor",
                unsafe extern "C" fn(*mut c_void, c_int, c_int)
            ),
            set_margin: load_sym!(
                "gtk_layer_set_margin",
                unsafe extern "C" fn(*mut c_void, c_int, c_int)
            ),
            set_exclusive_zone: load_sym!(
                "gtk_layer_set_exclusive_zone",
                unsafe extern "C" fn(*mut c_void, c_int)
            ),
            set_monitor: load_sym!(
                "gtk_layer_set_monitor",
                unsafe extern "C" fn(*mut c_void, *mut c_void)
            ),
            set_namespace: load_sym!(
                "gtk_layer_set_namespace",
                unsafe extern "C" fn(*mut c_void, *const c_char)
            ),
            set_keyboard_mode: load_opt_sym!(
                "gtk_layer_set_keyboard_mode",
                unsafe extern "C" fn(*mut c_void, c_int)
            ),
            set_keyboard_interactivity: load_opt_sym!(
                "gtk_layer_set_keyboard_interactivity",
                unsafe extern "C" fn(*mut c_void, c_int)
            ),
        })
    }

    fn supported(&self) -> bool {
        unsafe { (self.is_supported)() != 0 }
    }

    fn disable_keyboard(&self, win_ptr: *mut c_void) {
        unsafe {
            if let Some(f) = self.set_keyboard_mode {
                f(win_ptr, KEYBOARD_MODE_NONE);
            } else if let Some(f) = self.set_keyboard_interactivity {
                f(win_ptr, 0);
            }
        }
    }
}

fn find_gdk_monitor(preferred_monitor_id: Option<&str>) -> Option<gdk::Monitor> {
    let display = gdk::Display::default()?;
    let n = display.n_monitors();
    if let Some(wanted) = preferred_monitor_id {
        let mut parts = wanted.rsplitn(3, ':');
        let wanted_y = parts.next().and_then(|s| s.parse::<i32>().ok());
        let wanted_x = parts.next().and_then(|s| s.parse::<i32>().ok());
        if let (Some(wx), Some(wy)) = (wanted_x, wanted_y) {
            for i in 0..n {
                if let Some(mon) = display.monitor(i) {
                    let g = mon.geometry();
                    let scale = mon.scale_factor().max(1);
                    if (g.x() == wx && g.y() == wy)
                        || (g.x() * scale == wx && g.y() * scale == wy)
                    {
                        return Some(mon);
                    }
                }
            }
        }
    }
    display.primary_monitor().or_else(|| display.monitor(0))
}

fn disable_webkit_partial_damage(win: &WebviewWindow) {
    let _ = win.with_webview(|webview| {
        let wv_ptr = webview.inner().as_ptr() as *mut c_void;
        unsafe {
            type GetSettingsFn = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
            type GetAllFeaturesFn = unsafe extern "C" fn() -> *mut c_void;
            type ListLenFn = unsafe extern "C" fn(*mut c_void) -> usize;
            type ListGetFn = unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void;
            type FeatureIdFn = unsafe extern "C" fn(*mut c_void) -> *const c_char;
            type SetFeatureFn = unsafe extern "C" fn(*mut c_void, *mut c_void, c_int);
            type ListUnrefFn = unsafe extern "C" fn(*mut c_void);

            macro_rules! sym {
                ($name:literal, $ty:ty) => {{
                    let p = libc::dlsym(
                        libc::RTLD_DEFAULT,
                        concat!($name, "\0").as_ptr() as *const c_char,
                    );
                    if p.is_null() {
                        return;
                    }
                    std::mem::transmute::<*mut c_void, $ty>(p)
                }};
            }

            let get_settings = sym!("webkit_web_view_get_settings", GetSettingsFn);
            let get_all_features = sym!("webkit_settings_get_all_features", GetAllFeaturesFn);
            let list_len = sym!("webkit_feature_list_get_length", ListLenFn);
            let list_get = sym!("webkit_feature_list_get", ListGetFn);
            let feature_id = sym!("webkit_feature_get_identifier", FeatureIdFn);
            let set_feature = sym!("webkit_settings_set_feature_enabled", SetFeatureFn);
            let list_unref = sym!("webkit_feature_list_unref", ListUnrefFn);

            let settings = get_settings(wv_ptr);
            if settings.is_null() {
                return;
            }
            let list = get_all_features();
            if list.is_null() {
                return;
            }
            let count = list_len(list);
            for i in 0..count {
                let feat = list_get(list, i);
                if feat.is_null() {
                    continue;
                }
                let id_ptr = feature_id(feat);
                if id_ptr.is_null() {
                    continue;
                }
                if matches!(
                    CStr::from_ptr(id_ptr).to_bytes(),
                    b"UseDamagingInformationForCompositing"
                        | b"PropagateDamagingInformation"
                        | b"UnifyDamagedRegions"
                ) {
                    set_feature(settings, feat, 0);
                }
            }
            list_unref(list);
        }
    });
}

fn attach_transparent_clear(win: &WebviewWindow) {
    let Ok(gtk_win) = win.gtk_window() else {
        return;
    };
    gtk_win.set_app_paintable(true);
    gtk_win.connect_draw(|_, cr| {
        let _ = cr.save();
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        cr.set_operator(gtk::cairo::Operator::Source);
        let _ = cr.paint();
        let _ = cr.restore();
        gtk::glib::Propagation::Proceed
    });
}

fn init_layer_surface(
    win: &WebviewWindow,
    namespace: &'static [u8],
    top_left: bool,
    margin_x: i32,
    margin_y: i32,
) -> bool {
    let Some(api) = LayerShellApi::load() else {
        return false;
    };
    if !api.supported() {
        return false;
    }
    let Ok(gtk_win) = win.gtk_window() else {
        return false;
    };
    let ptr = gtk_win.as_ptr() as *mut c_void;
    unsafe {
        if (api.is_layer_window)(ptr) == 0 {
            (api.init_for_window)(ptr);
        }
        (api.set_layer)(ptr, LAYER_OVERLAY);
        if top_left {
            (api.set_anchor)(ptr, EDGE_TOP, 1);
            (api.set_anchor)(ptr, EDGE_LEFT, 1);
            (api.set_anchor)(ptr, EDGE_RIGHT, 0);
            (api.set_anchor)(ptr, EDGE_BOTTOM, 0);
            (api.set_margin)(ptr, EDGE_LEFT, margin_x);
            (api.set_margin)(ptr, EDGE_TOP, margin_y);
        } else {
            (api.set_anchor)(ptr, EDGE_BOTTOM, 1);
            (api.set_anchor)(ptr, EDGE_RIGHT, 1);
            (api.set_anchor)(ptr, EDGE_TOP, 0);
            (api.set_anchor)(ptr, EDGE_LEFT, 0);
            (api.set_margin)(ptr, EDGE_RIGHT, margin_x);
            (api.set_margin)(ptr, EDGE_BOTTOM, margin_y);
        }
        (api.set_exclusive_zone)(ptr, -1);
        api.disable_keyboard(ptr);
        let ns = CStr::from_bytes_with_nul_unchecked(namespace);
        (api.set_namespace)(ptr, ns.as_ptr());
        (api.is_layer_window)(ptr) != 0
    }
}

fn set_layer_margins(win: &WebviewWindow, left: i32, top: i32) {
    let Some(api) = LayerShellApi::load() else {
        return;
    };
    let Ok(gtk_win) = win.gtk_window() else {
        return;
    };
    let ptr = gtk_win.as_ptr() as *mut c_void;
    unsafe {
        if (api.is_layer_window)(ptr) != 0 {
            (api.set_margin)(ptr, EDGE_LEFT, left.max(0));
            (api.set_margin)(ptr, EDGE_TOP, top.max(0));
        }
    }
    gtk_win.queue_resize();
    gtk_win.queue_draw();
}

fn set_layer_size(win: &WebviewWindow, width: i32, height: i32) {
    let Ok(gtk_win) = win.gtk_window() else {
        return;
    };
    let w = width.max(100);
    let h = height.max(24);
    let was_resizable = gtk_win.is_resizable();
    if !was_resizable {
        gtk_win.set_resizable(true);
    }
    gtk_win.set_size_request(w, h);
    gtk_win.resize(1, 1);
    if !was_resizable {
        gtk_win.set_resizable(false);
    }
    gtk_win.queue_draw();
}

fn set_layer_click_through(win: &WebviewWindow, locked: bool) {
    let Ok(gtk_win) = win.gtk_window() else {
        return;
    };
    if locked {
        let empty = gtk::cairo::Region::create();
        gtk_win.input_shape_combine_region(Some(&empty));
        if let Some(gdk_win) = gtk_win.window() {
            gdk_win.input_shape_combine_region(&empty, 0, 0);
        }
    } else {
        gtk_win.input_shape_combine_region(None);
        if let Some(gdk_win) = gtk_win.window() {
            let full = gtk::cairo::Region::create_rectangle(&gtk::cairo::RectangleInt::new(
                0, 0, 16384, 16384,
            ));
            gdk_win.input_shape_combine_region(&full, 0, 0);
        }
    }
    gtk_win.queue_draw();
}

fn set_layer_monitor(win: &WebviewWindow, preferred_monitor_id: Option<&str>) {
    let Some(api) = LayerShellApi::load() else {
        return;
    };
    let Ok(gtk_win) = win.gtk_window() else {
        return;
    };
    let ptr = gtk_win.as_ptr() as *mut c_void;
    let Some(mon) = find_gdk_monitor(preferred_monitor_id) else {
        return;
    };
    let mon_ptr = mon.as_ptr() as *mut c_void;
    unsafe {
        if (api.is_layer_window)(ptr) != 0 {
            (api.set_monitor)(ptr, mon_ptr);
        }
    }
}

fn monitor_logical_size(preferred_monitor_id: Option<&str>) -> Option<(i32, i32)> {
    let mon = find_gdk_monitor(preferred_monitor_id)?;
    let g = mon.geometry();
    Some((g.width(), g.height()))
}

// ── Public Platform Facade ─────────────────────────────────────────────────

pub fn init_process_env() {
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        // Avoids WebKitGTK Wayland transparent-surface frame ghosting on
        // NVIDIA, AMD, and COSMIC compositors.
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
    if std::env::var_os("GTK_OVERLAY_SCROLLING").is_none() {
        // Keep scrollbars visibly painted in WebKitGTK whenever a settings tab
        // overflows instead of auto-hiding them until hover.
        std::env::set_var("GTK_OVERLAY_SCROLLING", "0");
    }
}

pub fn init_floating_windows(app: &AppHandle, preferred_monitor_id: Option<&str>) -> PlatformCaps {
    let overlay_layer_shell = app
        .get_webview_window("overlay")
        .map(|w| {
            disable_webkit_partial_damage(&w);
            attach_transparent_clear(&w);
            let is_ls = init_layer_surface(&w, b"rustwatch-overlay\0", true, 24, 24);
            if is_ls {
                set_layer_monitor(&w, preferred_monitor_id);
            }
            is_ls
        })
        .unwrap_or(false);

    let toast_layer_shell = app
        .get_webview_window("toasts")
        .map(|w| {
            disable_webkit_partial_damage(&w);
            attach_transparent_clear(&w);
            let is_ls = init_layer_surface(&w, b"rustwatch-alerts\0", false, 16, 56);
            if is_ls {
                set_layer_monitor(&w, preferred_monitor_id);
            }
            is_ls
        })
        .unwrap_or(false);

    PlatformCaps {
        overlay_layer_shell,
        toast_layer_shell,
    }
}

pub fn set_overlay_position(app: &AppHandle, caps: PlatformCaps, x: i32, y: i32) {
    if caps.overlay_layer_shell {
        let app_clone = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(overlay) = app_clone.get_webview_window("overlay") {
                set_layer_margins(&overlay, x, y);
            }
        });
        return;
    }
    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.set_position(tauri::Position::Physical(tauri::PhysicalPosition::new(x, y)));
    }
}

pub fn set_overlay_size(
    app: &AppHandle,
    caps: PlatformCaps,
    width: f64,
    height: f64,
    locked: bool,
    use_physical_non_layer: bool,
) {
    if caps.overlay_layer_shell {
        let w = width.round().max(100.0) as i32;
        let h = height.round().max(24.0) as i32;
        let app_clone = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(ov) = app_clone.get_webview_window("overlay") {
                set_layer_size(&ov, w, h);
            }
        });
        return;
    }

    let Some(overlay) = app.get_webview_window("overlay") else {
        return;
    };
    if locked {
        let _ = overlay.set_resizable(true);
    }
    let w = width.max(100.0);
    let h = height.max(24.0);
    if use_physical_non_layer {
        let _ = overlay.set_size(tauri::Size::Physical(tauri::PhysicalSize::new(
            w.round() as u32,
            h.round() as u32,
        )));
    } else {
        let _ = overlay.set_size(tauri::Size::Logical(tauri::LogicalSize::new(w, h)));
    }
    if locked {
        let _ = overlay.set_resizable(false);
    }
}

pub fn sync_overlay_window(app: &AppHandle, caps: PlatformCaps, visible: bool, locked: bool) {
    let Some(overlay) = app.get_webview_window("overlay") else {
        return;
    };
    let _ = overlay.set_resizable(!locked);
    if visible {
        let _ = overlay.set_always_on_top(true);
        let _ = overlay.set_visible_on_all_workspaces(true);
        let _ = overlay.show();

        if caps.overlay_layer_shell {
            let app_now = app.clone();
            let _ = app.run_on_main_thread(move || {
                if let Some(ov) = app_now.get_webview_window("overlay") {
                    set_layer_click_through(&ov, locked);
                }
            });
            let app_later = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(120)).await;
                let app_cb = app_later.clone();
                let _ = app_later.run_on_main_thread(move || {
                    if let Some(ov) = app_cb.get_webview_window("overlay") {
                        if ov.is_visible().unwrap_or(false) {
                            set_layer_click_through(&ov, locked);
                        }
                    }
                });
            });
            return;
        }

        // On Linux GTK3/X11, `set_ignore_cursor_events(true)` panics before the
        // GdkWindow is realized; defer briefly until after `show()`.
        let overlay_clone = overlay.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            if overlay_clone.is_visible().unwrap_or(false) {
                let _ = overlay_clone.set_always_on_top(true);
                let _ = overlay_clone.set_visible_on_all_workspaces(true);
                let _ = overlay_clone.set_ignore_cursor_events(locked);
            }
        });
    } else {
        if caps.overlay_layer_shell {
            let app_now = app.clone();
            let _ = app.run_on_main_thread(move || {
                if let Some(ov) = app_now.get_webview_window("overlay") {
                    set_layer_click_through(&ov, false);
                }
            });
        }
        let _ = overlay.set_ignore_cursor_events(false);
        let _ = overlay.hide();
    }
}

pub fn set_overlay_monitor(
    app: &AppHandle,
    caps: PlatformCaps,
    monitor_id: &str,
    x: i32,
    y: i32,
) {
    if caps.overlay_layer_shell {
        let app_clone = app.clone();
        let mon_id = monitor_id.to_string();
        let _ = app.run_on_main_thread(move || {
            if let Some(overlay) = app_clone.get_webview_window("overlay") {
                set_layer_monitor(&overlay, Some(&mon_id));
                set_layer_margins(&overlay, x, y);
            }
        });
        return;
    }
    set_overlay_position(app, caps, x, y);
}

pub async fn move_overlay_by(
    app: &AppHandle,
    caps: PlatformCaps,
    preferred_monitor_id: Option<String>,
    cur_x: i32,
    cur_y: i32,
    win_w: i32,
    win_h: i32,
    dx: i32,
    dy: i32,
) -> Option<(i32, i32)> {
    if !caps.overlay_layer_shell {
        return None;
    }
    let app_clone = app.clone();
    let (tx, rx) = tokio::sync::oneshot::channel::<Option<(i32, i32)>>();
    let _ = app.run_on_main_thread(move || {
        let moved = app_clone.get_webview_window("overlay").map(|overlay| {
            let (max_x, max_y) = monitor_logical_size(preferred_monitor_id.as_deref())
                .map(|(mw, mh)| ((mw - win_w).max(0), (mh - win_h).max(0)))
                .unwrap_or((3840, 2160));
            let next_x = (cur_x + dx).clamp(0, max_x);
            let next_y = (cur_y + dy).clamp(0, max_y);
            set_layer_margins(&overlay, next_x, next_y);
            (next_x, next_y)
        });
        let _ = tx.send(moved);
    });
    rx.await.ok().flatten()
}

pub async fn set_overlay_position_pct(
    app: &AppHandle,
    caps: PlatformCaps,
    preferred_monitor_id: Option<String>,
    monitors: Vec<MonitorInfo>,
    ow: i32,
    oh: i32,
    x_pct: f32,
    y_pct: f32,
) -> (i32, i32) {
    if caps.overlay_layer_shell {
        let app_clone = app.clone();
        let mon_id = preferred_monitor_id.clone();
        let mons = monitors.clone();
        let (tx, rx) = tokio::sync::oneshot::channel::<(i32, i32)>();
        let _ = app.run_on_main_thread(move || {
            let (mw, mh) = monitor_logical_size(mon_id.as_deref()).unwrap_or_else(|| {
                let (_, _, w, h) = active_monitor_bounds(&mons, mon_id.as_deref());
                (w, h)
            });
            let next_x = 12 + (((mw - ow - 24).max(0) as f32) * x_pct).round() as i32;
            let next_y = 12 + (((mh - oh - 24).max(0) as f32) * y_pct).round() as i32;
            if let Some(overlay) = app_clone.get_webview_window("overlay") {
                set_layer_margins(&overlay, next_x, next_y);
            }
            let _ = tx.send((next_x, next_y));
        });
        if let Ok(pos) = rx.await {
            return pos;
        }
    }

    let (mx, my, mw, mh) = active_monitor_bounds(&monitors, preferred_monitor_id.as_deref());
    let next_x = mx + 12 + (((mw - ow - 24).max(0) as f32) * x_pct).round() as i32;
    let next_y = my + 12 + (((mh - oh - 24).max(0) as f32) * y_pct).round() as i32;
    set_overlay_position(app, caps, next_x, next_y);
    (next_x, next_y)
}

fn set_layer_corner_anchors(win: &WebviewWindow, corner: ToastCorner) {
    let Some(api) = LayerShellApi::load() else {
        return;
    };
    let Ok(gtk_win) = win.gtk_window() else {
        return;
    };
    let ptr = gtk_win.as_ptr() as *mut c_void;
    let (top, bottom, left, right) = match corner {
        ToastCorner::TopLeft => (1, 0, 1, 0),
        ToastCorner::TopRight => (1, 0, 0, 1),
        ToastCorner::BottomLeft => (0, 1, 1, 0),
        ToastCorner::BottomRight => (0, 1, 0, 1),
    };
    unsafe {
        if (api.is_layer_window)(ptr) != 0 {
            (api.set_anchor)(ptr, EDGE_TOP, top);
            (api.set_anchor)(ptr, EDGE_BOTTOM, bottom);
            (api.set_anchor)(ptr, EDGE_LEFT, left);
            (api.set_anchor)(ptr, EDGE_RIGHT, right);
            (api.set_margin)(ptr, EDGE_TOP, if top == 1 { 24 } else { 0 });
            (api.set_margin)(ptr, EDGE_BOTTOM, if bottom == 1 { 56 } else { 0 });
            (api.set_margin)(ptr, EDGE_LEFT, if left == 1 { 16 } else { 0 });
            (api.set_margin)(ptr, EDGE_RIGHT, if right == 1 { 16 } else { 0 });
        }
    }
    gtk_win.queue_resize();
}

pub fn position_toast_window(
    app: &AppHandle,
    caps: PlatformCaps,
    preferred_monitor_id: Option<&str>,
    logical_w: f64,
    logical_h: f64,
    corner: ToastCorner,
) {
    if caps.toast_layer_shell {
        let app_clone = app.clone();
        let mon_id = preferred_monitor_id.map(|s| s.to_string());
        let w = logical_w.round() as i32;
        let h = logical_h.round() as i32;
        let _ = app.run_on_main_thread(move || {
            if let Some(toast_win) = app_clone.get_webview_window("toasts") {
                set_layer_monitor(&toast_win, mon_id.as_deref());
                set_layer_corner_anchors(&toast_win, corner);
                set_layer_size(&toast_win, w, h);
            }
        });
        return;
    }
    position_toast_window_standard(app, preferred_monitor_id, logical_w, logical_h, corner);
}

pub fn set_toast_click_through(app: &AppHandle, caps: PlatformCaps, click_through: bool) {
    let Some(toast_win) = app.get_webview_window("toasts") else {
        return;
    };
    if caps.toast_layer_shell {
        let app_now = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(tw) = app_now.get_webview_window("toasts") {
                set_layer_click_through(&tw, click_through);
            }
        });
        let app_later = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            let app_cb = app_later.clone();
            let _ = app_later.run_on_main_thread(move || {
                if let Some(tw) = app_cb.get_webview_window("toasts") {
                    if tw.is_visible().unwrap_or(false) {
                        set_layer_click_through(&tw, click_through);
                    }
                }
            });
        });
        return;
    }

    let win_clone = toast_win.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(120)).await;
        if win_clone.is_visible().unwrap_or(false) {
            let _ = win_clone.set_ignore_cursor_events(click_through);
        }
    });
}

fn strip_appimage_env(cmd: &mut Command) {
    let appdir = std::env::var("APPDIR").ok();
    let sanitize_colon_list = |var_name: &str| -> Option<String> {
        let val = std::env::var(var_name).ok()?;
        let cleaned: Vec<&str> = val
            .split(':')
            .filter(|seg| {
                !seg.is_empty()
                    && !seg.contains("/.mount_")
                    && appdir
                        .as_deref()
                        .map(|dir| !seg.starts_with(dir))
                        .unwrap_or(true)
            })
            .collect();
        if cleaned.is_empty() {
            None
        } else {
            Some(cleaned.join(":"))
        }
    };

    let clean_path = sanitize_colon_list("PATH");
    let clean_xdg_data_dirs = sanitize_colon_list("XDG_DATA_DIRS");

    for var in [
        "LD_LIBRARY_PATH",
        "LD_PRELOAD",
        "APPIMAGE",
        "APPDIR",
        "ARGV0",
        "OWD",
        "GIO_MODULE_DIR",
        "GSETTINGS_SCHEMA_DIR",
        "GTK_PATH",
        "GTK_EXE_PREFIX",
        "GTK_DATA_PREFIX",
        "GTK_IM_MODULE_FILE",
        "GDK_PIXBUF_MODULE_FILE",
        "QT_PLUGIN_PATH",
        "QML2_IMPORT_PATH",
        "PYTHONPATH",
        "PYTHONHOME",
    ] {
        cmd.env_remove(var);
    }
    if let Some(ref p) = clean_path {
        cmd.env("PATH", p);
    }
    if let Some(ref dirs) = clean_xdg_data_dirs {
        cmd.env("XDG_DATA_DIRS", dirs);
    } else {
        cmd.env_remove("XDG_DATA_DIRS");
    }
}

pub fn current_persistent_exec_path() -> Option<String> {
    if let Ok(appimage) = std::env::var("APPIMAGE") {
        let trimmed = appimage.trim();
        if !trimmed.is_empty() && Path::new(trimmed).exists() {
            let p = std::fs::canonicalize(trimmed).unwrap_or_else(|_| trimmed.into());
            return p.to_str().map(|s| s.to_string());
        }
    }
    let exe = std::env::current_exe().ok()?;
    let p = std::fs::canonicalize(&exe).unwrap_or(exe);
    p.to_str().map(|s| s.to_string())
}

pub fn wait_for_pid_exit(pid: u32) {
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        let alive = unsafe { libc::kill(pid as libc::pid_t, 0) == 0 };
        if !alive {
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

pub fn spawn_replacement_instance(exec_path: &str, current_pid: u32) -> Result<(), String> {
    let mut cmd = Command::new(exec_path);
    cmd.arg(format!("--wait-pid={current_pid}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    strip_appimage_env(&mut cmd);
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not launch opened build: {e}"))
}

pub fn open_external_url(app: &AppHandle, url: &str) -> Result<(), String> {
    let try_spawn = |bin: &str, args: &[&str]| -> bool {
        let mut cmd = Command::new(bin);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        strip_appimage_env(&mut cmd);
        cmd.spawn().is_ok()
    };

    if Path::new("/usr/bin/xdg-open").exists() && try_spawn("/usr/bin/xdg-open", &[url]) {
        return Ok(());
    }
    if try_spawn("xdg-open", &[url]) {
        return Ok(());
    }
    if Path::new("/usr/bin/gio").exists() && try_spawn("/usr/bin/gio", &["open", url]) {
        return Ok(());
    }

    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| format!("Could not open browser: {e}"))
}

fn autostart_desktop_path() -> Option<std::path::PathBuf> {
    dirs::config_dir().map(|dir| dir.join("autostart").join("net.rustwatch.desktop.desktop"))
}

/// Resolves the persistent executable path for autostart.
/// Inside an AppImage, `std::env::current_exe()` points to a temporary FUSE
/// mount under `/tmp/.mount_*` that disappears on reboot; `$APPIMAGE` holds
/// the real persistent AppImage path on disk.
fn persistent_exec_path() -> Result<String, String> {
    if let Ok(appimage) = std::env::var("APPIMAGE") {
        let trimmed = appimage.trim();
        if !trimmed.is_empty() && Path::new(trimmed).exists() {
            return Ok(trimmed.to_string());
        }
    }
    std::env::current_exe()
        .map_err(|e| format!("Could not resolve executable path: {e}"))?
        .to_str()
        .map(|s| s.to_string())
        .ok_or_else(|| "Executable path contains invalid UTF-8".to_string())
}

fn escape_desktop_exec(path: &str) -> String {
    let escaped = path
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('$', "\\$")
        .replace('`', "\\`");
    format!("\"{escaped}\" --autostart")
}

pub fn is_autostart_enabled() -> bool {
    autostart_desktop_path()
        .map(|p| p.is_file())
        .unwrap_or(false)
}

pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    let path = autostart_desktop_path()
        .ok_or_else(|| "Could not locate XDG autostart directory".to_string())?;
    if !enabled {
        if path.exists() {
            std::fs::remove_file(&path)
                .map_err(|e| format!("Could not remove autostart entry: {e}"))?;
        }
        return Ok(());
    }
    let exec_path = persistent_exec_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create autostart directory: {e}"))?;
    }
    let exec_line = escape_desktop_exec(&exec_path);
    let content = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name=RustWatch Desktop\n\
         Comment=RustWatch Desktop companion for tracker alerts, overlays, and raid alarms\n\
         Exec={exec_line}\n\
         Icon=rustwatch-desktop\n\
         Terminal=false\n\
         StartupNotify=false\n\
         X-GNOME-Autostart-enabled=true\n"
    );
    std::fs::write(&path, content)
        .map_err(|e| format!("Could not write autostart entry: {e}"))?;
    Ok(())
}
