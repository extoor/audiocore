//! macOS: the service with an icon in the menu bar (`quasar-sink tray`, the launchd agent of
//! `quasar-sink service`). As the icon by the clock on Windows (tray.rs): its tip and menu
//! say what the service does (the DAC free, playing on it and how, an error), the menu opens
//! the log, pairs a browser again, starts it at login or not, and quits. One per user (a
//! lock beside the token): a second start does nothing. Without a screen (an SSH session,
//! no one logged in) — the service alone.
//!
//! AppKit through the Objective-C runtime, opened at run time (`dlopen`), as CoreAudio is:
//! the program builds without the macOS SDK.
#![allow(unsafe_code)] // the Objective-C runtime

use crate::status::{self, Status};
use anyhow::{Context, Result, anyhow};
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::Path;
use std::sync::OnceLock;

type Id = *mut c_void;
type Sel = *const c_void;

/// The runtime's functions. `objc_msgSend` is kept as an address, called through the type of
/// each message (`msg!`): on arm64 it may not be called as a variadic function.
struct Rt {
    class: unsafe extern "C" fn(*const c_char) -> Id,
    sel: unsafe extern "C" fn(*const c_char) -> Sel,
    send: usize,
    alloc_pair: unsafe extern "C" fn(Id, *const c_char, usize) -> Id,
    add_method: unsafe extern "C" fn(Id, Sel, *const c_void, *const c_char) -> i8,
    register_pair: unsafe extern "C" fn(Id),
    pool_push: unsafe extern "C" fn() -> *mut c_void,
}

/// A message to `$obj`: `$sel`, its arguments with their C types, and what it returns.
macro_rules! msg {
    ($obj:expr, $sel:expr $(, $a:expr => $t:ty)* ; $ret:ty) => {{
        let rt = rt();
        // SAFETY: objc_msgSend called as the method's C function (the caller names its
        // types); the object is one of AppKit's or ours
        #[allow(unused_unsafe)] // also inside the runtime's other calls
        let r = unsafe {
            let f: unsafe extern "C" fn(Id, Sel $(, $t)*) -> $ret = std::mem::transmute(rt.send);
            f($obj, (rt.sel)(CStr::as_ptr($sel)) $(, $a)*)
        };
        r
    }};
}

static RT: OnceLock<Rt> = OnceLock::new();

fn rt() -> &'static Rt {
    RT.get().expect("the runtime is loaded first")
}

// the fields' types are the transmutes' annotations
#[allow(clippy::missing_transmute_annotations)]
fn load() -> Result<()> {
    let open = |path: &CStr| {
        // SAFETY: a valid C string; the handle is kept for the program's life
        let h = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL) };
        if h.is_null() {
            Err(anyhow!("{}: не загружается", path.to_string_lossy()))
        } else {
            Ok(h)
        }
    };
    let objc = open(c"/usr/lib/libobjc.A.dylib")?;
    // its classes registered with the runtime
    open(c"/System/Library/Frameworks/AppKit.framework/AppKit")?;
    let sym = |name: &CStr| {
        // SAFETY: an open handle and a valid C string
        let p = unsafe { libc::dlsym(objc, name.as_ptr()) };
        if p.is_null() {
            Err(anyhow!("нет функции {}", name.to_string_lossy()))
        } else {
            Ok(p)
        }
    };
    // SAFETY: each symbol is the C function of that signature (objc/runtime.h, objc/message.h)
    let rt = unsafe {
        Rt {
            class: std::mem::transmute(sym(c"objc_getClass")?),
            sel: std::mem::transmute(sym(c"sel_registerName")?),
            send: sym(c"objc_msgSend")? as usize,
            alloc_pair: std::mem::transmute(sym(c"objc_allocateClassPair")?),
            add_method: std::mem::transmute(sym(c"class_addMethod")?),
            register_pair: std::mem::transmute(sym(c"objc_registerClassPair")?),
            pool_push: std::mem::transmute(sym(c"objc_autoreleasePoolPush")?),
        }
    };
    let _ = RT.set(rt);
    Ok(())
}

/// A session with a screen: the window server answers for this user.
fn screen() -> bool {
    let cg = c"/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics";
    let cf = c"/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation";
    // SAFETY: valid C strings; the functions are CoreGraphics' and CoreFoundation's of these
    // signatures (CGSession.h, CFBase.h); the dictionary is released
    unsafe {
        let (g, f) = (
            libc::dlopen(cg.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL),
            libc::dlopen(cf.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL),
        );
        if g.is_null() || f.is_null() {
            return false;
        }
        let (copy, release) = (
            libc::dlsym(g, c"CGSessionCopyCurrentDictionary".as_ptr()),
            libc::dlsym(f, c"CFRelease".as_ptr()),
        );
        if copy.is_null() || release.is_null() {
            return false;
        }
        let copy: unsafe extern "C" fn() -> *const c_void = std::mem::transmute(copy);
        let release: unsafe extern "C" fn(*const c_void) = std::mem::transmute(release);
        let d = copy();
        if d.is_null() {
            return false;
        }
        release(d);
        true
    }
}

fn class(name: &CStr) -> Id {
    // SAFETY: a valid C string
    unsafe { (rt().class)(name.as_ptr()) }
}

/// An `NSString` (autoreleased).
fn ns(s: &str) -> Id {
    let c = CString::new(s.replace('\0', "")).unwrap_or_default();
    msg!(class(c"NSString"), c"stringWithUTF8String:", c.as_ptr() => *const c_char; Id)
}

fn new(name: &CStr) -> Id {
    let o = msg!(class(name), c"alloc"; Id);
    msg!(o, c"init"; Id)
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Size {
    w: f64,
    h: f64,
}

/// The language of the menu: the user's first (`uk`, `ru`, else English).
fn lang() -> &'static str {
    let langs = msg!(class(c"NSLocale"), c"preferredLanguages"; Id);
    if langs.is_null() {
        return "en";
    }
    let first = msg!(langs, c"firstObject"; Id);
    if first.is_null() {
        return "en";
    }
    let p = msg!(first, c"UTF8String"; *const c_char);
    if p.is_null() {
        return "en";
    }
    // SAFETY: the string's own NUL-terminated bytes, read before the pool drains
    let l = unsafe { CStr::from_ptr(p) }.to_string_lossy();
    if l.starts_with("uk") {
        "uk"
    } else if l.starts_with("ru") {
        "ru"
    } else {
        "en"
    }
}

thread_local! {
    /// The icon's button, the menu's line of the state and its "Start at login".
    static ITEMS: Cell<(Id, Id, Id)> = const { Cell::new((std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut())) };
    /// What the icon says now: not set again while it is the same.
    static SHOWN: RefCell<String> = const { RefCell::new(String::new()) };
    static WORDS: Cell<Option<&'static status::Words>> = const { Cell::new(None) };
}

fn words() -> &'static status::Words {
    WORDS
        .with(|w| w.get())
        .unwrap_or_else(|| status::words("en"))
}

extern "C" fn tick(_this: Id, _cmd: Sel, _timer: Id) {
    let now = status::line(&status::get(), words());
    let changed = SHOWN.with(|s| {
        let mut s = s.borrow_mut();
        (*s != now).then(|| *s = now.clone()).is_some()
    });
    if changed {
        let (button, state, _) = ITEMS.with(Cell::get);
        msg!(state, c"setTitle:", ns(&now) => Id; ());
        msg!(button, c"setToolTip:", ns(&format!("quasar-sink — {now}")) => Id; ());
    }
}

extern "C" fn pair(_this: Id, _cmd: Sel, _sender: Id) {
    crate::serve::pair_again();
}

extern "C" fn log(_this: Id, _cmd: Sel, _sender: Id) {
    if let Ok(p) = crate::launchd::log() {
        // Console, the system's viewer of logs
        let _ = std::process::Command::new("/usr/bin/open")
            .arg("-a")
            .arg("Console")
            .arg(p)
            .spawn();
    }
}

extern "C" fn login(_this: Id, _cmd: Sel, _sender: Id) {
    if let Err(e) = crate::launchd::set_at_login(!crate::launchd::at_login()) {
        qlog::warn!("{e:#}");
    }
    let (_, _, item) = ITEMS.with(Cell::get);
    msg!(item, c"setState:", isize::from(crate::launchd::at_login()) => isize; ());
}

extern "C" fn quit(_this: Id, _cmd: Sel, _sender: Id) {
    qlog::info!("значок: выход");
    // the agent's: taken out of launchd until the next login (else it starts it again)
    if std::env::var("XPC_SERVICE_NAME").as_deref() == Ok(crate::launchd::LABEL) {
        let job = format!("{}/{}", crate::launchd::domain(), crate::launchd::LABEL);
        let _ = std::process::Command::new("/bin/launchctl")
            .args(["bootout", &job])
            .status();
    }
    std::process::exit(0)
}

/// The icon and its menu; then AppKit's loop, until the process ends.
fn show() -> Result<()> {
    let rt = rt();
    // SAFETY: no arguments; the pool is never drained: what it holds lives as long as the icon
    unsafe { (rt.pool_push)() };
    WORDS.with(|w| w.set(Some(status::words(lang()))));
    let w = words();
    // the menu's target: a class of ours with a method for each item
    // SAFETY: a new class under NSObject, its methods C functions of type "v@:@"
    let target = unsafe {
        let cls = (rt.alloc_pair)(class(c"NSObject"), c"QuasarSinkMenu".as_ptr(), 0);
        if cls.is_null() {
            return Err(anyhow!("значок: класс меню не создаётся"));
        }
        let methods: [(&CStr, extern "C" fn(Id, Sel, Id)); 5] = [
            (c"tick:", tick),
            (c"pair:", pair),
            (c"log:", log),
            (c"login:", login),
            (c"quit:", quit),
        ];
        for (name, f) in methods {
            (rt.add_method)(
                cls,
                (rt.sel)(name.as_ptr()),
                f as *const c_void,
                c"v@:@".as_ptr(),
            );
        }
        (rt.register_pair)(cls);
        new(c"QuasarSinkMenu")
    };
    let app = msg!(class(c"NSApplication"), c"sharedApplication"; Id);
    // no Dock icon, no menu of its own: only the icon in the menu bar
    msg!(app, c"setActivationPolicy:", 1isize => isize; i8);
    let bar = msg!(class(c"NSStatusBar"), c"systemStatusBar"; Id);
    let item = msg!(bar, c"statusItemWithLength:", -1.0f64 => f64; Id);
    msg!(item, c"retain"; Id);
    let button = msg!(item, c"button"; Id);
    if button.is_null() {
        return Err(anyhow!("значок: строка меню не даёт места"));
    }
    // the extension's picture, 18 points high
    static PNG: &[u8] = include_bytes!("../extension/icons/48.png");
    let data = msg!(class(c"NSData"), c"dataWithBytes:length:",
        PNG.as_ptr() => *const u8, PNG.len() => usize; Id);
    let image = msg!(msg!(class(c"NSImage"), c"alloc"; Id), c"initWithData:", data => Id; Id);
    if image.is_null() {
        msg!(button, c"setTitle:", ns("quasar-sink") => Id; ());
    } else {
        msg!(image, c"setSize:", Size { w: 18.0, h: 18.0 } => Size; ());
        msg!(button, c"setImage:", image => Id; ());
    }
    let menu = new(c"NSMenu");
    let add = |title: &str, action: Option<&CStr>| {
        let sel = action.map_or(std::ptr::null(), |a| {
            // SAFETY: a valid C string
            unsafe { (rt.sel)(a.as_ptr()) }
        });
        let i = msg!(msg!(class(c"NSMenuItem"), c"alloc"; Id), c"initWithTitle:action:keyEquivalent:",
            ns(title) => Id, sel => Sel, ns("") => Id; Id);
        if action.is_some() {
            msg!(i, c"setTarget:", target => Id; ());
        }
        msg!(menu, c"addItem:", i => Id; ());
        i
    };
    let separator = || {
        let s = msg!(class(c"NSMenuItem"), c"separatorItem"; Id);
        msg!(menu, c"addItem:", s => Id; ());
    };
    // the lines without an action are shown grey (the menu enables what has one)
    add(&status::version(), None);
    let now = status::line(&status::get(), w);
    let state = add(&now, None);
    separator();
    add(w.pair, Some(c"pair:"));
    add(w.log, Some(c"log:"));
    let at_login = add(w.at_sign_in, Some(c"login:"));
    msg!(at_login, c"setState:", isize::from(crate::launchd::at_login()) => isize; ());
    separator();
    add(w.quit, Some(c"quit:"));
    msg!(item, c"setMenu:", menu => Id; ());
    msg!(button, c"setToolTip:", ns(&format!("quasar-sink — {now}")) => Id; ());
    SHOWN.with(|s| *s.borrow_mut() = now);
    ITEMS.with(|i| i.set((button, state, at_login)));
    // the state follows the service: once a second, set only when it changed
    // SAFETY: a valid C string
    let sel = unsafe { (rt.sel)(c"tick:".as_ptr()) };
    msg!(class(c"NSTimer"), c"scheduledTimerWithTimeInterval:target:selector:userInfo:repeats:",
        1.0f64 => f64, target => Id, sel => Sel, std::ptr::null_mut() => Id, 1i8 => i8; Id);
    qlog::info!("значок в строке меню");
    msg!(app, c"run"; ());
    Ok(())
}

/// One per user: a lock on a file beside the token, held while the process lives.
fn alone(token_file: &str) -> Result<bool> {
    use std::os::fd::AsRawFd;
    let dir = Path::new(token_file).parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("tray.lock"))
        .context("tray.lock")?;
    // SAFETY: an open file's descriptor
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Ok(false);
    }
    // the lock goes with the process
    std::mem::forget(f);
    Ok(true)
}

pub fn run(o: crate::serve::Options, token_file: &str) -> Result<()> {
    if !alone(token_file)? {
        qlog::info!("значок уже есть");
        return Ok(());
    }
    if std::fs::metadata(token_file).is_err() {
        if let Some(dir) = Path::new(token_file).parent() {
            std::fs::create_dir_all(dir)?;
        }
        crate::serve::write_token(token_file)?;
        qlog::info!("токен спаривания создан: {token_file}");
    }
    let mut o = o;
    o.token = crate::serve::read_token(token_file)?;
    // the extension's way to this service (see browser::ensure)
    crate::browser::ensure();
    if !screen() {
        qlog::info!("без значка: нет сеанса с экраном");
        return crate::serve::serve(o);
    }
    if let Err(e) = load() {
        qlog::warn!("без значка: {e:#}");
        return crate::serve::serve(o);
    }
    let service = std::thread::Builder::new()
        .name("serve".into())
        .spawn(move || {
            if let Err(e) = crate::serve::serve(o) {
                qlog::error!("{e:#}");
                status::set(Status::Error(format!("{e:#}")));
            }
        })
        .context("поток службы")?;
    if let Err(e) = show() {
        qlog::warn!("без значка: {e:#}");
    }
    // the service goes on without the icon
    let _ = service.join();
    Ok(())
}
