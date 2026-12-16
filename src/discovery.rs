use serde_json::json;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Menjalankan responder UDP port 7359 agar PX-Player otomatis menemukan PX-Stream di LAN.
pub fn spawn_lan_discovery(
    server_id: String,
    server_name: String,
    advertise_url: String,
    active_flag: Arc<AtomicBool>,
) {
    tokio::spawn(async move {
        let sock = match tokio::net::UdpSocket::bind("0.0.0.0:7359").await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(
                    "UDP LAN discovery (port 7359) tidak bisa di-bind ({e}); lewati (mungkin sudah dipakai Jellyfin)."
                );
                return;
            }
        };

        active_flag.store(true, Ordering::SeqCst);
        tracing::info!("UDP LAN discovery aktif di 0.0.0.0:7359 (advertise: {advertise_url})");
        let mut buf = [0u8; 512];
        loop {
            match sock.recv_from(&mut buf).await {
                Ok((len, peer)) => {
                    let msg = String::from_utf8_lossy(&buf[..len]);
                    if msg.trim().eq_ignore_ascii_case("who is JellyfinServer?") {
                        let payload = json!({
                            "Address": advertise_url,
                            "Id": server_id,
                            "Name": server_name,
                            "EndpointAddress": peer.ip().to_string()
                        })
                        .to_string();
                        let _ = sock.send_to(payload.as_bytes(), peer).await;
                    }
                }
                Err(e) => {
                    tracing::debug!("Error UDP discovery: {e}");
                }
            }
        }
    });
}

/// Mendeteksi IP LAN utama untuk URL iklan default jika `advertise_url` kosong.
pub fn detect_advertise_url(bind_addr: &str) -> String {
    let port = bind_addr
        .rsplit_once(':')
        .map(|(_, p)| p)
        .unwrap_or("7805");
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(local) = sock.local_addr() {
                return format!("http://{}:{port}", local.ip());
            }
        }
    }
    format!("http://127.0.0.1:{port}")
}
