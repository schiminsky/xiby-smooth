//! Diagnóstico de memória (só com SMOOTH_MEM=1): quanto o Rust guarda, por thread que alocou.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering::Relaxed};
use std::sync::Mutex;

pub struct Counting;
static TOTAL: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);
static ON: AtomicUsize = AtomicUsize::new(0);
const SLOTS: usize = 128;
static BY: [AtomicIsize; SLOTS] = [const { AtomicIsize::new(0) }; SLOTS];
static NAMES: Mutex<Vec<String>> = Mutex::new(Vec::new());
thread_local! { static SLOT: Cell<usize> = const { Cell::new(usize::MAX) }; static IN: Cell<bool> = const { Cell::new(false) }; }

fn slot() -> usize {
    SLOT.try_with(|s| {
        if s.get() == usize::MAX {
            if IN.with(|i| i.replace(true)) {
                return 0;
            }
            let name = std::thread::current().name().unwrap_or("?").to_string();
            let mut n = NAMES.lock().unwrap();
            if n.is_empty() {
                n.push("(outros)".into());
            }
            let i = n.iter().position(|x| *x == name).unwrap_or_else(|| {
                n.push(name);
                n.len() - 1
            });
            s.set(if i < SLOTS { i } else { 0 });
            IN.with(|f| f.set(false));
        }
        s.get()
    })
    .unwrap_or(0)
}
fn note(d: isize) {
    // Off unless asked for: one load per allocation.
    if ON.load(Relaxed) == 0 {
        return;
    }
    let t = TOTAL.fetch_add(d, Relaxed) + d;
    if t > PEAK.load(Relaxed) {
        PEAK.store(t, Relaxed);
    }
    BY[slot()].fetch_add(d, Relaxed);
}
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = System.alloc(l);
        if !p.is_null() {
            note(l.size() as isize);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l);
        note(-(l.size() as isize));
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        let p = System.alloc_zeroed(l);
        if !p.is_null() {
            note(l.size() as isize);
        }
        p
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let q = System.realloc(p, l, n);
        if !q.is_null() {
            note(n as isize - l.size() as isize);
        }
        q
    }
}

pub fn start() {
    if std::env::var_os("SMOOTH_MEM").is_none() {
        return;
    }
    ON.store(1, Relaxed);
    let _ = std::thread::Builder::new().name("mem-report".into()).spawn(|| loop {
        std::thread::sleep(std::time::Duration::from_secs(2));
        let mb = |b: isize| b as f64 / 1048576.0;
        let pics = &smooth_compose::painter::PICTURES;
        let mut out =
            format!("rust agora {:.1} MB  pico {:.1} MB  imagens {} = {:.1} MB\n", mb(TOTAL.load(Relaxed)), mb(PEAK.load(Relaxed)), pics[1].load(Relaxed), mb(pics[0].load(Relaxed) as isize));
        let names = NAMES.lock().unwrap().clone();
        let mut rows: Vec<(isize, String)> = names.iter().enumerate().map(|(i, n)| (BY[i].load(Relaxed), n.clone())).collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.0));
        for (b, n) in rows {
            out += &format!("{:9.2}  {n}\n", mb(b));
        }
        let _ = std::fs::write(smooth_platform::util::data_dir().join("memoria.txt"), out);
    });
}
