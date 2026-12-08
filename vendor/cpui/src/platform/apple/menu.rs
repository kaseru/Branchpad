//! [Branchpad] Thanh menu macOS (NSMenu) dựng từ [`NativeMenu`], và file mở từ Finder / Dock
//! (`application:openURLs:` của application delegate).

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::OnceLock;

use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Imp, Sel};
use objc2::{class, msg_send, sel};

use super::clipboard::ns_string;
use super::delegate::add_to_delegate;
use super::rust_string;
use crate::input::{Key, KeyCode, Shortcut};
use crate::native::{NativeItem, NativeMenu, push_opened_files};

/// `NSEventModifierFlags`.
const SHIFT: usize = 1 << 17;
const CONTROL: usize = 1 << 18;
const OPTION: usize = 1 << 19;
const COMMAND: usize = 1 << 20;

/// Phím tắt của các mục (chỉ số = `tag` của mục) và nơi báo mục được chọn.
static CHOSEN: OnceLock<(Vec<Shortcut>, Box<dyn Fn(Shortcut) + Send + Sync>)> = OnceLock::new();
/// Báo có file mới từ `application:openURLs:`.
static OPENED: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Dựng thanh menu thay menu mặc định của winit; `chosen` nhận phím tắt của mục được chọn bằng chuột. Gọi một
/// lần, trên luồng chính, sau `applicationDidFinishLaunching:` (winit dựng menu mặc định ở đó).
pub(crate) fn set_menu_bar(menus: &[NativeMenu], chosen: impl Fn(Shortcut) + Send + Sync + 'static) {
    let keys: Vec<Shortcut> = (menus.iter().flat_map(|m| &m.items))
        .filter_map(|i| match i {
            NativeItem::Key(_, s) => Some(*s),
            _ => None,
        })
        .collect();
    if menus.is_empty() || CHOSEN.set((keys, Box::new(chosen))).is_err() {
        return;
    }
    let Some(class) = target_class() else {
        return;
    };
    // SAFETY: public AppKit methods on the main thread. The target lives for the whole process:
    // menus hold their delegate and their items' target weakly. Items and menus are retained by
    // the menu they are added to.
    unsafe {
        let target: Retained<AnyObject> = msg_send![class, new];
        let target = Retained::into_raw(target);
        let bar = new_menu("");
        let mut tag = 0isize;
        for (index, menu) in menus.iter().enumerate() {
            let sub = new_menu(&menu.title);
            // Menu app: AppKit xử lý phím tắt. Menu khác: chỉ hiện, phím vào cửa sổ (xem `has_key`).
            if index > 0 {
                let _: () = msg_send![&*sub, setDelegate: target];
            }
            for item in &menu.items {
                let entry = match item {
                    NativeItem::Separator => {
                        let sep: *mut AnyObject = msg_send![class!(NSMenuItem), separatorItem];
                        let _: () = msg_send![&*sub, addItem: sep];
                        continue;
                    }
                    NativeItem::Key(title, shortcut) => {
                        let (key, mask) = key_equivalent(*shortcut);
                        let entry = new_item(title, Some(sel!(cpuiMenuItem:)), &key, mask);
                        let _: () = msg_send![&*entry, setTarget: target];
                        let _: () = msg_send![&*entry, setTag: tag];
                        tag += 1;
                        entry
                    }
                    NativeItem::Hide(title) => new_item(title, Some(sel!(hide:)), "h", COMMAND),
                    NativeItem::HideOthers(title) => {
                        new_item(title, Some(sel!(hideOtherApplications:)), "h", COMMAND | OPTION)
                    }
                    NativeItem::ShowAll(title) => new_item(title, Some(sel!(unhideAllApplications:)), "", 0),
                    NativeItem::Quit(title) => new_item(title, Some(sel!(terminate:)), "q", COMMAND),
                };
                let _: () = msg_send![&*sub, addItem: &*entry];
            }
            let holder = new_item(&menu.title, None, "", 0);
            let _: () = msg_send![&*holder, setSubmenu: &*sub];
            let _: () = msg_send![&*bar, addItem: &*holder];
        }
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, setMainMenu: &*bar];
    }
}

/// Nhận `application:openURLs:` (Open With, thả lên icon Dock, `open -a`): đường dẫn vào hàng chờ của
/// [`take_opened_files`](crate::take_opened_files), rồi gọi `opened`. Gọi trên luồng chính trước khi vòng sự kiện
/// chạy, để nhận cả file mở app.
pub(crate) fn handle_open_files(opened: impl Fn() + Send + Sync + 'static) {
    if OPENED.set(Box::new(opened)).is_err() {
        return;
    }
    type OpenUrls = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject);
    // SAFETY: on the main thread; the signature matches `OpenUrls` and the encoding (void; self,
    // _cmd, application, URL array).
    unsafe {
        let imp = std::mem::transmute::<OpenUrls, Imp>(open_urls);
        add_to_delegate(sel!(application:openURLs:), imp, c"v@:@@");
    }
}

extern "C-unwind" fn open_urls(_: *mut AnyObject, _: Sel, _: *mut AnyObject, urls: *mut AnyObject) {
    // SAFETY: AppKit passes an NSArray of NSURL; each element and its path are null-checked and
    // copied at once.
    let paths: Vec<PathBuf> = unsafe {
        let Some(urls) = urls.as_ref() else {
            return;
        };
        let count: usize = msg_send![urls, count];
        (0..count)
            .filter_map(|i| {
                let url: *mut AnyObject = msg_send![urls, objectAtIndex: i];
                let url = url.as_ref()?;
                let file: Bool = msg_send![url, isFileURL];
                let path: *mut AnyObject = msg_send![url, path];
                file.as_bool().then(|| PathBuf::from(rust_string(path)))
            })
            .collect()
    };
    if paths.is_empty() {
        return;
    }
    push_opened_files(paths);
    if let Some(opened) = OPENED.get() {
        opened();
    }
}

/// `keyEquivalent` và `keyEquivalentModifierMask` của một phím tắt.
fn key_equivalent(s: Shortcut) -> (String, usize) {
    let key = match s.key {
        KeyCode::Char(c) => c.to_string(),
        // Mã chữ của AppKit: ⌫ là NSDeleteCharacter, ⌦ / mũi tên là NSFunctionKey.
        KeyCode::Named(named) => match named {
            Key::Backspace => '\u{7f}',
            Key::Delete => '\u{f728}',
            Key::Enter => '\r',
            Key::Tab => '\t',
            Key::Space => ' ',
            Key::Escape => '\u{1b}',
            Key::Up => '\u{f700}',
            Key::Down => '\u{f701}',
            Key::Left => '\u{f702}',
            Key::Right => '\u{f703}',
            _ => return (String::new(), 0),
        }
        .to_string(),
    };
    let m = s.mods;
    let mask = [(m.cmd, COMMAND), (m.ctrl, CONTROL), (m.alt, OPTION), (m.shift, SHIFT)]
        .into_iter()
        .filter(|(on, _)| *on)
        .fold(0, |acc, (_, bit)| acc | bit);
    (key, mask)
}

/// # Safety
///
/// On the main thread.
unsafe fn new_menu(title: &str) -> Retained<AnyObject> {
    let title = ns_string(title).expect("NSString");
    // SAFETY: guaranteed by the caller; `alloc` is initialized at once.
    unsafe {
        let menu: Allocated<AnyObject> = msg_send![class!(NSMenu), alloc];
        msg_send![menu, initWithTitle: &*title]
    }
}

/// # Safety
///
/// On the main thread.
unsafe fn new_item(title: &str, action: Option<Sel>, key: &str, mask: usize) -> Retained<AnyObject> {
    let (title, key) = (ns_string(title).expect("NSString"), ns_string(key).expect("NSString"));
    // SAFETY: guaranteed by the caller; `alloc` is initialized at once.
    unsafe {
        let item: Allocated<AnyObject> = msg_send![class!(NSMenuItem), alloc];
        let item: Retained<AnyObject> =
            msg_send![item, initWithTitle: &*title, action: action, keyEquivalent: &*key];
        if mask != 0 {
            let _: () = msg_send![&*item, setKeyEquivalentModifierMask: mask];
        }
        item
    }
}

/// Đích của các mục menu và delegate của menu (không xử lý phím tắt).
fn target_class() -> Option<&'static AnyClass> {
    static CLASS: OnceLock<Option<&'static AnyClass>> = OnceLock::new();
    *CLASS.get_or_init(|| {
        let mut builder = ClassBuilder::new(c"CpuiMenuTarget", class!(NSObject))?;
        type Chosen = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);
        type HasKey = extern "C-unwind" fn(
            *mut AnyObject,
            Sel,
            *mut AnyObject,
            *mut AnyObject,
            *mut *mut AnyObject,
            *mut c_void,
        ) -> Bool;
        // SAFETY: the signatures match `Chosen` (void; self, _cmd, sender) and
        // `menuHasKeyEquivalent:forEvent:target:action:` (BOOL; self, _cmd, menu, event, id*, SEL*, the
        // last unread so passed as an untyped pointer).
        unsafe {
            builder.add_method(sel!(cpuiMenuItem:), chosen as Chosen);
            builder.add_method(sel!(menuHasKeyEquivalent:forEvent:target:action:), has_key as HasKey);
        }
        Some(builder.register())
    })
}

extern "C-unwind" fn chosen(_: *mut AnyObject, _: Sel, sender: *mut AnyObject) {
    // SAFETY: `sender` is the chosen NSMenuItem, null-checked.
    let Some(tag) = (unsafe { sender.as_ref() }).map(|s| unsafe { msg_send![s, tag] }) else {
        return;
    };
    let tag: isize = tag;
    if let Some((keys, chosen)) = CHOSEN.get()
        && let Some(&key) = usize::try_from(tag).ok().and_then(|t| keys.get(t))
    {
        chosen(key);
    }
}

/// Menu không nhận phím tắt: phím đi vào cửa sổ như khi không có menu.
extern "C-unwind" fn has_key(
    _: *mut AnyObject,
    _: Sel,
    _: *mut AnyObject,
    _: *mut AnyObject,
    _: *mut *mut AnyObject,
    _: *mut c_void,
) -> Bool {
    Bool::NO
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_equivalents() {
        let k = |s: &str| key_equivalent(Shortcut::parse(s).unwrap());
        assert_eq!(k("mod-shift-u"), ("u".into(), COMMAND | SHIFT));
        assert_eq!(k("ctrl-shift-d"), ("d".into(), CONTROL | SHIFT));
        assert_eq!(k("mod-backspace"), ("\u{7f}".into(), COMMAND));
        assert_eq!(k("mod-alt-left"), ("\u{f702}".into(), COMMAND | OPTION));
        assert_eq!(k("mod-,"), (",".into(), COMMAND));
    }
}
