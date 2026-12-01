//! Bringing valet's window forward. A window can't do it itself on Wayland's
//! desktops, nor, under COSMIC, through X11 (it ignores _NET_ACTIVE_WINDOW):
//! so valet asks the compositor as a dock would, with COSMIC's toplevel
//! protocols, over a connection of its own (the window's is X11's).

use cosmic_protocols::toplevel_info::v1::client::zcosmic_toplevel_handle_v1::ZcosmicToplevelHandleV1;
use cosmic_protocols::toplevel_info::v1::client::zcosmic_toplevel_info_v1::ZcosmicToplevelInfoV1;
use cosmic_protocols::toplevel_management::v1::client::zcosmic_toplevel_manager_v1::ZcosmicToplevelManagerV1;
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use wayland_client::Connection;
use wayland_client::Dispatch;
use wayland_client::Proxy;
use wayland_client::QueueHandle;
use wayland_client::backend::ObjectId;
use wayland_client::event_created_child;
use wayland_client::protocol::wl_registry;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1;
use wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1;
use wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_list_v1;
use wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_list_v1::ExtForeignToplevelListV1;

/// Brings forward the window of this app id (its X11 class, for valet), in a
/// thread. A window just shown takes a moment to be listed, and to take an
/// activation: so it asks until the window has the focus (`focused`, from
/// the window's own events: COSMIC tells a newcomer no window's state), for
/// 2 s at most.
pub fn soon(app_id: &'static str, focused: &'static AtomicBool) {
    std::thread::spawn(move || {
        for _ in 0..20 {
            if focused.load(Ordering::Relaxed) {
                return;
            }
            // Not COSMIC: nothing to ask.
            if raise(app_id).is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        eprintln!("valet: the desktop didn't bring the window forward");
    });
}

/// Asks the compositor to bring the window forward: `Some(false)` if it
/// isn't listed (yet), `None` if the compositor can't.
fn raise(app_id: &str) -> Option<bool> {
    let conn = Connection::connect_to_env().ok()?;
    let mut queue = conn.new_event_queue();
    let _registry = conn.display().get_registry(&queue.handle(), ());
    let mut state = State::default();
    // The globals, the windows they list, then COSMIC's handles for those.
    for _ in 0..3 {
        queue.roundtrip(&mut state).ok()?;
    }
    let (Some(manager), Some(seat)) = (&state.manager, &state.seat) else { return None };
    state.info.as_ref()?;
    let Some(handle) = state.windows.values().find(|w| w.app_id.eq_ignore_ascii_case(app_id)).and_then(|w| w.cosmic.clone()) else {
        return Some(false);
    };
    manager.activate(&handle, seat);
    queue.roundtrip(&mut state).ok()?;
    Some(true)
}

struct Listed {
    app_id: String,
    cosmic: Option<ZcosmicToplevelHandleV1>,
}

#[derive(Default)]
struct State {
    list: Option<ExtForeignToplevelListV1>,
    info: Option<ZcosmicToplevelInfoV1>,
    manager: Option<ZcosmicToplevelManagerV1>,
    seat: Option<WlSeat>,
    windows: HashMap<ObjectId, Listed>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(state: &mut Self, registry: &wl_registry::WlRegistry, event: wl_registry::Event, _: &(), _: &Connection, queue: &QueueHandle<Self>) {
        let wl_registry::Event::Global { name, interface, version } = event else { return };
        match interface.as_str() {
            i if i == ExtForeignToplevelListV1::interface().name => state.list = Some(registry.bind(name, 1, queue, ())),
            // From 2 on, it describes the list's windows rather than its own.
            i if i == ZcosmicToplevelInfoV1::interface().name && version >= 2 => {
                state.info = Some(registry.bind(name, version.min(ZcosmicToplevelInfoV1::interface().version), queue, ()));
            }
            i if i == ZcosmicToplevelManagerV1::interface().name => state.manager = Some(registry.bind(name, 1, queue, ())),
            i if i == WlSeat::interface().name && state.seat.is_none() => state.seat = Some(registry.bind(name, 1, queue, ())),
            _ => {}
        }
    }
}

impl Dispatch<ExtForeignToplevelListV1, ()> for State {
    fn event(state: &mut Self, _: &ExtForeignToplevelListV1, event: ext_foreign_toplevel_list_v1::Event, _: &(), _: &Connection, queue: &QueueHandle<Self>) {
        if let ext_foreign_toplevel_list_v1::Event::Toplevel { toplevel } = event {
            let cosmic = state.info.as_ref().map(|info| info.get_cosmic_toplevel(&toplevel, queue, ()));
            state.windows.insert(toplevel.id(), Listed { app_id: String::new(), cosmic });
        }
    }

    event_created_child!(State, ExtForeignToplevelListV1, [
        ext_foreign_toplevel_list_v1::EVT_TOPLEVEL_OPCODE => (ExtForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ExtForeignToplevelHandleV1, ()> for State {
    fn event(state: &mut Self, toplevel: &ExtForeignToplevelHandleV1, event: ext_foreign_toplevel_handle_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let ext_foreign_toplevel_handle_v1::Event::AppId { app_id } = event
            && let Some(listed) = state.windows.get_mut(&toplevel.id())
        {
            listed.app_id = app_id;
        }
    }
}

macro_rules! ignore {
    ($($proxy:ty),*) => {$(
        impl Dispatch<$proxy, ()> for State {
            fn event(_: &mut Self, _: &$proxy, _: <$proxy as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}

ignore!(ZcosmicToplevelHandleV1, ZcosmicToplevelInfoV1, ZcosmicToplevelManagerV1, WlSeat);
