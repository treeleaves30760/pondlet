//! *(step 7)* How fast [`Screen`] interprets output - `peek`, the TUI's
//! preview and the page's terminal rows all feed it - so that teaching it
//! colours and attributes is seen not to slow it. Prints the rate for plain
//! text, for coloured output and for a full-screen redraw; the floor it
//! asserts is far below what any machine does, so it only catches a
//! pathological slowdown. The numbers are compared by hand before and after
//! a change (the step 7 report has both).

use std::time::Instant;

use pondlet_term::screen::Screen;

fn rate(name: &str, chunk: &[u8], times: usize) -> f64 {
    let mut screen = Screen::new(120, 40);
    // Warm up.
    screen.feed(chunk);
    let started = Instant::now();
    for _ in 0..times {
        screen.feed(chunk);
    }
    let seconds = started.elapsed().as_secs_f64();
    let megabytes = (chunk.len() * times) as f64 / 1_000_000.0;
    let rate = megabytes / seconds;
    println!("screen feed, {name}: {rate:.1} MB/s ({megabytes:.1} MB in {seconds:.3} s)");
    // Keep the screen alive so nothing is optimised away.
    assert!(!screen.rows().is_empty());
    rate
}

#[test]
fn screen_feed_rates() {
    let mut plain = Vec::new();
    for line in 0..200 {
        plain.extend_from_slice(
            format!(
                "line {line}: the quick brown fox jumps over the lazy dog, again and again\r\n"
            )
            .as_bytes(),
        );
    }
    let mut coloured = Vec::new();
    for line in 0..200 {
        coloured.extend_from_slice(
            format!(
                "\x1b[1;32mok\x1b[0m \x1b[38;5;{}mtest {line}\x1b[0m \x1b[38;2;10;200;{}m✓ passed\x1b[m \x1b[2mdim\x1b[22m \x1b[7minv\x1b[27m\r\n",
                line % 256,
                line % 256
            )
            .as_bytes(),
        );
    }
    let mut redraw = Vec::new();
    for frame in 0..20 {
        redraw.extend_from_slice(b"\x1b[H\x1b[2J");
        for row in 1..=40 {
            redraw.extend_from_slice(
                format!(
                    "\x1b[{row};1H\x1b[44;97m {frame:>3} \x1b[0m\x1b[K row {row} of a full-screen program 完成 ●"
                )
                .as_bytes(),
            );
        }
    }
    let floor = 1.0;
    assert!(rate("plain lines", &plain, 200) > floor);
    assert!(rate("coloured lines", &coloured, 200) > floor);
    assert!(rate("full-screen redraws", &redraw, 200) > floor);
}
