//! [Branchpad] Thả file từ app khác (trình quản lý file…) vào cửa sổ Wayland. winit 0.30 chỉ có
//! `HoveredFile` / `DroppedFile` trên X11, macOS và Windows; trên Wayland không nhận gì.
//!
//! Một luồng riêng dùng chung kết nối Wayland của winit (hàng đợi riêng, như [`super::wayland`]), lấy
//! `wl_data_device` của seat và nhận các lần kéo vào bề mặt của cửa sổ. Chỉ nhận `text/uri-list`
//! (đường dẫn `file://`).

// Scope: this module. Every `unsafe` block has a `// SAFETY:` comment.
#![allow(unsafe_code)] // winit's display and surface, shared through their raw pointers

use std::collections::HashMap;
use std::io::Read;
use std::os::fd::AsFd;
use std::path::PathBuf;

use winit::raw_window_handle::{
    HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use winit::window::Window;

use wayland_backend::client::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_data_device::{self, WlDataDevice};
use wayland_client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
use wayland_client::protocol::wl_data_offer::{self, WlDataOffer};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, event_created_child};

use crate::platform::DropEvent;

const URI_LIST: &str = "text/uri-list";

/// Nhận file thả vào `window` (cửa sổ Wayland) cho tới khi app tắt; `sink` nhận từng sự kiện ở luồng nền.
pub(crate) fn watch(window: &Window, sink: impl Fn(DropEvent) + Send + 'static) {
    let (Ok(RawWindowHandle::Wayland(surface)), Ok(RawDisplayHandle::Wayland(display))) = (
        window.window_handle().map(|handle| handle.as_raw()),
        window.display_handle().map(|handle| handle.as_raw()),
    ) else {
        return;
    };
    let (display, surface) = (display.display.as_ptr(), surface.surface.as_ptr());
    // SAFETY: the live window's display, which winit keeps open for the life of the event loop,
    // that is of the app. This connection shares it on a queue of its own and does not close it.
    let connection =
        Connection::from_backend(unsafe { Backend::from_foreign_display(display.cast()) });
    // SAFETY: the live window's `wl_surface`; only its protocol id is kept, to tell its events.
    let Ok(surface) = (unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.cast()) })
    else {
        return;
    };
    let Ok((globals, mut queue)) = registry_queue_init::<State>(&connection) else {
        return;
    };
    let qh = queue.handle();
    let (Ok(seat), Ok(manager)) = (
        globals.bind::<WlSeat, _, _>(&qh, 1..=1, ()),
        globals.bind::<WlDataDeviceManager, _, _>(&qh, 1..=3, ()),
    ) else {
        return;
    };
    let device = manager.get_data_device(&seat, &qh, ());
    let mut state = State {
        surface: surface.protocol_id(),
        sink: Box::new(sink),
        offers: HashMap::new(),
        current: None,
        selection: None,
        position: (0.0, 0.0),
        connection: connection.clone(),
    };
    let spawned = std::thread::Builder::new().name("cpui-dnd".into()).spawn(move || {
        let _keep = (seat, manager, device);
        while queue.blocking_dispatch(&mut state).is_ok() {}
    });
    if let Err(e) = spawned {
        eprintln!("cpui: drag and drop unavailable: {e}");
    }
}

struct State {
    /// Protocol id of the window's surface.
    surface: u32,
    sink: Box<dyn Fn(DropEvent) + Send>,
    /// Offers announced and whether each has a list of URIs.
    offers: HashMap<ObjectId, bool>,
    /// The offer dragged over our surface.
    current: Option<WlDataOffer>,
    /// The clipboard's offer, which comes on the same device: destroyed when replaced.
    selection: Option<WlDataOffer>,
    /// Last position over the surface, in logical pixels.
    position: (f32, f32),
    connection: Connection,
}

impl State {
    fn end(&mut self) {
        if let Some(offer) = self.current.take() {
            self.offers.remove(&offer.id());
            offer.destroy();
        }
    }

    /// Reads the dropped offer's URIs.
    fn receive(&mut self, offer: &WlDataOffer) -> Vec<PathBuf> {
        let Ok((mut reader, writer)) = std::io::pipe() else {
            return Vec::new();
        };
        offer.receive(URI_LIST.into(), writer.as_fd());
        let _ = self.connection.flush();
        // The source writes and closes its end; ours must be closed for the read to end.
        drop(writer);
        let mut list = String::new();
        let _ = reader.read_to_string(&mut list);
        parse_uri_list(&list)
    }
}

/// Đường dẫn trong một `text/uri-list`: các dòng `file://`, bỏ dòng chú thích `#`.
pub(crate) fn parse_uri_list(list: &str) -> Vec<PathBuf> {
    list.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|uri| {
            let rest = uri.strip_prefix("file://")?;
            // `file://host/path`: chỉ nhận máy này (host trống hoặc `localhost`).
            let path = if rest.starts_with('/') { rest } else { rest.strip_prefix("localhost")? };
            let bytes: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(percent_decode(path));
            Some(PathBuf::from(bytes))
        })
        .collect()
}

fn percent_decode(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && let (Some(h), Some(l)) =
                (bytes.get(i + 1).and_then(|&b| hex(b)), bytes.get(i + 2).and_then(|&b| hex(b)))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

impl Dispatch<WlDataDevice, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::DataOffer { id } => {
                state.offers.insert(id.id(), false);
            }
            wl_data_device::Event::Enter { serial, surface, x, y, id } => {
                state.end();
                let Some(offer) = id else { return };
                if surface.id().protocol_id() != state.surface {
                    return;
                }
                let files = state.offers.get(&offer.id()).copied().unwrap_or(false);
                offer.accept(serial, files.then(|| URI_LIST.to_string()));
                if !files {
                    return;
                }
                if offer.version() >= 3 {
                    offer.set_actions(DndAction::Copy, DndAction::Copy);
                }
                state.position = (x as f32, y as f32);
                (state.sink)(DropEvent::Hover(state.position));
                state.current = Some(offer);
            }
            wl_data_device::Event::Motion { x, y, .. } => {
                if state.current.is_some() {
                    state.position = (x as f32, y as f32);
                    (state.sink)(DropEvent::Hover(state.position));
                }
            }
            wl_data_device::Event::Leave => {
                if state.current.is_some() {
                    (state.sink)(DropEvent::Cancel);
                }
                state.end();
            }
            wl_data_device::Event::Drop => {
                let Some(offer) = state.current.take() else { return };
                let paths = state.receive(&offer);
                if offer.version() >= 3 {
                    offer.finish();
                }
                state.offers.remove(&offer.id());
                offer.destroy();
                (state.sink)(if paths.is_empty() {
                    DropEvent::Cancel
                } else {
                    DropEvent::Dropped(paths, state.position)
                });
            }
            wl_data_device::Event::Selection { id } => {
                if let Some(old) = state.selection.take() {
                    state.offers.remove(&old.id());
                    old.destroy();
                }
                state.selection = id;
            }
            _ => {}
        }
    }

    event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
    ]);
}

impl Dispatch<WlDataOffer, ()> for State {
    fn event(
        state: &mut Self,
        offer: &WlDataOffer,
        event: wl_data_offer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event
            && mime_type == URI_LIST
            && let Some(files) = state.offers.get_mut(&offer.id())
        {
            *files = true;
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: <WlSeat as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlDataDeviceManager, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlDataDeviceManager,
        _: <WlDataDeviceManager as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_file_uris() {
        let list = "# comment\r\nfile:///home/u/a%20b.txt\r\nfile://localhost/tmp/%E1%BA%A3nh.png\r\nhttps://x.y/z\r\nfile://other/x\r\n";
        assert_eq!(
            parse_uri_list(list),
            [PathBuf::from("/home/u/a b.txt"), PathBuf::from("/tmp/ảnh.png")]
        );
    }
}
