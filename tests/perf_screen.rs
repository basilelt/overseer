use overseer::screen::Screen;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;

thread_local! {
    static BYTES: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let _ = BYTES.try_with(|b| b.set(b.get() + l.size()));
        System.alloc(l)
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l)
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn allocated(unit: &str, times: usize) -> usize {
    let mut s = Screen::new(1000, 1000, 0);
    let bytes = unit.repeat(times).into_bytes();
    let before = BYTES.with(Cell::get);
    s.advance(&bytes);
    BYTES.with(Cell::get) - before - bytes.len()
}

#[test]
fn clearing_and_scrolling_the_screen_allocate_nothing_per_cell() {
    for unit in [
        "\x1bc",
        "x\x1bc",
        "\x1b[2J",
        "\x1b[?1049h\x1b[?1049l",
        "\x1b[1000S",
        "\x1b[1000T",
        "\x1b[1000L",
        "\r\n",
    ] {
        let (once, many) = (allocated(unit, 100), allocated(unit, 1000));
        assert!(many <= once * 10 + 4096, "{unit:?}: {once} then {many}");
        assert!(many <= 1000 * 400, "{unit:?}: {many} bytes for 1000");
    }
}
