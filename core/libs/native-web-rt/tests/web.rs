//! The browser side (wasm32): timers, tasks and the clock. Run with
//! `CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
//!  cargo test -p native-web-rt --target wasm32-unknown-unknown --test web` (in Node).
#![cfg(target_arch = "wasm32")]

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use native_web_rt::{self as platform, time};
use wasm_bindgen_test::wasm_bindgen_test;

#[wasm_bindgen_test]
async fn sleep_waits_and_timeout_gives_up() {
    let start = time::Instant::now();
    time::sleep(Duration::from_millis(30)).await;
    assert!(start.elapsed() >= Duration::from_millis(25));

    let slow = time::timeout(
        Duration::from_millis(10),
        time::sleep(Duration::from_secs(5)),
    )
    .await;
    assert_eq!(slow, Err(time::Elapsed));
    assert_eq!(
        time::timeout(Duration::from_secs(1), async { 7 }).await,
        Ok(7)
    );
}

#[wasm_bindgen_test]
async fn spawned_tasks_run_and_abort() {
    let ran = Rc::new(Cell::new(0));
    let r = ran.clone();
    platform::spawn(async move { r.set(r.get() + 1) });
    let r = ran.clone();
    let task = platform::spawn(async move {
        time::sleep(Duration::from_millis(20)).await;
        r.set(r.get() + 10);
    });
    task.abort();
    time::sleep(Duration::from_millis(40)).await;
    assert_eq!(ran.get(), 1, "the first ran, the aborted one did not");
}

#[wasm_bindgen_test]
fn the_clock_reads_the_browser() {
    // 2020-01-01 in ms: std's SystemTime would panic here instead.
    assert!(platform::now_ms() > 1_577_836_800_000);
}
