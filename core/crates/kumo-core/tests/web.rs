//! kumo-core in the browser (wasm32): the chat cache's SQLite compiled to wasm. The platform
//! shim's own tests are native-web-rt's `tests/web.rs`. Run with
//! `CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
//!  cargo test -p kumo-core --target wasm32-unknown-unknown --test web` (in Node).
#![cfg(target_arch = "wasm32")]

use kumo_core::chat::ChatStore;
use wasm_bindgen_test::wasm_bindgen_test;

#[wasm_bindgen_test]
fn the_chat_cache_is_sqlite_in_memory() {
    let store = ChatStore::in_memory().expect("SQLite opens in wasm");
    assert!(store.channels("sp_").unwrap().is_empty());
    assert!(store.latest_messages("sp_c", 3).unwrap().is_empty());
}
