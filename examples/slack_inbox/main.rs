//! One installation, a private local inbox and one fixed response to an admitted ping.
#[cfg(unix)]
mod host;
#[cfg(all(test, unix))]
mod tests;

#[cfg(unix)]
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    host::run().await
}

#[cfg(not(unix))]
fn main() {
    eprintln!("The Slack inbox example requires a private Unix directory.");
    std::process::exit(1);
}
