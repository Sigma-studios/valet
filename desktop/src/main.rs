//! valet's own site in a window of its own, for Linux desktops: what the
//! Android app is to a phone. A browser's app window can't be both framed by
//! the desktop like every other window and switched to another page from the
//! launcher; this is.
//!
//! - One valet at a time (instance.rs): `valet-desktop calendar` brings the
//!   open window forward on the calendar, rather than opening another.
//! - Closing the window hides it: valet keeps running, to tell of new mail
//!   (mail.rs). Ctrl+Q quits. `--background` starts it hidden, with the session.
//! - Links in mail open in the browser; valet's own pages here.

mod address;
mod instance;
mod mail;
mod network;
mod raise;

use instance::Launch;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use tao::dpi::LogicalSize;
use tao::event::Event;
use tao::event::StartCause;
use tao::event::WindowEvent;
use tao::event_loop::ControlFlow;
use tao::event_loop::EventLoopBuilder;
use tao::event_loop::EventLoopProxy;
use tao::platform::unix::WindowExtUnix;
use tao::window::Window;
use tao::window::WindowBuilder;
use webkit2gtk::SettingsExt;
use webkit2gtk::WebViewExt;
use wry::NewWindowResponse;
use wry::WebContext;
use wry::WebView;
use wry::WebViewBuilder;
use wry::WebViewBuilderExtUnix;
use wry::WebViewExtUnix;

/// Whether the window has the focus, from its own events: for raise.rs to
/// know when to stop asking, and for new mail to stay quiet meanwhile.
static FOCUSED: AtomicBool = AtomicBool::new(false);

/// Added to the browser's user agent, for valet's pages to know where they are.
const USER_AGENT: &str = "ValetDesktop/1";

/// In every page: forms for a new tab sent from the window itself, and the
/// shortcuts a browser would have.
const PAGE_SCRIPT: &str = include_str!("page.js");

/// Asks valet's address, the first time.
const SETUP_PAGE: &str = include_str!("setup.html");

enum UserEvent {
    Launch(Launch),
    Ipc(String),
    Clicked(mail::Clicked),
    Look,
    Title(String),
    Downloaded { path: Option<std::path::PathBuf>, ok: bool },
    /// An address came or went (network.rs).
    Addresses,
}

struct Args {
    server: Option<String>,
    launch: Launch,
}

fn args() -> Args {
    let mut server = None;
    let mut launch = Launch { page: None, background: false };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--background" => launch.background = true,
            "--server" => server = args.next(),
            "--help" | "-h" => {
                println!("valet-desktop [--background] [--server https://mail.example.com] [page]");
                println!("  page: inbox, calendar, compose, … or one of valet's addresses");
                std::process::exit(0);
            }
            _ => {
                if let Some(s) = arg.strip_prefix("--server=") {
                    server = Some(s.to_string());
                } else if !arg.is_empty() {
                    launch.page = Some(arg);
                }
            }
        }
    }
    Args { server, launch }
}

fn main() {
    let Args { server, launch } = args();
    if instance::hand_over(&launch) {
        return;
    }
    // Under X11, so that the desktop draws the window's frame as it does every
    // other window's: on Wayland, GTK 3 draws its own stock title bar unless
    // the compositor says it prefers to, which COSMIC and GNOME don't.
    // `GDK_BACKEND=wayland valet-desktop` still has it on Wayland.
    if std::env::var_os("GDK_BACKEND").is_none() {
        // SAFETY: no other thread is running yet.
        unsafe { std::env::set_var("GDK_BACKEND", "x11") };
    }
    gtk::glib::set_prgname(Some("valet"));
    gtk::glib::set_application_name("valet");

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    // The window's class (its app id), for the desktop to tie it to
    // valet.desktop: `valet` as is, where GTK would make it `Valet`. Once GTK
    // is up (the event loop starts it), before the window.
    gtk::gdk::set_program_class("valet");
    let proxy = event_loop.create_proxy();
    instance::listen({
        let proxy = proxy.clone();
        move |launch| {
            let _ = proxy.send_event(UserEvent::Launch(launch));
        }
    });
    std::thread::spawn({
        let proxy = proxy.clone();
        move || {
            std::thread::sleep(std::time::Duration::from_secs(5));
            while proxy.send_event(UserEvent::Look).is_ok() {
                std::thread::sleep(mail::EVERY);
            }
        }
    });

    let window = WindowBuilder::new()
        .with_title("valet")
        .with_inner_size(LogicalSize::new(1280.0, 860.0))
        .with_visible(!launch.background)
        .build(&event_loop)
        .expect("no window");

    let data = dirs::data_dir().unwrap_or_else(std::env::temp_dir).join("valet-desktop");
    let _ = std::fs::create_dir_all(&data);
    let mut context = WebContext::new(Some(data.clone()));
    let server = Rc::new(RefCell::new(address::configured(server.as_deref())));
    let webview = build(&window, &mut context, &server, &proxy);
    match server.borrow().as_deref() {
        Some(s) => {
            let _ = webview.load_url(&address::page(s, launch.page.as_deref().unwrap_or("inbox")));
        }
        None => {
            let _ = webview.load_html(SETUP_PAGE);
        }
    }

    let mut addresses = network::Addresses::now();
    network::watch({
        let proxy = proxy.clone();
        move || {
            let _ = proxy.send_event(UserEvent::Addresses);
        }
    });

    let mut mail = mail::Mail::new(&data);
    let mut zoom = 1.0;
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {
                if !launch.background {
                    raise::soon("valet", &FOCUSED);
                }
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => window.set_visible(false),
            Event::WindowEvent { event: WindowEvent::Focused(f), .. } => FOCUSED.store(f, Ordering::Relaxed),
            Event::UserEvent(UserEvent::Launch(launch)) => {
                if launch.background {
                    return;
                }
                if let (Some(page), Some(s)) = (&launch.page, server.borrow().as_deref()) {
                    let url = address::page(s, page);
                    eprintln!("valet: opening {url}");
                    let _ = webview.load_url(&url);
                }
                present(&window);
            }
            Event::UserEvent(UserEvent::Title(title)) => {
                window.set_title(if title.trim().is_empty() { "valet" } else { &title });
            }
            Event::UserEvent(UserEvent::Look) => {
                let s = server.borrow();
                let here = webview.url().unwrap_or_default();
                // From one of valet's pages, for its login: not from the setup page.
                if let Some(s) = s.as_deref()
                    && address::ours(s, &here)
                {
                    let _ = webview.evaluate_script(&mail::look_script(mail.after, &mail.shown()));
                }
            }
            Event::UserEvent(UserEvent::Clicked(clicked)) => match clicked {
                mail::Clicked::Open(page) => {
                    if let Some(s) = server.borrow().as_deref() {
                        let _ = webview.load_url(&address::page(s, &page));
                    }
                    present(&window);
                }
                mail::Clicked::MarkRead { message } => {
                    let _ = webview.evaluate_script(&mail::mark_read_script(message));
                }
            },
            Event::UserEvent(UserEvent::Downloaded { path, ok }) => downloaded(path, ok),
            Event::UserEvent(UserEvent::Addresses) => {
                if addresses.gone() {
                    network::drop_connections(&webview.webview());
                }
            }
            Event::UserEvent(UserEvent::Ipc(body)) => {
                let Ok(message) = serde_json::from_str::<serde_json::Value>(&body) else { return };
                if let Some(answer) = message.get("mail") {
                    if let Ok(answer) = serde_json::from_value(answer.clone()) {
                        let proxy = proxy.clone();
                        let shown = FOCUSED.load(Ordering::Relaxed) && window.is_visible();
                        mail.answered(answer, shown, move |clicked| {
                            let _ = proxy.send_event(UserEvent::Clicked(clicked));
                        });
                    }
                } else if let Some(typed) = message.get("server").and_then(|s| s.as_str()) {
                    match address::server(typed) {
                        Some(s) => {
                            if let Err(e) = address::save(&s) {
                                eprintln!("valet: address not saved: {e}");
                            }
                            let _ = webview.load_url(&format!("{s}/inbox"));
                            *server.borrow_mut() = Some(s);
                        }
                        None => {
                            let _ = webview.evaluate_script("window.notAnAddress && window.notAnAddress()");
                        }
                    }
                } else if let Some(key) = message.get("key").and_then(|k| k.as_str()) {
                    match key {
                        "quit" => *control_flow = ControlFlow::Exit,
                        "hide" => window.set_visible(false),
                        "zoom-in" | "zoom-out" | "zoom-reset" => {
                            zoom = match key {
                                "zoom-in" => f64::min(zoom * 1.1, 3.0),
                                "zoom-out" => f64::max(zoom / 1.1, 0.3),
                                _ => 1.0,
                            };
                            let _ = webview.zoom(zoom);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    });
}

fn build(window: &Window, context: &mut WebContext, server: &Rc<RefCell<Option<String>>>, proxy: &EventLoopProxy<UserEvent>) -> WebView {
    let ipc = proxy.clone();
    let title = proxy.clone();
    let downloaded = proxy.clone();
    let tabs = proxy.clone();
    let navigating = server.clone();
    let opening = server.clone();
    let webview = WebViewBuilder::new_with_web_context(context)
        .with_initialization_script(PAGE_SCRIPT)
        .with_ipc_handler(move |request| {
            let _ = ipc.send_event(UserEvent::Ipc(request.body().clone()));
        })
        // valet's pages here, the rest (links in mail) in the browser.
        .with_navigation_handler(move |url| {
            let ours = navigating.borrow().as_deref().is_some_and(|s| address::ours(s, &url));
            if ours || ["about:", "data:", "blob:"].iter().any(|p| url.starts_with(p)) {
                return true;
            }
            open_outside(&url);
            false
        })
        // A link for a new tab: valet's pages in the window, the rest in the browser.
        .with_new_window_req_handler(move |url, _| {
            match opening.borrow().as_deref() {
                Some(s) if address::ours(s, &url) => {
                    let _ = tabs.send_event(UserEvent::Launch(Launch { page: Some(url), background: false }));
                }
                _ if url.is_empty() || url.starts_with("about:") => {}
                _ => open_outside(&url),
            }
            NewWindowResponse::Deny
        })
        .with_download_started_handler(|_, _| true)
        .with_download_completed_handler(move |_, path, ok| {
            let _ = downloaded.send_event(UserEvent::Downloaded { path, ok });
        })
        .with_document_title_changed_handler(move |t| {
            let _ = title.send_event(UserEvent::Title(t));
        })
        .with_devtools(cfg!(debug_assertions))
        .build_gtk(window.default_vbox().expect("no GTK box"))
        .expect("no webview");
    let settings = WebViewExt::settings(&webview.webview());
    if let Some(settings) = settings {
        let agent = settings.user_agent().map(|a| a.to_string()).unwrap_or_default();
        settings.set_user_agent(Some(&format!("{agent} {USER_AGENT}")));
    }
    webview
}

fn present(window: &Window) {
    window.set_visible(true);
    window.set_minimized(false);
    window.set_focus();
    raise::soon("valet", &FOCUSED);
}

/// In the app it is for (the browser, mostly).
fn open_outside(url: &str) {
    match std::process::Command::new("xdg-open").arg(url).spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => eprintln!("valet: {url} not opened: {e}"),
    }
}

/// Told, with the file to open.
fn downloaded(path: Option<std::path::PathBuf>, ok: bool) {
    let name = path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut n = notify_rust::Notification::new();
    n.appname("valet").icon("valet").hint(notify_rust::Hint::DesktopEntry("valet".into()));
    if !ok {
        n.summary("Download failed").body(&name);
        let _ = n.show();
        return;
    }
    n.summary("Downloaded").body(&name).action("default", "Open");
    if let (Ok(handle), Some(path)) = (n.show(), path) {
        std::thread::spawn(move || {
            handle.wait_for_action(|action| {
                if action == "default" {
                    open_outside(&path.to_string_lossy());
                }
            });
        });
    }
}
