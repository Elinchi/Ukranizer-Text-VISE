//! Ukrainian text as a VISE plugin (`ua_text.asi`).
//!
//! Every text the game resolves goes through one entry finder (label hash in, text entry out);
//! the caller then asks the entry for its string through slot 1 of the entry's vtable (`this`, a
//! flag, an answer whose string pointer sits at +0x18). The finder is hooked through VISE to note
//! which entry belongs to which label hash; each entry class's slot 1 is patched the first time
//! one of its entries is found, and swaps the answer's string after the original has filled it.
//!
//! Files beside the plugin: `uk.bin` (the table), optional `uk-fixes.tsv` / `uk-extra.tsv`
//! (`<hash hex>\t<text>`, win over the table), `ua-text.ini` (saved modes), `marked.tsv` (F8).
//! Data (`uk.bin`): `UATX`, u32 n, u32 hash[n] sorted, u8 flag[n] (1 = dialogue), u32 off[n],
//! then the UTF-8 strings, each NUL-terminated.

mod vise;

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_void};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use vise::{Handle, HostApi, StrView};

// Series 1.0.2.1: the text entry finder (rcx catalog, edx label hash, r8b, r9) -> entry.
const FIND_ENTRY: u64 = 0x0375_80d0;
const FIND_ENTRY_START: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
const ANSWER_STRING: usize = 0x18;
const SLOTS: usize = 64;

const ORIGINAL: u8 = 0;
const UK: u8 = 1;
const DUAL: u8 = 2;

const VK_F7: u32 = 0x76;
const VK_F8: u32 = 0x77;
const MOD_SHIFT: u32 = 1; // VISE key modifiers: bit 0 = Shift

type FindEntry = unsafe extern "system" fn(*mut u8, u32, u32, *mut u8) -> *mut u8;
type GetString = unsafe extern "system" fn(*mut u8, u32, *mut u8) -> u8;

static HOST: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_FIND: AtomicUsize = AtomicUsize::new(0);
static IMAGE: OnceLock<(usize, usize)> = OnceLock::new();
static INTERFACE: AtomicU8 = AtomicU8::new(UK);
static SUBTITLES: AtomicU8 = AtomicU8::new(DUAL);
static FIXES: OnceLock<HashMap<u32, CString>> = OnceLock::new();
static TABLE: OnceLock<Table> = OnceLock::new();
static DIR: OnceLock<PathBuf> = OnceLock::new();
static CLASSES: [(AtomicUsize, AtomicUsize); SLOTS] =
    [const { (AtomicUsize::new(0), AtomicUsize::new(0)) }; SLOTS];
static PATCHING: Mutex<()> = Mutex::new(());
static DUALS: Mutex<Option<HashMap<u32, CString>>> = Mutex::new(None);
static ENTRIES: Mutex<Option<HashMap<usize, u32>>> = Mutex::new(None);
static SHOWN: Mutex<Option<HashMap<u32, (Instant, CString, bool)>>> = Mutex::new(None);
static MENU: Mutex<[Handle; 2]> = Mutex::new([Handle { id: 0, generation: 0 }; 2]);
const SHOWN_MAX: usize = 50_000;
const MARK_WINDOW: Duration = Duration::from_secs(4);
const MARK_DIALOGUE: usize = 3;

struct Table {
    data: &'static [u8],
    n: usize,
}

impl Table {
    fn parse(data: &'static [u8]) -> Option<Self> {
        if data.len() < 8 || &data[..4] != b"UATX" {
            return None;
        }
        let n = u32::from_le_bytes(data[4..8].try_into().ok()?) as usize;
        (data.len() > 8 + n * 9).then_some(Self { data, n })
    }
    fn u32_at(&self, at: usize) -> u32 {
        u32::from_le_bytes(self.data[at..at + 4].try_into().unwrap())
    }
    fn find(&self, key: u32) -> Option<usize> {
        let (mut lo, mut hi) = (0, self.n);
        while lo < hi {
            let mid = (lo + hi) / 2;
            match self.u32_at(8 + mid * 4).cmp(&key) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return Some(mid),
            }
        }
        None
    }
    fn dialogue(&self, i: usize) -> bool {
        self.data[8 + self.n * 4 + i] == 1
    }
    fn text(&self, i: usize) -> &'static CStr {
        let off = self.u32_at(8 + self.n * 5 + i * 4) as usize;
        CStr::from_bytes_until_nul(&self.data[8 + self.n * 9 + off..]).unwrap_or(c"")
    }
}

fn host() -> Option<&'static HostApi> {
    let p = HOST.load(Ordering::Acquire);
    // SAFETY: the host table stays valid while the plugin is loaded.
    (p != 0).then(|| unsafe { &*(p as *const HostApi) })
}

fn log(level: i32, msg: &str) {
    if let Some(h) = host() {
        // SAFETY: host function with its own context.
        unsafe { (h.log)(h.ctx, level, StrView::tmp(msg)) }
    }
}

/// The folder this plugin was loaded from.
fn own_dir() -> Option<PathBuf> {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        GetModuleFileNameW, GetModuleHandleExW,
    };
    let mut module = std::ptr::null_mut();
    let mut buf = [0u16; 1024];
    // SAFETY: an address inside this module; the buffer is ours.
    unsafe {
        if GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            own_dir as *const () as *const u16,
            &mut module,
        ) == 0
        {
            return None;
        }
        let n = GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) as usize;
        PathBuf::from(String::from_utf16_lossy(&buf[..n])).parent().map(|p| p.to_path_buf())
    }
}

fn load_fixes(path: &std::path::Path) -> HashMap<u32, CString> {
    let mut map = HashMap::new();
    let Ok(text) = std::fs::read_to_string(path) else { return map };
    for line in text.lines() {
        let Some((hash, value)) = line.split_once('\t') else { continue };
        let Ok(hash) = u32::from_str_radix(hash.trim().trim_start_matches("0x"), 16) else { continue };
        if let Ok(value) = CString::new(value.replace("\\n", "~n~")) {
            map.insert(hash, value);
        }
    }
    map
}

// ---- saved modes -------------------------------------------------------------------------------

fn load_modes() {
    let Some(dir) = DIR.get() else { return };
    let Ok(text) = std::fs::read_to_string(dir.join("ua-text.ini")) else { return };
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let Ok(v) = v.trim().parse::<u8>() else { continue };
        match k.trim() {
            "interface" => INTERFACE.store(v.min(UK), Ordering::Release),
            "subtitles" => SUBTITLES.store(v.min(DUAL), Ordering::Release),
            _ => {}
        }
    }
}

fn save_modes() {
    if let Some(dir) = DIR.get() {
        let text = format!(
            "; Ukrainian text: interface 0 = original, 1 = Ukrainian; subtitles 0 = original, 1 = Ukrainian, 2 = both\ninterface={}\nsubtitles={}\n",
            INTERFACE.load(Ordering::Acquire),
            SUBTITLES.load(Ordering::Acquire)
        );
        let _ = std::fs::write(dir.join("ua-text.ini"), text);
    }
}

fn set_subtitles(v: u8) {
    SUBTITLES.store(v, Ordering::Release);
    if let Ok(mut d) = DUALS.lock() {
        d.take(); // lines made for "both" are built again
    }
}

// ---- pause menu entries ------------------------------------------------------------------------

fn interface_label() -> &'static str {
    match INTERFACE.load(Ordering::Acquire) {
        ORIGINAL => "Українізатор: інтерфейс — оригінал",
        _ => "Українізатор: інтерфейс — українська",
    }
}

fn subtitles_label() -> &'static str {
    match SUBTITLES.load(Ordering::Acquire) {
        ORIGINAL => "Українізатор: субтитри — оригінал",
        UK => "Українізатор: субтитри — українська",
        _ => "Українізатор: субтитри — обидві",
    }
}

fn register_entry(slot: usize) {
    let Some(h) = host() else { return };
    let label = if slot == 0 { interface_label() } else { subtitles_label() };
    let desc = vise::PauseEntryDesc {
        size: std::mem::size_of::<vise::PauseEntryDesc>() as u32,
        flags: 0,
        label: StrView::of(label),
        on_select: on_menu_select,
        on_command: None,
        user: slot as *mut c_void,
        icon_kind: 0,
        icon_index: 0,
        icon_key: 0,
    };
    let mut menu = MENU.lock().unwrap_or_else(|e| e.into_inner());
    if menu[slot].id != 0 {
        // SAFETY: our own handle.
        unsafe { (h.unregister_pause_entry)(h.ctx, menu[slot]) };
    }
    let mut handle = Handle::default();
    // SAFETY: the descriptor lives for the call; the label is a static string.
    let st = unsafe { (h.register_pause_entry)(h.ctx, &desc, &mut handle) };
    menu[slot] = if st == vise::OK { handle } else { Handle::default() };
    if st != vise::OK {
        drop(menu);
        log(vise::LOG_WARN, &format!("ua-text: pause menu entry not added ({st})"));
    }
}

unsafe extern "C" fn on_menu_select(user: *mut c_void, _entry: Handle) -> i32 {
    if user as usize == 0 {
        INTERFACE.store(if INTERFACE.load(Ordering::Acquire) == UK { ORIGINAL } else { UK }, Ordering::Release);
    } else {
        set_subtitles((SUBTITLES.load(Ordering::Acquire) + 1) % 3);
    }
    save_modes();
    register_entry(user as usize); // the label shows the new mode
    1
}

// ---- hot keys ----------------------------------------------------------------------------------

unsafe extern "C" fn on_key(_user: *mut c_void, vk: u32, down: i32, mods: u32) {
    if down == 0 {
        return;
    }
    match vk {
        VK_F7 if mods & MOD_SHIFT != 0 => {
            INTERFACE.store(if INTERFACE.load(Ordering::Acquire) == UK { ORIGINAL } else { UK }, Ordering::Release);
            save_modes();
            register_entry(0);
        }
        VK_F7 => {
            set_subtitles((SUBTITLES.load(Ordering::Acquire) + 1) % 3);
            save_modes();
            register_entry(1);
        }
        VK_F8 => mark(),
        _ => {}
    }
}

// ---- the hooks ---------------------------------------------------------------------------------

unsafe extern "system" fn find_entry(catalog: *mut u8, key: u32, flag: u32, extra: *mut u8) -> *mut u8 {
    // SAFETY: VISE wrote the original before the hook went live; same ABI.
    let original = unsafe { std::mem::transmute::<usize, FindEntry>(ORIGINAL_FIND.load(Ordering::Acquire)) };
    // SAFETY: the original arguments, unchanged.
    let entry = unsafe { original(catalog, key, flag, extra) };
    let known = TABLE.get().is_some_and(|t| t.find(key).is_some()) || FIXES.get().is_some_and(|f| f.contains_key(&key));
    if entry.is_null() || !known {
        return entry;
    }
    // SAFETY: a found entry is a live object whose first word is its vtable.
    let vtable = unsafe { *(entry as *const usize) };
    if original_get(vtable).is_some() || patch_class(vtable) {
        let mut entries = ENTRIES.lock().unwrap_or_else(|e| e.into_inner());
        entries.get_or_insert_with(HashMap::new).insert(entry as usize, key);
    }
    entry
}

fn original_get(vtable: usize) -> Option<usize> {
    CLASSES.iter().find_map(|(vt, orig)| (vt.load(Ordering::Acquire) == vtable).then(|| orig.load(Ordering::Acquire)))
}

fn patch_class(vtable: usize) -> bool {
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    let _guard = PATCHING.lock().unwrap_or_else(|e| e.into_inner());
    if original_get(vtable).is_some() {
        return true;
    }
    let Some(free) = CLASSES.iter().find(|(vt, _)| vt.load(Ordering::Acquire) == 0) else { return false };
    let Some(&(base, size)) = IMAGE.get() else { return false };
    let inside = |a: usize| a >= base && a < base + size;
    if !inside(vtable) {
        return false;
    }
    let slot = (vtable + 8) as *mut usize;
    // SAFETY: a vtable inside the game image; slot 1 is readable.
    let original = unsafe { std::ptr::read_volatile(slot) };
    if !inside(original) {
        return false;
    }
    free.1.store(original, Ordering::Release);
    free.0.store(vtable, Ordering::Release);
    let mut old = 0;
    // SAFETY: the slot is in the image's read-only data; 8 aligned bytes are written at once.
    unsafe {
        if VirtualProtect(slot.cast(), 8, PAGE_READWRITE, &mut old) == 0 {
            free.0.store(0, Ordering::Release);
            return false;
        }
        std::ptr::write_volatile(slot, get_string as *const () as usize);
        VirtualProtect(slot.cast(), 8, old, &mut old);
    }
    log(vise::LOG_INFO, &format!("ua-text: entry class {:#x} hooked", vtable - base));
    true
}

unsafe extern "system" fn get_string(this: *mut u8, flag: u32, answer: *mut u8) -> u8 {
    // SAFETY: `this` is a live entry of a patched class.
    let vtable = unsafe { *(this as *const usize) };
    let Some(original) = original_get(vtable) else { return 0 };
    // SAFETY: the class's own slot 1, with the original arguments.
    let ok = unsafe { std::mem::transmute::<usize, GetString>(original)(this, flag, answer) };
    if ok & 1 == 0 || answer.is_null() {
        return ok;
    }
    let key = ENTRIES.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&(this as usize)).copied());
    if let Some(key) = key {
        // SAFETY: the original filled the answer; its string pointer is at +0x18.
        unsafe { replace(key, answer.add(ANSWER_STRING) as *mut *const u8) };
    }
    ok
}

fn strip_timing(s: &[u8]) -> Vec<u8> {
    // `~sl:..~` timing parts would show the second line only with the last part.
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i..].starts_with(b"~sl:") {
            if let Some(end) = s[i + 1..].iter().position(|&c| c == b'~') {
                i += end + 2;
                out.push(b' ');
                continue;
            }
        }
        out.push(s[i]);
        i += 1;
    }
    out
}

unsafe fn replace(key: u32, string: *mut *const u8) {
    let Some(table) = TABLE.get() else { return };
    // SAFETY: the answer's string slot, filled by the original.
    let stock = unsafe { *string };
    if stock.is_null() {
        return;
    }
    // SAFETY: a filled answer holds a NUL-terminated string.
    let stock = unsafe { CStr::from_ptr(stock.cast()) };
    let i = table.find(key);
    let fix = FIXES.get().and_then(|f| f.get(&key));
    let dialogue = i.is_some_and(|i| table.dialogue(i));
    note_shown(key, dialogue, stock);
    let uk: &CStr = match (fix, i) {
        (Some(f), _) => f.as_c_str(),
        (None, Some(i)) => table.text(i),
        (None, None) => return,
    };
    if uk.is_empty() {
        return;
    }
    let mode = if dialogue { SUBTITLES.load(Ordering::Acquire) } else { INTERFACE.load(Ordering::Acquire) };
    let ptr = match mode {
        ORIGINAL => return,
        DUAL if dialogue && !stock.is_empty() => {
            let mut duals = DUALS.lock().unwrap_or_else(|e| e.into_inner());
            let line = duals.get_or_insert_with(HashMap::new).entry(key).or_insert_with(|| {
                let mut s = strip_timing(stock.to_bytes());
                s.extend_from_slice(b"~n~");
                s.extend_from_slice(&strip_timing(uk.to_bytes()));
                CString::new(s).unwrap_or_default()
            });
            // Removed only by a mode change; a CString's bytes do not move.
            line.as_ptr().cast::<u8>()
        }
        _ => uk.as_ptr().cast::<u8>(),
    };
    // SAFETY: the answer's string slot; the new string lives for the whole run.
    unsafe { *string = ptr };
}

fn note_shown(key: u32, dialogue: bool, stock: &CStr) {
    let now = Instant::now();
    let mut shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    let shown = shown.get_or_insert_with(HashMap::new);
    if let Some(e) = shown.get_mut(&key) {
        e.0 = now;
        if e.1.as_c_str() != stock {
            e.1 = stock.to_owned();
        }
        return;
    }
    if shown.len() >= SHOWN_MAX {
        let old = now.checked_sub(Duration::from_secs(60)).unwrap_or(now);
        shown.retain(|_, e| e.0 >= old);
    }
    shown.insert(key, (now, stock.to_owned(), dialogue));
}

/// F8: appends what was on screen (strings asked in the last few seconds and the last subtitles)
/// to `marked.tsv` as `time  hash  kind  original  ukrainian`, for the translators to fix.
fn mark() {
    let (Some(dir), Some(table)) = (DIR.get(), TABLE.get()) else { return };
    let now = Instant::now();
    let rows: Vec<(u32, CString, bool)> = {
        let shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
        let Some(shown) = shown.as_ref() else { return };
        let mut all: Vec<_> = shown.iter().map(|(&k, (t, s, d))| (*t, k, s.clone(), *d)).collect();
        all.sort_by(|a, b| b.0.cmp(&a.0));
        let mut dialogue = 0;
        all.into_iter()
            .filter(|(t, _, _, d)| {
                if *d {
                    dialogue += 1;
                    dialogue <= MARK_DIALOGUE
                } else {
                    now.duration_since(*t) <= MARK_WINDOW
                }
            })
            .map(|(_, k, s, d)| (k, s, d))
            .collect()
    };
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let clean = |s: &[u8]| String::from_utf8_lossy(s).replace(['\t', '\n', '\r'], " ");
    let mut out = String::new();
    for (k, stock, d) in rows {
        let uk = table.find(k).map(|i| clean(table.text(i).to_bytes())).unwrap_or_default();
        out += &format!("{secs}\t{k:08x}\t{}\t{}\t{uk}\n", if d { "dialogue" } else { "ui" }, clean(stock.to_bytes()));
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("marked.tsv")) {
        let _ = f.write_all(out.as_bytes());
    }
    log(vise::LOG_INFO, "ua-text: marked the text on screen (marked.tsv)");
}

/// Puts our detour in front of an existing `jmp rel32` hook at `target`: a stub within ±2 GiB holds an
/// absolute jump to `find_entry`, the function's first five bytes become a jump to that stub, and the old
/// jump destination becomes the "original" our detour calls.
unsafe fn chain(target: usize, next: usize) -> Result<(), &'static str> {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_FREE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE, VirtualAlloc,
        VirtualProtect, VirtualQuery,
    };
    if target % 8 > 3 {
        return Err("text finder start not patchable");
    }
    // Find free memory near the target for the stub.
    let mut stub: *mut u8 = std::ptr::null_mut();
    let lo = target.saturating_sub(0x7000_0000);
    let mut at = (target & !0xffff).saturating_sub(0x10000);
    while at > lo && stub.is_null() {
        let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { VirtualQuery(at as *const c_void, &mut mbi, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
            break;
        }
        if mbi.State == MEM_FREE {
            let p = unsafe { VirtualAlloc(at as *const c_void, 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) };
            if !p.is_null() {
                stub = p.cast();
                break;
            }
        }
        at = (mbi.AllocationBase as usize).saturating_sub(0x10000) & !0xffff;
    }
    if stub.is_null() {
        return Err("no memory near the text finder for the hook stub");
    }
    // jmp [rip+0]; dq find_entry
    let code: [u8; 6] = [0xFF, 0x25, 0, 0, 0, 0];
    unsafe {
        std::ptr::copy_nonoverlapping(code.as_ptr(), stub, 6);
        std::ptr::write_unaligned(stub.add(6) as *mut u64, find_entry as *const () as u64);
    }
    let rel = stub as i64 - (target as i64 + 5);
    if rel < i32::MIN as i64 || rel > i32::MAX as i64 {
        return Err("hook stub out of jump range");
    }
    // Publish the original before the jump goes live.
    ORIGINAL_FIND.store(next, Ordering::Release);
    let word = (target & !7) as *mut u64;
    let shift = (target % 8) * 8;
    let mut old = 0;
    unsafe {
        if VirtualProtect(word.cast(), 16, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return Err("cannot unprotect the text finder");
        }
        let cur = std::ptr::read_volatile(word);
        let patch: u64 = 0xE9 | ((rel as u32 as u64) << 8); // 5 bytes: E9 + rel32
        let mask: u64 = 0xff_ffff_ffff << shift;
        let new = (cur & !mask) | (patch << shift);
        std::sync::atomic::AtomicU64::from_ptr(word).store(new, Ordering::SeqCst);
        VirtualProtect(word.cast(), 16, old, &mut old);
    }
    log(vise::LOG_INFO, &format!("ua-text: chained in front of the existing finder hook (stub {:#x})", stub as usize));
    Ok(())
}

// ---- entry point -------------------------------------------------------------------------------

fn init(host: &'static HostApi) -> Result<usize, &'static str> {
    let cap = |name: &'static str| {
        let mut present = 0;
        // SAFETY: host function with its own context.
        unsafe { (host.query_capability)(host.ctx, StrView::of(name), &mut present) == vise::OK && present != 0 }
    };
    if !cap("hooks") {
        return Err("this VISE build has no game hooks");
    }
    let mut img = vise::TargetImageInfo { size: std::mem::size_of::<vise::TargetImageInfo>() as u32, coff_timestamp: 0, base_address: 0, image_size: 0, build: StrView { data: std::ptr::null(), len: 0 } };
    // SAFETY: a size-tagged struct of ours.
    if unsafe { (host.target_image)(host.ctx, &mut img) } != vise::OK {
        return Err("no game image matched");
    }
    IMAGE.set((img.base_address as usize, img.image_size as usize)).ok();
    let dir = own_dir().ok_or("cannot find the plugin folder")?;
    let path = std::env::var_os("UA_TEXT").map(PathBuf::from).unwrap_or_else(|| dir.join("uk.bin"));
    let data = std::fs::read(&path).map_err(|_| "uk.bin not found beside the plugin")?;
    let table = Table::parse(Box::leak(data.into_boxed_slice())).ok_or("uk.bin is not a UATX table")?;
    let n = table.n;
    TABLE.set(table).ok();
    let mut fixes = load_fixes(&dir.join("uk-extra.tsv"));
    fixes.extend(load_fixes(&dir.join("uk-fixes.tsv")));
    FIXES.set(fixes).ok();
    DIR.set(dir).ok();
    load_modes();
    let mut original: *const c_void = std::ptr::null();
    let desc = vise::HookDesc {
        size: std::mem::size_of::<vise::HookDesc>() as u32,
        flags: 0,
        target_rva: FIND_ENTRY,
        detour: find_entry as *const c_void,
        original: &mut original,
        expected: FIND_ENTRY_START.as_ptr(),
        expected_len: FIND_ENTRY_START.len() as u32,
        reserved: 0,
    };
    let mut hook = Handle::default();
    // VISE writes `original` before the hook goes live, so publish it from inside the detour's
    // first call is not needed: store it right after registration returns, and until then the
    // detour is never reached because registration has not finished.
    // SAFETY: the descriptor and `original` live for the call.
    let st = unsafe { (host.register_hook)(host.ctx, &desc, &mut hook) };
    if st == vise::OK {
        ORIGINAL_FIND.store(original as usize, Ordering::Release);
    } else {
        // VISE's own game UI hooks this finder first (its text label overrides): the function then starts
        // with VISE's jump. Chain in front of it: our detour calls VISE's, which calls the game's.
        let target = img.base_address as usize + FIND_ENTRY as usize;
        // SAFETY: the start of a function inside the matched image.
        let head = unsafe { std::slice::from_raw_parts(target as *const u8, 16) };
        let hex: String = head.iter().map(|b| format!("{b:02x} ")).collect();
        log(vise::LOG_INFO, &format!("ua-text: register_hook returned {st}; finder starts with {hex}"));
        // `jmp rel32` (E9) or `jmp [rip+0]; dq address` (FF 25 00 00 00 00), as VISE writes it.
        let next = if head[0] == 0xE9 {
            (target as i64 + 5 + i32::from_le_bytes(head[1..5].try_into().unwrap()) as i64) as usize
        } else if head[..6] == [0xFF, 0x25, 0, 0, 0, 0] {
            u64::from_le_bytes(head[6..14].try_into().unwrap()) as usize
        } else {
            return Err("text finder not found: unsupported game build");
        };
        let (base, size) = (img.base_address as usize, img.image_size as usize);
        log(vise::LOG_INFO, &format!("ua-text: finder already hooked, jump to {next:#x} ({}); chaining in front", if next >= base && next < base + size { "inside the game image" } else { "outside the game image" }));
        // SAFETY: the jump at the function start is replaced by ours atomically; `next` stays callable.
        unsafe { chain(target, next)? };
    }
    if cap("pause_menu") {
        register_entry(0);
        register_entry(1);
    }
    let mut key = Handle::default();
    // SAFETY: a static callback.
    unsafe { (host.register_key)(host.ctx, on_key, std::ptr::null_mut(), &mut key) };
    Ok(n)
}

/// # Safety
/// Called by VISE with its host table and our info struct.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vise_plugin_init(host: *const HostApi, info: *mut vise::PluginInfo) -> vise::Status {
    let (Some(host), Some(info)) = (unsafe { host.as_ref() }, unsafe { info.as_mut() }) else { return 1 };
    if host.abi_major != vise::ABI_MAJOR || host.abi_minor < vise::ABI_MINOR || !vise::has(host, std::mem::size_of::<HostApi>()) {
        return 2;
    }
    info.size = std::mem::size_of::<vise::PluginInfo>() as u32;
    info.abi_major = vise::ABI_MAJOR;
    info.abi_minor = vise::ABI_MINOR;
    info.name = StrView::of("Ukrainian text (Українізатор)");
    info.version = StrView::of(env!("CARGO_PKG_VERSION"));
    info.author = StrView::of("Elinchi");
    HOST.store(host as *const HostApi as usize, Ordering::Release);
    match init(host) {
        Ok(n) => {
            log(vise::LOG_INFO, &format!("ua-text: {n} strings loaded (F7 subtitles, Shift+F7 interface, F8 mark; pause menu entries)"));
            vise::OK
        }
        Err(e) => {
            log(vise::LOG_ERROR, &format!("ua-text: {e}"));
            vise::ERR_UNAVAILABLE
        }
    }
}
