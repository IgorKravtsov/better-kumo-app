//! `kumo-fake [PORT]`: serves the default world until Ctrl-C, for trying an app against it by
//! hand. Prints the environment variable and sign-in link to use:
//!
//! ```sh
//! cargo run -p kumo-fake -- 8790
//! KUMO_BACKEND_URL=http://127.0.0.1:8790 KUMO_DATA_DIR="$(mktemp -d)" \
//!   target/debug/kumo 'kumospace://login?token=fake-login-token'
//! ```

use std::net::SocketAddr;

use kumo_fake::{Fake, World};

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let port: u16 = match std::env::args().nth(1) {
        Some(p) => p.parse().map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "usage: kumo-fake [PORT]")
        })?,
        None => 8790,
    };
    let fake = Fake::start_on(World::default(), SocketAddr::from(([127, 0, 0, 1], port))).await?;
    let (email, password) = fake.world(|w| (w.account.email.clone(), w.account.password.clone()));
    println!("kumo-fake on {}", fake.url());
    println!("  KUMO_BACKEND_URL={}", fake.url());
    println!("  sign-in link: {}", fake.login_link());
    println!("  or email {email}, password {password}");
    tokio::signal::ctrl_c().await?;
    let unhandled = fake.unhandled();
    if !unhandled.is_empty() {
        println!("requests kumo-fake does not serve:");
        for r in unhandled {
            println!("  {r}");
        }
    }
    Ok(())
}
