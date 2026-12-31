//! [Branchpad] The count on the application's icon in the dock, by the `Update` signal of
//! `com.canonical.Unity.LauncherEntry`: read by Ubuntu's dock, Dash to Dock and KDE's task manager.
//! A dock without it ignores the signal.
//!
//! The dock drops the count once the connection that sent it closes, so a background thread keeps
//! the connection for as long as the application runs, and quitting needs no cleanup.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};

use super::dbus::{self, Writer, signal};

const INTERFACE: &str = "com.canonical.Unity.LauncherEntry";
const PATH: &str = "/com/canonical/unity/launcherentry/cpui";

/// Shows `text` on the icon of the desktop file `{app_id}.desktop`, or removes the badge. The
/// protocol has only whole numbers: any other text shows none.
pub(crate) fn set(app_id: &str, text: Option<&str>) {
    static SENDER: OnceLock<Option<Sender<(String, Option<i64>)>>> = OnceLock::new();
    let sender = SENDER.get_or_init(|| {
        let (sender, receiver) = channel();
        let spawned =
            std::thread::Builder::new().name("cpui-badge".into()).spawn(move || serve(&receiver));
        spawned.is_ok().then_some(sender)
    });
    if let Some(sender) = sender {
        let count = text.and_then(|text| text.parse().ok());
        let _ = sender.send((app_id.to_owned(), count));
    }
}

/// Sends each count, connecting at the first one and again if the connection was lost.
fn serve(counts: &Receiver<(String, Option<i64>)>) {
    let mut bus: Option<UnixStream> = None;
    let mut serial = 1;
    while let Ok((app_id, count)) = counts.recv() {
        for _ in 0..2 {
            if bus.is_none() {
                bus = dbus::connect().and_then(|mut bus| dbus::hello(&mut bus).map(|_| bus));
            }
            let Some(connected) = &mut bus else { break };
            serial += 1;
            if connected.write_all(&update(serial, &app_id, count)).is_ok() {
                break;
            }
            bus = None;
        }
    }
}

/// The signal, of type `sa{sv}`: the application and its changed properties.
fn update(serial: u32, app_id: &str, count: Option<i64>) -> Vec<u8> {
    let mut body = Writer::default();
    body.string(&format!("application://{app_id}.desktop"));
    body.array(8, |w| {
        w.entry("count", "x", |w| w.i64(count.unwrap_or(0)));
        w.entry("count-visible", "b", |w| w.bool(count.is_some()));
    });
    signal(serial, PATH, INTERFACE, "Update", "sa{sv}", body)
}

#[cfg(test)]
mod tests {
    use super::super::dbus::{Body, Kind, Message};
    use super::*;

    #[test]
    fn the_signal_carries_the_count_and_whether_it_shows() {
        for (count, number, shown) in [(Some(3), 3, 1), (None, 0, 0)] {
            let bytes = update(2, "branchpad", count);
            let message = Message::read(&mut bytes.as_slice()).unwrap();
            assert_eq!(message.kind, Kind::Signal);
            assert_eq!(message.path.as_deref(), Some(PATH));
            assert_eq!(message.member.as_deref(), Some("Update"));
            let mut body = Body::new(&message.body, message.big);
            assert_eq!(body.string(), Some("application://branchpad.desktop"));
            let mut seen = Vec::new();
            body.entries(|body, key, signature| {
                // A small little-endian `x` starts with its low word.
                if signature == "x" {
                    body.align(8);
                }
                seen.push((key.to_owned(), signature.to_owned(), body.u32()?));
                if signature == "x" {
                    body.u32()?;
                }
                Some(())
            })
            .unwrap();
            let entry = |key: &str, kind: &str, value| (key.to_owned(), kind.to_owned(), value);
            assert_eq!(
                seen,
                [entry("count", "x", number), entry("count-visible", "b", shown)]
            );
        }
    }

    /// Sends through a real session bus, for `dbus-monitor` or a dock to show:
    /// `cargo test -p cpui badge -- --ignored`.
    #[test]
    #[ignore = "needs a session bus"]
    fn sends_on_the_session_bus() {
        set("branchpad", Some("3"));
        std::thread::sleep(std::time::Duration::from_secs(3));
        set("branchpad", None);
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}
