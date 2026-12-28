//! Optional runtime integration with Wayland's `zwlr_layer_shell_v1` protocol
//! via `libgtk-layer-shell.so.0`.
//!
//! On Wayland compositors that implement `wlr-layer-shell` (such as Pop!_OS
//! COSMIC, KDE Plasma, Hyprland, and Sway), regular `xdg_toplevel` windows
//! cannot pin themselves `alwaysOnTop` over games or position themselves
//! programmatically. Converting the overlay and toast windows into
//! `Layer::Overlay` surfaces pins them above fullscreen games without stealing
//! keyboard focus.
//!
//! Loading `libgtk-layer-shell.so.0` dynamically via `dlopen` keeps the binary
//! portable across X11, GNOME Wayland, and Linux distributions where
//! `libgtk-layer-shell0` is not installed.

use gdk::prelude::MonitorExt;
use gtk::glib::object::ObjectType;
use gtk::prelude::{GtkWindowExt, WidgetExt};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::OnceLock;
use tauri::WebviewWindow;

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

/// Disables WebKitGTK 2.42+'s `UseDamagingInformationForCompositing` feature
/// on transparent webviews so every frame repaints cleanly without leaving
/// semi-transparent previous-frame ghosts on Wayland compositors.
/// Must be called on the GTK main thread.
pub fn disable_webkit_partial_damage(win: &WebviewWindow) {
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

/// Returns `true` when running on WebKitGTK `< 2.52` (such as `2.50.x` bundled
/// in Debian 12 / Ubuntu 22.04 AppImages), where semi-transparent CSS
/// backgrounds inside transparent windows smear previous frames in WebKit's
/// internal backing store. In that case we paint an opaque `#080808` interior
/// and apply translucency at the GTK/Wayland compositor level via `set_opacity`.
pub fn needs_window_opacity_workaround() -> bool {
    unsafe {
        type VersionFn = unsafe extern "C" fn() -> u32;
        let maj_sym = libc::dlsym(libc::RTLD_DEFAULT, c"webkit_get_major_version".as_ptr());
        let min_sym = libc::dlsym(libc::RTLD_DEFAULT, c"webkit_get_minor_version".as_ptr());
        if maj_sym.is_null() || min_sym.is_null() {
            return std::env::var_os("APPIMAGE").is_some();
        }
        let get_major: VersionFn = std::mem::transmute(maj_sym);
        let get_minor: VersionFn = std::mem::transmute(min_sym);
        let major = get_major();
        let minor = get_minor();
        major < 2 || (major == 2 && minor < 52)
    }
}

/// Sets compositor-level window opacity on a GTK3 window.
/// Must be called on the GTK main thread.
pub fn set_window_opacity(win: &WebviewWindow, opacity: f64) {
    let Ok(gtk_win) = win.gtk_window() else {
        return;
    };
    gtk_win.set_opacity(opacity.clamp(0.2, 1.0));
}

/// Clears the GTK3/Wayland RGBA backing surface to full transparency on every
/// frame before WebKitGTK paints its child DOM, preventing semi-transparent
/// previous-frame ghosting when elements change or hide.
/// Must be called on the GTK main thread.
pub fn attach_transparent_clear(win: &WebviewWindow) {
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

/// Converts the hidden overlay window into a Wayland `Layer::Overlay` surface.
/// Must be called on the GTK main thread before the window is first shown.
pub fn init_overlay(win: &WebviewWindow) -> bool {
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
        (api.set_anchor)(ptr, EDGE_TOP, 1);
        (api.set_anchor)(ptr, EDGE_LEFT, 1);
        (api.set_anchor)(ptr, EDGE_RIGHT, 0);
        (api.set_anchor)(ptr, EDGE_BOTTOM, 0);
        (api.set_margin)(ptr, EDGE_LEFT, 24);
        (api.set_margin)(ptr, EDGE_TOP, 24);
        (api.set_exclusive_zone)(ptr, -1);
        api.disable_keyboard(ptr);
        let ns = CStr::from_bytes_with_nul_unchecked(b"rustwatch-overlay\0");
        (api.set_namespace)(ptr, ns.as_ptr());
        (api.is_layer_window)(ptr) != 0
    }
}

/// Converts the hidden floating toast window into a bottom-right `Layer::Overlay` surface.
/// Must be called on the GTK main thread before the window is first shown.
pub fn init_toasts(win: &WebviewWindow) -> bool {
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
        (api.set_anchor)(ptr, EDGE_BOTTOM, 1);
        (api.set_anchor)(ptr, EDGE_RIGHT, 1);
        (api.set_anchor)(ptr, EDGE_TOP, 0);
        (api.set_anchor)(ptr, EDGE_LEFT, 0);
        (api.set_margin)(ptr, EDGE_RIGHT, 16);
        (api.set_margin)(ptr, EDGE_BOTTOM, 56);
        (api.set_exclusive_zone)(ptr, -1);
        api.disable_keyboard(ptr);
        let ns = CStr::from_bytes_with_nul_unchecked(b"rustwatch-alerts\0");
        (api.set_namespace)(ptr, ns.as_ptr());
        (api.is_layer_window)(ptr) != 0
    }
}

/// Updates the top-left margins of a layer-shell overlay window.
/// Must be called on the GTK main thread.
pub fn set_overlay_margins(win: &WebviewWindow, left: i32, top: i32) {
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

/// Resizes a layer-shell surface using `set_size_request` + `resize(1, 1)`,
/// which forces GTK3/Wayland to renegotiate exact surface bounds immediately.
/// Must be called on the GTK main thread.
pub fn set_layer_size(win: &WebviewWindow, width: i32, height: i32) {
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

/// Applies or clears pointer click-through on a Wayland GTK3 layer surface,
/// explicitly committing a fresh input region on both the widget and GDK window.
/// Must be called on the GTK main thread.
pub fn set_click_through(win: &WebviewWindow, locked: bool) {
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

/// Binds a layer-shell window to the selected GDK monitor.
/// Must be called on the GTK main thread.
pub fn set_window_monitor(win: &WebviewWindow, preferred_monitor_id: Option<&str>) {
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

/// Logical dimensions of the active GDK monitor for clamping overlay drag margins.
/// Must be called on the GTK main thread.
pub fn monitor_logical_size(preferred_monitor_id: Option<&str>) -> Option<(i32, i32)> {
    let mon = find_gdk_monitor(preferred_monitor_id)?;
    let g = mon.geometry();
    Some((g.width(), g.height()))
}
