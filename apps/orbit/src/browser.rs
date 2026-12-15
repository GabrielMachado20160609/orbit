use crate::links::normalize_web_url;

/// Maximum number of navigation entries kept in the in-memory browser history.
pub const MAX_BROWSER_HISTORY: usize = 100;

/// Events emitted asynchronously by the native WebView window back to the Orbit UI.
#[cfg_attr(
    not(all(feature = "browser", any(target_os = "windows", target_os = "linux"))),
    allow(dead_code)
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserEvent {
    /// The WebView navigated to a new URL (e.g. user clicked a link inside the page).
    UrlChanged(String),
    /// The WebView document title changed.
    TitleChanged(String),
    /// The user closed/hid the native WebView window.
    WindowHidden,
    /// The native WebView window was shown/focused.
    WindowShown,
    /// Non-fatal error reported by the native WebView backend.
    Error(String),
}

/// Platform-independent browser panel state, URL normalization and session history.
///
/// Always compiled on every target (Linux, Windows, macOS) even when the `browser` Cargo
/// feature is disabled so the panel UI and unit tests work identically everywhere.
#[derive(Debug, Clone)]
pub struct BrowserState {
    pub address_input: String,
    current_url: Option<String>,
    page_title: Option<String>,
    history: Vec<String>,
    history_index: Option<usize>,
    native_window_visible: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
}

impl Default for BrowserState {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowserState {
    pub fn new() -> Self {
        Self {
            address_input: String::new(),
            current_url: None,
            page_title: None,
            history: Vec::new(),
            history_index: None,
            native_window_visible: false,
            error: None,
            notice: None,
        }
    }

    /// Returns `true` when this binary was compiled with the native WebView backend enabled.
    pub const fn has_native_backend() -> bool {
        cfg!(all(
            feature = "browser",
            any(target_os = "windows", target_os = "linux")
        ))
    }

    pub fn current_url(&self) -> Option<&str> {
        self.current_url.as_deref()
    }

    pub fn page_title(&self) -> Option<&str> {
        self.page_title.as_deref()
    }

    pub fn is_native_window_visible(&self) -> bool {
        self.native_window_visible
    }

    pub fn set_native_window_visible(&mut self, visible: bool) {
        self.native_window_visible = visible;
    }

    #[cfg(test)]
    pub fn history(&self) -> &[String] {
        &self.history
    }

    #[cfg(test)]
    pub fn history_index(&self) -> Option<usize> {
        self.history_index
    }

    pub fn can_go_back(&self) -> bool {
        self.history_index.is_some_and(|idx| idx > 0)
    }

    pub fn can_go_forward(&self) -> bool {
        self.history_index
            .is_some_and(|idx| idx + 1 < self.history.len())
    }

    /// Normalize and validate a user-entered address for the browser.
    pub fn normalize_url(raw: &str) -> Result<String, String> {
        normalize_web_url(raw)
    }

    /// Navigate to a user-provided URL, updating `current_url`, `address_input`, and history.
    pub fn navigate(&mut self, raw_url: &str) -> Result<String, String> {
        let normalized = Self::normalize_url(raw_url)?;
        self.push_history_url(&normalized);
        self.current_url = Some(normalized.clone());
        self.address_input = normalized.clone();
        self.page_title = None;
        self.error = None;
        Ok(normalized)
    }

    /// Navigate back one step in session history, returning the target URL if available.
    pub fn go_back(&mut self) -> Option<String> {
        let idx = self.history_index?;
        if idx == 0 {
            return None;
        }
        let next_idx = idx - 1;
        let url = self.history.get(next_idx)?.clone();
        self.history_index = Some(next_idx);
        self.current_url = Some(url.clone());
        self.address_input = url.clone();
        self.page_title = None;
        self.error = None;
        Some(url)
    }

    /// Navigate forward one step in session history, returning the target URL if available.
    pub fn go_forward(&mut self) -> Option<String> {
        let idx = self.history_index?;
        let next_idx = idx + 1;
        let url = self.history.get(next_idx)?.clone();
        self.history_index = Some(next_idx);
        self.current_url = Some(url.clone());
        self.address_input = url.clone();
        self.page_title = None;
        self.error = None;
        Some(url)
    }

    /// Jump directly to a history entry by index, returning its URL if valid.
    pub fn jump_to_history(&mut self, index: usize) -> Option<String> {
        let url = self.history.get(index)?.clone();
        self.history_index = Some(index);
        self.current_url = Some(url.clone());
        self.address_input = url.clone();
        self.page_title = None;
        self.error = None;
        Some(url)
    }

    /// Record a navigation initiated inside the WebView (e.g. clicking an anchor tag).
    /// Non-HTTP(S) URLs such as `about:blank` are ignored so the address bar stays clean.
    pub fn record_webview_navigation(&mut self, raw_url: &str) {
        let trimmed = raw_url.trim();
        let lower = trimmed.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) {
            return;
        }
        if self.current_url.as_deref() == Some(trimmed) {
            return;
        }
        self.push_history_url(trimmed);
        self.current_url = Some(trimmed.to_string());
        self.address_input = trimmed.to_string();
        self.error = None;
    }

    /// Apply an asynchronous event emitted by the native WebView backend.
    pub fn apply_event(&mut self, event: BrowserEvent) {
        match event {
            BrowserEvent::UrlChanged(url) => self.record_webview_navigation(&url),
            BrowserEvent::TitleChanged(title) => {
                let trimmed = title.trim();
                self.page_title = if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                };
            }
            BrowserEvent::WindowHidden => {
                self.native_window_visible = false;
            }
            BrowserEvent::WindowShown => {
                self.native_window_visible = true;
            }
            BrowserEvent::Error(err) => {
                self.error = Some(err);
            }
        }
    }

    /// Returns history entries ordered most-recent-first as `(index, url, is_current)`.
    pub fn recent_history(&self) -> Vec<(usize, &str, bool)> {
        self.history
            .iter()
            .enumerate()
            .rev()
            .map(|(idx, url)| (idx, url.as_str(), self.history_index == Some(idx)))
            .collect()
    }

    fn push_history_url(&mut self, url: &str) {
        if let Some(idx) = self.history_index {
            if self.history.get(idx).map(String::as_str) == Some(url) {
                return;
            }
            self.history.truncate(idx + 1);
        } else {
            self.history.clear();
        }

        self.history.push(url.to_string());

        if self.history.len() > MAX_BROWSER_HISTORY {
            let overflow = self.history.len() - MAX_BROWSER_HISTORY;
            self.history.drain(0..overflow);
        }

        self.history_index = self.history.len().checked_sub(1);
    }
}

/// Whether the WebView2 runtime the integrated browser needs is present on this machine.
#[cfg_attr(
    not(all(feature = "browser", any(target_os = "windows", target_os = "linux"))),
    allow(dead_code)
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebViewRuntime {
    Installed,
    Missing,
    /// Build without the integrated browser (Linux, macOS, or Windows without `browser`).
    NotApplicable,
}

/// Where a link should open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserRoute {
    /// The integrated WebView2 window.
    Integrated,
    /// The system browser, which is the normal path for builds without WebView2.
    System,
    /// The integrated browser was expected but can't be used here. Open in the system
    /// browser; `notify` is `true` only the first time, so the notice stays discreet.
    SystemFallback { notify: bool },
}

/// Discreet notice shown once when WebView2 is not installed.
pub const WEBVIEW2_MISSING_NOTICE: &str =
    "WebView2 não está instalado. Os links abrem no navegador do sistema.";

/// Arguments for the WebView2 runtime. The first part repeats wry's defaults (setting our own
/// replaces them); the second turns on single sign-on with the Windows account, the same
/// sign-in Edge uses, so a work device signed in to Microsoft passes company sign-in pages.
#[cfg_attr(
    not(all(feature = "browser", any(target_os = "windows", target_os = "linux"))),
    allow(dead_code)
)]
#[cfg_attr(not(all(feature = "browser", target_os = "windows")), allow(dead_code))]
pub const WEBVIEW2_BROWSER_ARGS: &str =
    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
     --enable-features=msSingleSignOnOSForPrimaryAccountIsShared";

/// What the integrated browser does when a page asks for a new window (`window.open`,
/// `target=_blank`). Sign-in pages such as Microsoft's open a pop-up and wait for it.
#[cfg_attr(
    not(all(feature = "browser", any(target_os = "windows", target_os = "linux"))),
    allow(dead_code)
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupAction {
    /// WebView2 opens its own pop-up in the same session, so the page that opened it
    /// still receives the result of the sign-in.
    Allow,
    /// Not a web page (mailto:, app schemes): ignored, as before.
    Deny,
}

/// Pure decision for a new-window request, tested on every platform.
#[cfg_attr(
    not(all(feature = "browser", any(target_os = "windows", target_os = "linux"))),
    allow(dead_code)
)]
pub fn popup_action(url: &str) -> PopupAction {
    let lower = url.trim().to_ascii_lowercase();
    let web = lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.is_empty()
        || lower == "about:blank";
    if web {
        PopupAction::Allow
    } else {
        PopupAction::Deny
    }
}

/// Pure routing decision, kept separate from the Windows backend so it is tested everywhere.
pub fn choose_browser_route(
    native_backend: bool,
    runtime: WebViewRuntime,
    integrated_failed: bool,
    fallback_notified: bool,
) -> BrowserRoute {
    if !native_backend || runtime == WebViewRuntime::NotApplicable {
        return BrowserRoute::System;
    }
    if integrated_failed || runtime == WebViewRuntime::Missing {
        return BrowserRoute::SystemFallback {
            notify: !fallback_notified,
        };
    }
    BrowserRoute::Integrated
}

/// Session memory for the fallback: the runtime probe runs once, and once the integrated
/// window fails to start, later links go straight to the system browser instead of waiting
/// for WebView2 again.
#[derive(Debug, Clone, Default)]
pub struct BrowserFallback {
    runtime: Option<WebViewRuntime>,
    integrated_failed: bool,
    notified: bool,
}

impl BrowserFallback {
    pub fn route(
        &mut self,
        native_backend: bool,
        probe: impl FnOnce() -> WebViewRuntime,
    ) -> BrowserRoute {
        let runtime = *self.runtime.get_or_insert_with(probe);
        let route = choose_browser_route(
            native_backend,
            runtime,
            self.integrated_failed,
            self.notified,
        );
        if let BrowserRoute::SystemFallback { notify: true } = route {
            self.notified = true;
        }
        route
    }

    /// The integrated window failed to start. The caller shows its own message for this
    /// failure, so no second notice follows.
    pub fn mark_integrated_failed(&mut self) {
        self.integrated_failed = true;
        self.notified = true;
    }

    /// `true` while the integrated browser is still the expected path (before the probe runs
    /// it is assumed to be available).
    pub fn integrated_enabled(&self, native_backend: bool) -> bool {
        native_backend
            && !self.integrated_failed
            && !matches!(
                self.runtime,
                Some(WebViewRuntime::Missing | WebViewRuntime::NotApplicable)
            )
    }
}

/// Native WebView controller (Windows `wry` WebView2 when `feature = "browser"` is active;
/// no-op fallback stub on other targets or builds without the feature).
///
/// The page is drawn inside the Orbit window: a WebView2 child of the main window placed over
/// the browser tab's viewport. If the child can't be created (no parent handle yet, or WebView2
/// refuses), the older separate `tao` window is used instead.
pub struct NativeBrowser {
    #[cfg(all(feature = "browser", target_os = "windows"))]
    embedded: embedded_windows::EmbeddedBrowser,
    #[cfg(all(feature = "browser", any(target_os = "windows", target_os = "linux")))]
    inner: native_windows::WindowsBrowser,
    #[cfg(not(all(feature = "browser", any(target_os = "windows", target_os = "linux"))))]
    _stub: (),
    fallback: BrowserFallback,
}

impl Default for NativeBrowser {
    fn default() -> Self {
        Self::new()
    }
}

impl NativeBrowser {
    pub fn new() -> Self {
        Self {
            #[cfg(all(feature = "browser", target_os = "windows"))]
            embedded: embedded_windows::EmbeddedBrowser::default(),
            #[cfg(all(feature = "browser", any(target_os = "windows", target_os = "linux")))]
            inner: native_windows::WindowsBrowser::new(),
            #[cfg(not(all(
                feature = "browser",
                any(target_os = "windows", target_os = "linux")
            )))]
            _stub: (),
            fallback: BrowserFallback::default(),
        }
    }

    /// Checks once whether the WebView runtime (WebView2 on Windows, WebKitGTK on Linux) is
    /// installed.
    fn probe_runtime() -> WebViewRuntime {
        #[cfg(all(feature = "browser", any(target_os = "windows", target_os = "linux")))]
        {
            match wry::webview_version() {
                Ok(_) => WebViewRuntime::Installed,
                Err(_) => WebViewRuntime::Missing,
            }
        }
        #[cfg(not(all(feature = "browser", any(target_os = "windows", target_os = "linux"))))]
        {
            WebViewRuntime::NotApplicable
        }
    }

    /// Decides where the next link opens (integrated window or system browser).
    pub fn route(&mut self) -> BrowserRoute {
        self.fallback
            .route(BrowserState::has_native_backend(), Self::probe_runtime)
    }

    /// Remembers that the integrated window failed to start, for the rest of the session.
    pub fn mark_integrated_failed(&mut self) {
        self.fallback.mark_integrated_failed();
    }

    /// `true` while links are expected to open in the integrated window.
    pub fn integrated_enabled(&self) -> bool {
        self.fallback
            .integrated_enabled(BrowserState::has_native_backend())
    }

    /// Main Orbit window (`HWND`) that hosts the embedded WebView (Windows only).
    pub fn set_parent_window(&mut self, hwnd: Option<isize>) {
        #[cfg(all(feature = "browser", target_os = "windows"))]
        {
            self.embedded.set_parent(hwnd);
        }
        #[cfg(not(all(feature = "browser", target_os = "windows")))]
        {
            let _ = hwnd;
        }
    }

    /// `true` once the page lives inside the Orbit window (not in a separate window).
    pub fn is_embedded(&self) -> bool {
        #[cfg(all(feature = "browser", target_os = "windows"))]
        {
            self.embedded.is_created()
        }
        #[cfg(not(all(feature = "browser", target_os = "windows")))]
        {
            false
        }
    }

    /// Area of the browser tab (logical pixels of the main window) where the page is drawn.
    pub fn set_viewport(&mut self, viewport: Viewport) {
        #[cfg(all(feature = "browser", target_os = "windows"))]
        {
            self.embedded.set_viewport(viewport);
        }
        #[cfg(not(all(feature = "browser", target_os = "windows")))]
        {
            let _ = viewport;
        }
    }

    /// Shows the embedded page only while its tab is on screen and nothing covers it (the
    /// WebView is a native child window, so it would draw over Orbit's own overlays).
    pub fn set_embedded_visible(&mut self, visible: bool) {
        #[cfg(all(feature = "browser", target_os = "windows"))]
        {
            self.embedded.set_visible(visible);
        }
        #[cfg(not(all(feature = "browser", target_os = "windows")))]
        {
            let _ = visible;
        }
    }

    /// Gives keyboard focus back to Orbit after the user clicks outside the embedded page.
    pub fn focus_orbit(&self) {
        #[cfg(all(feature = "browser", target_os = "windows"))]
        {
            self.embedded.focus_parent();
        }
    }

    /// Open (or focus) the WebView and load `url`.
    pub fn open_or_navigate(&mut self, url: &str) -> Result<(), String> {
        #[cfg(all(feature = "browser", any(target_os = "windows", target_os = "linux")))]
        {
            #[cfg(all(feature = "browser", target_os = "windows"))]
            if self.embedded.is_created() || self.embedded.can_create() {
                // A pagina embutida usa a mesma fila de eventos da janela separada.
                let events = self.inner.events();
                match self.embedded.open_or_navigate(url, &events) {
                    Ok(()) => return Ok(()),
                    // Sem o WebView filho, a janela separada de antes ainda funciona.
                    Err(_) if !self.embedded.is_created() => {}
                    Err(err) => return Err(err),
                }
            }
            self.inner.open_or_navigate(url)
        }
        #[cfg(not(all(feature = "browser", any(target_os = "windows", target_os = "linux"))))]
        {
            let _ = url;
            Err(crate::i18n::tr("Navegador integrado indisponível neste build").to_string())
        }
    }

    /// Reload the active page.
    pub fn reload(&self) -> Result<(), String> {
        #[cfg(all(feature = "browser", any(target_os = "windows", target_os = "linux")))]
        {
            #[cfg(all(feature = "browser", target_os = "windows"))]
            if self.embedded.is_created() {
                return self.embedded.reload();
            }
            self.inner.reload()
        }
        #[cfg(not(all(feature = "browser", any(target_os = "windows", target_os = "linux"))))]
        {
            Err(crate::i18n::tr("Navegador integrado indisponível neste build").to_string())
        }
    }

    /// Bring the native WebView window to the front if it has been created.
    pub fn show(&self) -> Result<(), String> {
        #[cfg(all(feature = "browser", any(target_os = "windows", target_os = "linux")))]
        {
            #[cfg(all(feature = "browser", target_os = "windows"))]
            if self.embedded.is_created() {
                return Ok(());
            }
            self.inner.show()
        }
        #[cfg(not(all(feature = "browser", any(target_os = "windows", target_os = "linux"))))]
        {
            Err(crate::i18n::tr("Navegador integrado indisponível neste build").to_string())
        }
    }

    /// Hide the native WebView window without destroying its session.
    pub fn hide(&self) {
        #[cfg(all(feature = "browser", any(target_os = "windows", target_os = "linux")))]
        {
            self.inner.hide();
        }
    }

    /// Returns `true` if a WebView (embedded or in its own window) is currently alive.
    pub fn is_running(&self) -> bool {
        #[cfg(all(feature = "browser", target_os = "windows"))]
        {
            self.embedded.is_created() || self.inner.is_running()
        }
        #[cfg(all(
            all(feature = "browser", any(target_os = "windows", target_os = "linux")),
            not(all(feature = "browser", target_os = "windows"))
        ))]
        {
            self.inner.is_running()
        }
        #[cfg(not(all(feature = "browser", any(target_os = "windows", target_os = "linux"))))]
        {
            false
        }
    }

    /// Drain pending asynchronous events from the native WebView window.
    pub fn drain_events(&self) -> Vec<BrowserEvent> {
        #[cfg(all(feature = "browser", any(target_os = "windows", target_os = "linux")))]
        {
            self.inner.drain_events()
        }
        #[cfg(not(all(feature = "browser", any(target_os = "windows", target_os = "linux"))))]
        {
            Vec::new()
        }
    }

    /// Gracefully shut down the native WebView thread when Orbit exits.
    pub fn shutdown(&mut self) {
        #[cfg(all(feature = "browser", target_os = "windows"))]
        {
            self.embedded.shutdown();
        }
        #[cfg(all(feature = "browser", any(target_os = "windows", target_os = "linux")))]
        {
            self.inner.shutdown();
        }
    }
}

/// Area of the browser tab where the embedded page is drawn, in logical pixels relative to
/// the main window's client area.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Viewport {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Asks iced for the main window's native handle (`HWND`) so the WebView can be its child.
/// Resolves to `None` on other targets and builds without the `browser` feature.
pub fn parent_window_task(id: iced::window::Id) -> iced::Task<Option<isize>> {
    #[cfg(all(feature = "browser", target_os = "windows"))]
    {
        iced::window::run_with_handle(id, |handle| match handle.as_raw() {
            iced::window::raw_window_handle::RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
            _ => None,
        })
    }
    #[cfg(not(all(feature = "browser", target_os = "windows")))]
    {
        let _ = id;
        iced::Task::done(None)
    }
}

#[cfg(all(feature = "browser", target_os = "windows"))]
mod embedded_windows {
    use std::collections::VecDeque;
    use std::num::NonZeroIsize;
    use std::sync::{Arc, Mutex};

    use wry::dpi::{LogicalPosition, LogicalSize};
    use wry::raw_window_handle::{
        HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
    };
    use wry::{NewWindowResponse, Rect, WebView, WebViewBuilder, WebViewBuilderExtWindows};

    use super::{popup_action, BrowserEvent, PopupAction, Viewport, WEBVIEW2_BROWSER_ARGS};
    use crate::i18n::{tr, trf};

    /// The main Orbit window, by its `HWND`.
    struct ParentWindow(NonZeroIsize);

    impl HasWindowHandle for ParentWindow {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let raw = RawWindowHandle::Win32(Win32WindowHandle::new(self.0));
            // SAFETY: the handle is the main Orbit window, which lives until the process
            // exits; the WebView is a child of it and is dropped with `NativeBrowser`.
            Ok(unsafe { WindowHandle::borrow_raw(raw) })
        }
    }

    /// WebView2 drawn as a child of the main window. It is created and used only from the
    /// UI thread (iced runs `update` and `view` there), which WebView2 requires.
    #[derive(Default)]
    pub struct EmbeddedBrowser {
        parent: Option<NonZeroIsize>,
        webview: Option<WebView>,
        viewport: Option<Viewport>,
        visible: bool,
    }

    fn rect(viewport: Viewport) -> Rect {
        Rect {
            position: LogicalPosition::new(viewport.x as f64, viewport.y as f64).into(),
            size: LogicalSize::new(
                viewport.width.max(0.0) as f64,
                viewport.height.max(0.0) as f64,
            )
            .into(),
        }
    }

    fn push_event(events: &Arc<Mutex<VecDeque<BrowserEvent>>>, event: BrowserEvent) {
        if let Ok(mut queue) = events.lock() {
            queue.push_back(event);
        }
    }

    /// Sign-in pop-ups (Microsoft and others) open in WebView2's own window, in the same
    /// session. Without a handler wry refused every pop-up, so those logins never finished.
    fn new_window_response(url: &str) -> NewWindowResponse {
        match popup_action(url) {
            PopupAction::Allow => NewWindowResponse::Allow,
            PopupAction::Deny => NewWindowResponse::Deny,
        }
    }

    impl EmbeddedBrowser {
        pub fn set_parent(&mut self, hwnd: Option<isize>) {
            self.parent = hwnd.and_then(NonZeroIsize::new);
        }

        pub fn can_create(&self) -> bool {
            self.parent.is_some()
        }

        pub fn is_created(&self) -> bool {
            self.webview.is_some()
        }

        pub fn open_or_navigate(
            &mut self,
            url: &str,
            events: &Arc<Mutex<VecDeque<BrowserEvent>>>,
        ) -> Result<(), String> {
            if let Some(webview) = &self.webview {
                return webview.load_url(url).map_err(|err| {
                    trf(
                        "Falha ao abrir {url}: {err}",
                        &[("url", &url), ("err", &err)],
                    )
                });
            }
            let parent = self
                .parent
                .map(ParentWindow)
                .ok_or_else(|| tr("Janela principal ainda não está pronta").to_string())?;

            let nav_events = Arc::clone(events);
            let title_events = Arc::clone(events);
            // Fica oculto ate a aba informar onde desenhar; `set_visible` mostra depois.
            let webview = WebViewBuilder::new()
                .with_url(url)
                .with_bounds(rect(self.viewport.unwrap_or_default()))
                .with_visible(false)
                .with_additional_browser_args(WEBVIEW2_BROWSER_ARGS)
                .with_new_window_req_handler(|url, _features| new_window_response(&url))
                .with_navigation_handler(move |url| {
                    push_event(&nav_events, BrowserEvent::UrlChanged(url));
                    true
                })
                .with_document_title_changed_handler(move |title| {
                    push_event(&title_events, BrowserEvent::TitleChanged(title));
                })
                .build_as_child(&parent)
                .map_err(|err| trf("WebView2 indisponível ({err})", &[("err", &err)]))?;
            self.webview = Some(webview);
            self.visible = false;
            push_event(events, BrowserEvent::WindowShown);
            Ok(())
        }

        pub fn reload(&self) -> Result<(), String> {
            match &self.webview {
                Some(webview) => webview
                    .reload()
                    .map_err(|err| trf("Falha ao recarregar: {err}", &[("err", &err)])),
                None => Err(tr("Nenhuma página aberta").to_string()),
            }
        }

        pub fn set_viewport(&mut self, viewport: Viewport) {
            if self.viewport == Some(viewport) {
                return;
            }
            self.viewport = Some(viewport);
            if let Some(webview) = &self.webview {
                let _ = webview.set_bounds(rect(viewport));
            }
        }

        pub fn set_visible(&mut self, visible: bool) {
            // Sem area conhecida, mostrar desenharia a pagina no canto da janela.
            let visible = visible && self.viewport.is_some();
            if self.visible == visible {
                return;
            }
            let Some(webview) = &self.webview else {
                return;
            };
            self.visible = visible;
            let _ = webview.set_visible(visible);
            if !visible {
                let _ = webview.focus_parent();
            }
        }

        pub fn focus_parent(&self) {
            if let Some(webview) = &self.webview {
                let _ = webview.focus_parent();
            }
        }

        pub fn shutdown(&mut self) {
            self.webview = None;
        }
    }
}

impl Drop for NativeBrowser {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(all(feature = "browser", any(target_os = "windows", target_os = "linux")))]
mod native_windows {
    use std::collections::VecDeque;
    use std::sync::{mpsc, Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use tao::dpi::LogicalSize;
    use tao::event::{Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
    use tao::platform::run_return::EventLoopExtRunReturn;
    #[cfg(target_os = "linux")]
    use tao::platform::unix::{EventLoopBuilderExtUnix, WindowExtUnix};
    #[cfg(target_os = "windows")]
    use tao::platform::windows::EventLoopBuilderExtWindows;
    use tao::window::{Icon as TaoIcon, WindowBuilder};
    #[cfg(target_os = "linux")]
    use wry::WebViewBuilderExtUnix;
    #[cfg(target_os = "windows")]
    use wry::WebViewBuilderExtWindows;
    use wry::{NewWindowResponse, WebViewBuilder};

    #[cfg(target_os = "windows")]
    use super::WEBVIEW2_BROWSER_ARGS;
    use super::{popup_action, BrowserEvent, PopupAction};
    use crate::i18n::{tr, trf};

    const BROWSER_ICON_RGBA: &[u8] = include_bytes!("../../../assets/icons/orbit-64.rgba");
    const BROWSER_ICON_DIM: u32 = 64;

    #[derive(Debug, Clone)]
    enum BrowserCommand {
        Navigate(String),
        Reload,
        Show,
        Hide,
        Shutdown,
    }

    pub struct WindowsBrowser {
        proxy: Option<EventLoopProxy<BrowserCommand>>,
        events: Arc<Mutex<VecDeque<BrowserEvent>>>,
        thread: Option<JoinHandle<()>>,
    }

    impl WindowsBrowser {
        pub fn new() -> Self {
            Self {
                proxy: None,
                events: Arc::new(Mutex::new(VecDeque::new())),
                thread: None,
            }
        }

        pub fn is_running(&self) -> bool {
            self.proxy.is_some()
        }

        pub fn open_or_navigate(&mut self, url: &str) -> Result<(), String> {
            if let Some(proxy) = &self.proxy {
                if proxy
                    .send_event(BrowserCommand::Navigate(url.to_string()))
                    .is_ok()
                {
                    let _ = proxy.send_event(BrowserCommand::Show);
                    return Ok(());
                }
                // Thread exited unexpectedly; clean up and respawn below.
                self.proxy = None;
                self.thread = None;
            }

            self.spawn(url.to_string())
        }

        pub fn reload(&self) -> Result<(), String> {
            let proxy = self
                .proxy
                .as_ref()
                .ok_or_else(|| tr("Janela do navegador ainda não está aberta").to_string())?;
            proxy
                .send_event(BrowserCommand::Reload)
                .map_err(|_| tr("Falha ao recarregar navegador integrado").to_string())
        }

        pub fn show(&self) -> Result<(), String> {
            let proxy = self
                .proxy
                .as_ref()
                .ok_or_else(|| tr("Janela do navegador ainda não está aberta").to_string())?;
            proxy
                .send_event(BrowserCommand::Show)
                .map_err(|_| tr("Falha ao focar janela do navegador").to_string())
        }

        pub fn hide(&self) {
            if let Some(proxy) = &self.proxy {
                let _ = proxy.send_event(BrowserCommand::Hide);
            }
        }

        #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
        pub fn events(&self) -> Arc<Mutex<VecDeque<BrowserEvent>>> {
            Arc::clone(&self.events)
        }

        pub fn drain_events(&self) -> Vec<BrowserEvent> {
            match self.events.lock() {
                Ok(mut queue) => queue.drain(..).collect(),
                Err(_) => Vec::new(),
            }
        }

        pub fn shutdown(&mut self) {
            if let Some(proxy) = self.proxy.take() {
                let _ = proxy.send_event(BrowserCommand::Shutdown);
            }
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }

        fn spawn(&mut self, initial_url: String) -> Result<(), String> {
            let (ready_tx, ready_rx) =
                mpsc::channel::<Result<EventLoopProxy<BrowserCommand>, String>>();
            let events = Arc::clone(&self.events);

            let handle = thread::Builder::new()
                .name("orbit-browser".to_string())
                .spawn(move || {
                    run_browser_thread(initial_url, ready_tx, events);
                })
                .map_err(|err| {
                    trf(
                        "Não foi possível iniciar thread do navegador: {err}",
                        &[("err", &err)],
                    )
                })?;

            match ready_rx.recv_timeout(Duration::from_secs(10)) {
                Ok(Ok(proxy)) => {
                    self.proxy = Some(proxy);
                    self.thread = Some(handle);
                    Ok(())
                }
                Ok(Err(err)) => {
                    let _ = handle.join();
                    Err(err)
                }
                Err(_) => {
                    let _ = handle.join();
                    Err(tr("Tempo esgotado ao inicializar WebView2").to_string())
                }
            }
        }
    }

    fn push_event(events: &Arc<Mutex<VecDeque<BrowserEvent>>>, event: BrowserEvent) {
        if let Ok(mut queue) = events.lock() {
            queue.push_back(event);
        }
    }

    /// Sign-in pop-ups (Microsoft and others) open in WebView2's own window, in the same
    /// session. Without a handler wry refused every pop-up, so those logins never finished.
    fn new_window_response(url: &str) -> NewWindowResponse {
        match popup_action(url) {
            PopupAction::Allow => NewWindowResponse::Allow,
            PopupAction::Deny => NewWindowResponse::Deny,
        }
    }

    fn run_browser_thread(
        initial_url: String,
        ready_tx: mpsc::Sender<Result<EventLoopProxy<BrowserCommand>, String>>,
        events: Arc<Mutex<VecDeque<BrowserEvent>>>,
    ) {
        let mut event_loop = EventLoopBuilder::<BrowserCommand>::with_user_event()
            .with_any_thread(true)
            .build();
        let proxy = event_loop.create_proxy();

        let icon = TaoIcon::from_rgba(
            BROWSER_ICON_RGBA.to_vec(),
            BROWSER_ICON_DIM,
            BROWSER_ICON_DIM,
        )
        .ok();

        let window = match WindowBuilder::new()
            .with_title("Orbit Browser")
            .with_inner_size(LogicalSize::new(1100.0, 760.0))
            .with_window_icon(icon)
            .build(&event_loop)
        {
            Ok(win) => win,
            Err(err) => {
                let _ = ready_tx.send(Err(trf(
                    "Falha ao criar janela do navegador: {err}",
                    &[("err", &err)],
                )));
                return;
            }
        };

        let nav_events = Arc::clone(&events);
        let title_events = Arc::clone(&events);
        let builder = WebViewBuilder::new().with_url(&initial_url);
        #[cfg(target_os = "windows")]
        let builder = builder.with_additional_browser_args(WEBVIEW2_BROWSER_ARGS);
        let builder = builder
            .with_new_window_req_handler(|url, _features| new_window_response(&url))
            .with_navigation_handler(move |url| {
                push_event(&nav_events, BrowserEvent::UrlChanged(url));
                true
            })
            .with_document_title_changed_handler(move |title| {
                push_event(&title_events, BrowserEvent::TitleChanged(title));
            });
        // No Linux o WebKitGTK precisa de um container GTK; `build(&window)` so funciona em X11.
        #[cfg(target_os = "linux")]
        let built = match window.default_vbox() {
            Some(vbox) => builder.build_gtk(vbox),
            None => {
                let _ = ready_tx.send(Err(tr("Falha ao criar janela do navegador").to_string()));
                return;
            }
        };
        #[cfg(not(target_os = "linux"))]
        let built = builder.build(&window);
        let webview = match built {
            Ok(wv) => wv,
            Err(err) => {
                let _ = ready_tx.send(Err(trf(
                    "Navegador integrado indisponível ({err}); usando navegador do sistema",
                    &[("err", &err)],
                )));
                return;
            }
        };

        push_event(&events, BrowserEvent::WindowShown);
        let _ = ready_tx.send(Ok(proxy));

        event_loop.run_return(move |event, _, control_flow| {
            *control_flow = ControlFlow::Wait;

            match event {
                Event::WindowEvent {
                    event: WindowEvent::CloseRequested,
                    ..
                } => {
                    // Hide instead of terminating the thread so subsequent link clicks
                    // reuse the existing WebView2 session instantly.
                    window.set_visible(false);
                    push_event(&events, BrowserEvent::WindowHidden);
                }
                Event::UserEvent(cmd) => match cmd {
                    BrowserCommand::Navigate(url) => {
                        if let Err(err) = webview.load_url(&url) {
                            push_event(
                                &events,
                                BrowserEvent::Error(trf(
                                    "Falha ao abrir {url}: {err}",
                                    &[("url", &url), ("err", &err)],
                                )),
                            );
                        }
                    }
                    BrowserCommand::Reload => {
                        if let Err(err) = webview.reload() {
                            push_event(
                                &events,
                                BrowserEvent::Error(trf(
                                    "Falha ao recarregar: {err}",
                                    &[("err", &err)],
                                )),
                            );
                        }
                    }
                    BrowserCommand::Show => {
                        window.set_visible(true);
                        window.set_focus();
                        push_event(&events, BrowserEvent::WindowShown);
                    }
                    BrowserCommand::Hide => {
                        window.set_visible(false);
                        push_event(&events, BrowserEvent::WindowHidden);
                    }
                    BrowserCommand::Shutdown => {
                        *control_flow = ControlFlow::Exit;
                    }
                },
                _ => {}
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popups_for_web_pages_are_allowed_and_other_schemes_denied() {
        assert_eq!(
            popup_action("https://login.microsoftonline.com/common/oauth2/v2.0/authorize"),
            PopupAction::Allow
        );
        assert_eq!(popup_action("HTTP://intranet.local/"), PopupAction::Allow);
        assert_eq!(popup_action("about:blank"), PopupAction::Allow);
        assert_eq!(popup_action(""), PopupAction::Allow);
        assert_eq!(popup_action("mailto:alguem@exemplo.com"), PopupAction::Deny);
        assert_eq!(popup_action("ms-teams://l/chat"), PopupAction::Deny);
        assert_eq!(popup_action("javascript:alert(1)"), PopupAction::Deny);
    }

    #[test]
    fn webview2_args_keep_wry_defaults_and_enable_windows_sso() {
        assert!(WEBVIEW2_BROWSER_ARGS
            .contains("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection"));
        assert!(WEBVIEW2_BROWSER_ARGS
            .contains("--enable-features=msSingleSignOnOSForPrimaryAccountIsShared"));
        assert_eq!(
            WEBVIEW2_BROWSER_ARGS.matches("--enable-features").count(),
            1
        );
    }

    #[test]
    fn normalizes_urls_and_rejects_unsafe_schemes() {
        assert_eq!(
            BrowserState::normalize_url("github.com/cpracideli/orbit").unwrap(),
            "https://github.com/cpracideli/orbit"
        );
        assert_eq!(
            BrowserState::normalize_url("http://localhost:8080/health").unwrap(),
            "http://localhost:8080/health"
        );
        assert!(BrowserState::normalize_url("").is_err());
        assert!(BrowserState::normalize_url("   ").is_err());
        assert!(BrowserState::normalize_url("javascript:alert(1)").is_err());
        assert!(BrowserState::normalize_url("file:///C:/Windows/win.ini").is_err());
        assert!(BrowserState::normalize_url("https://example.com/a b").is_err());
    }

    #[test]
    fn navigation_back_forward_and_branch_truncation() {
        let mut state = BrowserState::new();
        assert!(!state.can_go_back());
        assert!(!state.can_go_forward());
        assert_eq!(state.current_url(), None);

        let u1 = state.navigate("example.com/one").unwrap();
        assert_eq!(u1, "https://example.com/one");
        assert_eq!(state.current_url(), Some("https://example.com/one"));
        assert_eq!(state.address_input, "https://example.com/one");
        assert!(!state.can_go_back());
        assert!(!state.can_go_forward());

        state.navigate("https://example.com/two").unwrap();
        state.navigate("https://example.com/three").unwrap();
        assert_eq!(state.history().len(), 3);
        assert!(state.can_go_back());
        assert!(!state.can_go_forward());

        assert_eq!(state.go_back().as_deref(), Some("https://example.com/two"));
        assert!(state.can_go_back());
        assert!(state.can_go_forward());

        assert_eq!(state.go_back().as_deref(), Some("https://example.com/one"));
        assert!(!state.can_go_back());
        assert!(state.can_go_forward());
        assert_eq!(state.go_back(), None);

        assert_eq!(
            state.go_forward().as_deref(),
            Some("https://example.com/two")
        );

        // Navigating to a new URL after going back truncates the forward branch.
        state.navigate("https://example.com/branch").unwrap();
        assert_eq!(
            state.history(),
            &[
                "https://example.com/one".to_string(),
                "https://example.com/two".to_string(),
                "https://example.com/branch".to_string(),
            ]
        );
        assert!(!state.can_go_forward());
        assert!(state.can_go_back());
    }

    #[test]
    fn navigating_to_same_url_does_not_duplicate_history() {
        let mut state = BrowserState::new();
        state.navigate("https://example.com").unwrap();
        state.navigate("https://example.com").unwrap();
        assert_eq!(state.history().len(), 1);
        assert_eq!(state.history_index(), Some(0));
    }

    #[test]
    fn history_is_bounded_to_max_capacity() {
        let mut state = BrowserState::new();
        for i in 0..(MAX_BROWSER_HISTORY + 15) {
            state.navigate(&format!("https://example.com/{i}")).unwrap();
        }
        assert_eq!(state.history().len(), MAX_BROWSER_HISTORY);
        assert_eq!(state.history_index(), Some(MAX_BROWSER_HISTORY - 1));
        assert_eq!(
            state.current_url(),
            Some(format!("https://example.com/{}", MAX_BROWSER_HISTORY + 14).as_str())
        );
        assert_eq!(
            state.history().first().map(String::as_str),
            Some("https://example.com/15")
        );
    }

    #[test]
    fn jump_to_history_and_recent_history_ordering() {
        let mut state = BrowserState::new();
        state.navigate("https://a.test").unwrap();
        state.navigate("https://b.test").unwrap();
        state.navigate("https://c.test").unwrap();

        assert_eq!(state.jump_to_history(0).as_deref(), Some("https://a.test"));
        assert_eq!(state.jump_to_history(99), None);

        let recent = state.recent_history();
        assert_eq!(
            recent,
            vec![
                (2, "https://c.test", false),
                (1, "https://b.test", false),
                (0, "https://a.test", true),
            ]
        );
    }

    #[test]
    fn applies_webview_events_and_ignores_non_http_navigations() {
        let mut state = BrowserState::new();
        state.apply_event(BrowserEvent::WindowShown);
        assert!(state.is_native_window_visible());

        state.apply_event(BrowserEvent::UrlChanged("about:blank".to_string()));
        assert_eq!(state.current_url(), None);
        assert!(state.history().is_empty());

        state.apply_event(BrowserEvent::UrlChanged(
            "https://docs.rs/wry/latest".to_string(),
        ));
        assert_eq!(state.current_url(), Some("https://docs.rs/wry/latest"));
        assert_eq!(state.address_input, "https://docs.rs/wry/latest");

        state.apply_event(BrowserEvent::TitleChanged("wry - Rust".to_string()));
        assert_eq!(state.page_title(), Some("wry - Rust"));

        state.apply_event(BrowserEvent::TitleChanged("   ".to_string()));
        assert_eq!(state.page_title(), None);

        state.apply_event(BrowserEvent::Error("timeout".to_string()));
        assert_eq!(state.error.as_deref(), Some("timeout"));

        state.apply_event(BrowserEvent::WindowHidden);
        assert!(!state.is_native_window_visible());
    }

    #[test]
    fn route_uses_system_browser_when_build_has_no_webview() {
        for runtime in [
            WebViewRuntime::Installed,
            WebViewRuntime::Missing,
            WebViewRuntime::NotApplicable,
        ] {
            assert_eq!(
                choose_browser_route(false, runtime, false, false),
                BrowserRoute::System
            );
        }
        assert_eq!(
            choose_browser_route(true, WebViewRuntime::NotApplicable, false, false),
            BrowserRoute::System
        );
    }

    #[test]
    fn route_prefers_integrated_window_when_runtime_is_installed() {
        assert_eq!(
            choose_browser_route(true, WebViewRuntime::Installed, false, false),
            BrowserRoute::Integrated
        );
    }

    #[test]
    fn route_falls_back_when_runtime_missing_or_window_failed() {
        assert_eq!(
            choose_browser_route(true, WebViewRuntime::Missing, false, false),
            BrowserRoute::SystemFallback { notify: true }
        );
        assert_eq!(
            choose_browser_route(true, WebViewRuntime::Installed, true, false),
            BrowserRoute::SystemFallback { notify: true }
        );
        assert_eq!(
            choose_browser_route(true, WebViewRuntime::Missing, false, true),
            BrowserRoute::SystemFallback { notify: false }
        );
    }

    #[test]
    fn fallback_probes_once_and_notifies_once() {
        let mut fallback = BrowserFallback::default();
        let mut probes = 0;
        let mut probe = || {
            probes += 1;
            WebViewRuntime::Missing
        };
        assert_eq!(
            fallback.route(true, &mut probe),
            BrowserRoute::SystemFallback { notify: true }
        );
        assert_eq!(
            fallback.route(true, &mut probe),
            BrowserRoute::SystemFallback { notify: false }
        );
        assert_eq!(probes, 1);
        assert!(!fallback.integrated_enabled(true));
    }

    #[test]
    fn failed_window_switches_session_to_system_browser_without_second_notice() {
        let mut fallback = BrowserFallback::default();
        assert!(fallback.integrated_enabled(true));
        assert_eq!(
            fallback.route(true, || WebViewRuntime::Installed),
            BrowserRoute::Integrated
        );
        fallback.mark_integrated_failed();
        assert!(!fallback.integrated_enabled(true));
        assert_eq!(
            fallback.route(true, || unreachable!("probe runs once")),
            BrowserRoute::SystemFallback { notify: false }
        );
    }

    #[test]
    fn native_browser_without_webview_build_routes_to_system() {
        let mut native = NativeBrowser::new();
        if !BrowserState::has_native_backend() {
            assert_eq!(native.route(), BrowserRoute::System);
            assert!(!native.integrated_enabled());
        }
    }
}
