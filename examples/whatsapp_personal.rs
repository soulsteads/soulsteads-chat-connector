//! One owner-authorized WhatsApp link with a single allowlisted test contact.
#[cfg(not(unix))]
fn main() {
    eprintln!("This example requires a Unix filesystem with private permissions.");
    std::process::exit(1);
}

#[cfg(unix)]
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    use soulsteads_chat::{
        Chat,
        whatsapp_personal::{Event, PersonalWhatsApp, render_pairing_qr},
    };

    let path = std::env::var_os("WHATSAPP_PERSONAL_SESSION_DIR")
        .ok_or("set WHATSAPP_PERSONAL_SESSION_DIR to your private mode-0700 directory")?;
    let contact = std::env::var("WHATSAPP_PERSONAL_ALLOWED_CONTACT")
        .map_err(|_| "set WHATSAPP_PERSONAL_ALLOWED_CONTACT to an explicit contact JID")?;
    if std::env::var("WHATSAPP_PERSONAL_ENABLE").as_deref() != Ok("1") {
        return Err("set WHATSAPP_PERSONAL_ENABLE=1 only to link an account you own and are authorized to use".into());
    }
    let mut link = PersonalWhatsApp::connect(std::path::Path::new(&path), &contact).await?;
    let result = loop {
        match link.next_event().await {
            Ok(Event::PairingQr {
                payload,
                expires_in,
            }) => {
                // Pairing QR is private. Run interactively, not in logs or CI.
                use std::io::IsTerminal;
                if !std::io::stderr().is_terminal() {
                    break Err("pairing requires a private interactive terminal".into());
                }
                eprintln!(
                    "Scan in Linked Devices on your own phone (expires in {} seconds).",
                    expires_in.as_secs()
                );
                let rendered = match render_pairing_qr(&payload) {
                    Ok(rendered) => rendered,
                    Err(error) => break Err(error.into()),
                };
                eprintln!("{rendered}");
            }
            Ok(Event::Connected) => eprintln!("Device connected. Waiting for an allowlisted ping."),
            Ok(Event::Message(message)) if message.text() == "ping" => {
                if let Err(error) = link.respond(&message, "pong").await {
                    break Err(error.into());
                }
                break Ok(());
            }
            Ok(_) => {}
            Err(error) => break Err(error.into()),
        }
    };
    let shutdown = link.close().await;
    result.and(shutdown.map_err(Into::into))
}
