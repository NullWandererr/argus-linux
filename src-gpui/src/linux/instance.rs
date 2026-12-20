use gpui_kit::Window;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_client::{
    Connection as Wayland, Dispatch, Proxy, QueueHandle,
    backend::{Backend, ObjectId},
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry, wl_surface::WlSurface},
};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;
use zbus::{blocking::Connection, fdo::RequestNameFlags};

const NAME: &str = "dev.argus.taskmanager.linux";
const PATH: &str = "/dev/argus/taskmanager/linux";

struct Launcher(smol::channel::Sender<String>);

#[zbus::interface(name = "dev.argus.taskmanager.linux")]
impl Launcher {
    fn present(&self, token: String) -> zbus::fdo::Result<()> {
        self.0
            .try_send(token)
            .map_err(|_| zbus::fdo::Error::Failed("Window closed".into()))
    }
}

pub(super) enum Role {
    Primary(Option<Connection>),
    Forwarded,
}

pub(super) fn connect(requests: smol::channel::Sender<String>) -> anyhow::Result<Role> {
    let Ok(bus) = Connection::session() else {
        // Graphical sessions without D-Bus can still use the standalone monitor.
        return Ok(Role::Primary(None));
    };
    bus.object_server().at(PATH, Launcher(requests))?;
    let token = std::env::var("XDG_ACTIVATION_TOKEN").unwrap_or_default();
    for attempt in 0..2 {
        match bus.request_name_with_flags(NAME, RequestNameFlags::DoNotQueue.into()) {
            Ok(_) => return Ok(Role::Primary(Some(bus))),
            Err(zbus::Error::NameTaken) => {
                match bus.call_method(Some(NAME), PATH, Some(NAME), "Present", &(&token,)) {
                    Ok(_) => return Ok(Role::Forwarded),
                    Err(_) if attempt == 0 => continue, // The previous window may be closing.
                    Err(e) => return Err(e.into()),
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    unreachable!()
}

pub(super) fn present(window: &Window, token: String) {
    if token.is_empty() || activate_with_token(window, token).is_err() {
        window.activate_window();
    }
}

// Use the compositor-issued token from the new launch on the original surface.
// Requesting a fresh token from an unfocused window can leave it minimized.
fn activate_with_token(window: &Window, token: String) -> anyhow::Result<()> {
    let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(surface)) = (
        window.display_handle()?.as_raw(),
        HasWindowHandle::window_handle(window)?.as_raw(),
    ) else {
        anyhow::bail!("Not a Wayland window");
    };
    // Both handles belong to this borrowed GPUI window. The guest connection,
    // surface and protocol proxies are dropped before returning to the UI loop.
    let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
    let conn = Wayland::from_backend(backend);
    let id =
        unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast()) }?;
    let surface = WlSurface::from_id(&conn, id)?;
    let (globals, queue) = registry_queue_init::<Activation>(&conn)?;
    let activation = globals.bind::<XdgActivationV1, _, _>(&queue.handle(), 1..=1, ());
    globals.destroy();
    let activation = activation?;
    activation.activate(token, &surface);
    activation.destroy();
    conn.flush()?;
    Ok(())
}

struct Activation;
wayland_client::delegate_noop!(Activation: XdgActivationV1);
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Activation {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Wayland,
        _: &QueueHandle<Self>,
    ) {
    }
}
