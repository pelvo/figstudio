use crate::{
    bridge::Bridge,
    bridge_upload::{REAP_INTERVAL, Session},
    live::{Command, REVEAL_TIMEOUT, Snapshot},
};
use axum::{
    extract::{
        State, WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket},
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use figstudio_mcp_core::bridge::{ClientMessage, PROTOCOL_VERSION, ServerMessage, guid_string};
use std::{
    collections::HashMap,
    sync::{Arc, PoisonError},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::sync::oneshot;

/// A peer that stops reading must not hold the session (and the `owner` lock) forever.
const SEND_TIMEOUT: Duration = Duration::from_secs(1);
use tokio_util::sync::CancellationToken;

pub(crate) async fn upgrade(
    State(bridge): State<Arc<Bridge>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !headers
        .get("origin")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|origin| {
            bridge
                .config
                .origins
                .iter()
                .any(|allowed| allowed == origin)
        })
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    // Bound each frame independently of the file cap (uploads are chunked).
    ws.max_message_size(1024 * 1024)
        .max_frame_size(1024 * 1024)
        .on_upgrade(move |socket| session(socket, bridge))
}
async fn send(socket: &mut WebSocket, message: ServerMessage) -> Result<(), ()> {
    let text = serde_json::to_string(&message).map_err(|_| ())?;
    bounded(socket, Message::Text(text.into())).await
}
async fn bounded(socket: &mut WebSocket, message: Message) -> Result<(), ()> {
    match tokio::time::timeout(SEND_TIMEOUT, socket.send(message)).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(()),
    }
}
async fn close(socket: &mut WebSocket, code: u16) {
    let frame = CloseFrame {
        code,
        reason: "bridge authentication failed".into(),
    };
    let _ = bounded(socket, Message::Close(Some(frame))).await;
}
struct Pending {
    reply: oneshot::Sender<anyhow::Result<()>>,
    started: Instant,
}
async fn session(mut socket: WebSocket, bridge: Arc<Bridge>) {
    let hello = tokio::time::timeout(REVEAL_TIMEOUT, socket.recv()).await;
    let (token, version) = match hello {
        Ok(Some(Ok(Message::Text(text)))) => match serde_json::from_str::<ClientMessage>(&text) {
            Ok(ClientMessage::Hello { token, version }) => (token, version),
            _ => {
                close(&mut socket, 4401).await;
                return;
            }
        },
        _ => {
            close(&mut socket, 4401).await;
            return;
        }
    };
    if !bool::from(token.as_bytes().ct_eq(bridge.config.token.as_bytes())) {
        close(&mut socket, 4401).await;
        return;
    }
    if version != PROTOCOL_VERSION {
        close(&mut socket, 4426).await;
        return;
    }
    let cancel = CancellationToken::new();
    {
        let mut connection = bridge
            .connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(previous) = connection.replace(cancel.clone()) {
            previous.cancel();
        }
    }
    // Serialize publication and cleanup so a replaced socket cannot erase new state.
    let _owner = tokio::select! {
        _ = cancel.cancelled() => return,
        owner = bridge.owner.lock() => owner,
    };
    let mut session = match Session::new() {
        Ok(session) => session,
        Err(_) => {
            close(&mut socket, 1011).await;
            return;
        }
    };
    bridge.publish(Snapshot::default());
    if send(
        &mut socket,
        ServerMessage::Welcome {
            version: PROTOCOL_VERSION,
        },
    )
    .await
    .is_err()
    {
        if let Some(retired) = session.finish().await {
            tokio::spawn(retired.reap());
        }
        return;
    }
    let mut pending: HashMap<u64, Pending> = HashMap::new();
    let mut next_id = 0;
    let mut tick = tokio::time::interval(REAP_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = cancel.cancelled() => { let _ = bounded(&mut socket, Message::Close(None)).await; break; }
            _ = bridge.shutdown.cancelled() => { let _ = bounded(&mut socket, Message::Close(None)).await; break; }
            _ = bridge.wake.notified() => {
                loop {
                    let command = bridge.commands.lock().unwrap_or_else(PoisonError::into_inner).try_recv();
                    let (tab, node, reply) = match command {
                        Ok(Command::Reveal { tab, node, reply }) => (tab, node, reply),
                        Ok(Command::OpenLink { reply, .. }) => { let _ = reply.send(Err(anyhow::anyhow!(NO_LOCAL_COPIES))); continue; }
                        Ok(Command::Mutate { reply, .. }) => { let _ = reply.send(Err(anyhow::anyhow!("browser bridge does not yet relay live mutations; use the desktop app or standalone figstudio-mcp"))); continue; }
                        Err(_) => break,
                    };
                    next_id += 1;
                    if send(&mut socket, ServerMessage::Reveal { id: next_id, tab, node: guid_string(node) }).await.is_err() {
                        let _ = reply.send(Err(anyhow::anyhow!("browser disconnected")));
                        cancel.cancel(); break;
                    }
                    pending.insert(next_id, Pending { reply, started: Instant::now() });
                }
            }
            _ = tick.tick() => {
                pending.retain(|_, request| !request.reply.is_closed() && request.started.elapsed() < REVEAL_TIMEOUT);
                session.reap_retired().await;
            }
            frame = socket.recv() => {
                // The upload a failure is about, so the browser drops that tab by id.
                let mut failed_tab = None;
                let result = match frame {
                    Some(Ok(Message::Text(text))) => match serde_json::from_str::<ClientMessage>(&text) {
                        Ok(ClientMessage::Open { tab, name, size }) => { failed_tab = Some(tab); session.open(tab, name, size, bridge.config.max_upload_bytes).await }
                        Ok(ClientMessage::End { tab }) => { failed_tab = Some(tab); session.end(tab).await }
                        Ok(ClientMessage::State { tabs, active }) => session.state(tabs, active),
                        Ok(ClientMessage::Close { tab }) => { session.close(tab).await; Ok(()) },
                        Ok(ClientMessage::Reply { id, error }) => {
                            if let Some(request) = pending.remove(&id) { let _ = request.reply.send(error.map_or(Ok(()), |e| Err(anyhow::Error::msg(e)))); }
                            Ok(())
                        }
                        _ => Err("invalid bridge message".into()),
                    },
                    Some(Ok(Message::Binary(bytes))) => { failed_tab = session.uploading(); session.bytes(&bytes).await }
                    Some(Ok(Message::Ping(bytes))) => { if bounded(&mut socket, Message::Pong(bytes)).await.is_err() { break; } continue; },
                    Some(Ok(Message::Pong(_))) => continue,
                    _ => break,
                };
                if let Err(message) = result
                    && send(&mut socket, ServerMessage::Error { message, tab: failed_tab }).await.is_err() { break; }
                bridge.publish(session.snapshot.clone());
                session.reap_retired().await;
            }
        }
    }
    bridge.publish(Snapshot::default());
    for (_, request) in pending {
        let _ = request
            .reply
            .send(Err(anyhow::anyhow!("browser disconnected")));
    }
    while let Ok(command) = bridge
        .commands
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .try_recv()
    {
        match command {
            Command::Reveal { reply, .. } => {
                let _ = reply.send(Err(anyhow::anyhow!("browser disconnected")));
            }
            Command::OpenLink { reply, .. } => {
                let _ = reply.send(Err(anyhow::anyhow!("browser disconnected")));
            }
            Command::Mutate { reply, .. } => {
                let _ = reply.send(Err(anyhow::anyhow!("browser disconnected")));
            }
        }
    }
    if let Some(retired) = session.finish().await {
        tokio::spawn(retired.reap());
    }
}

/// The browser app has no folders to search for the local copy of a figma.com link.
const NO_LOCAL_COPIES: &str =
    "the browser app cannot open local copies; open the .fig file in the browser tab first";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::BridgeConfig;
    use futures_util::{SinkExt, StreamExt};
    use std::path::Path;
    use tokio_tungstenite::tungstenite::{Message as WsMessage, client::IntoClientRequest};

    type ClientSocket = tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >;

    async fn connect_authed(addr: std::net::SocketAddr) -> ClientSocket {
        let mut req = format!("ws://{addr}/bridge").into_client_request().unwrap();
        req.headers_mut()
            .insert("Origin", "http://localhost:8765".parse().unwrap());
        let (mut socket, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        let hello = serde_json::to_string(&ClientMessage::Hello {
            token: "test-secret".into(),
            version: PROTOCOL_VERSION,
        })
        .unwrap();
        socket.send(WsMessage::Text(hello.into())).await.unwrap();
        let frame = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let welcome: ServerMessage = serde_json::from_str(frame.to_text().unwrap()).unwrap();
        assert_eq!(
            welcome,
            ServerMessage::Welcome {
                version: PROTOCOL_VERSION
            }
        );
        socket
    }

    async fn upload_tab(socket: &mut ClientSocket, tab: u64, name: &str, bytes: &[u8]) {
        let open = serde_json::to_string(&ClientMessage::Open {
            tab,
            name: name.into(),
            size: bytes.len() as u64,
        })
        .unwrap();
        socket.send(WsMessage::Text(open.into())).await.unwrap();
        for chunk in bytes.chunks(64 * 1024) {
            socket
                .send(WsMessage::Binary(chunk.to_vec().into()))
                .await
                .unwrap();
        }
        let end = serde_json::to_string(&ClientMessage::End { tab }).unwrap();
        socket.send(WsMessage::Text(end.into())).await.unwrap();
        // Ordering barrier: an End for an unknown tab replies only after End { tab } finishes.
        let barrier = serde_json::to_string(&ClientMessage::End { tab: 999 }).unwrap();
        socket.send(WsMessage::Text(barrier.into())).await.unwrap();
        let frame = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let reply: ServerMessage = serde_json::from_str(frame.to_text().unwrap()).unwrap();
        assert!(matches!(reply, ServerMessage::Error { tab: Some(999), .. }));
    }

    async fn wait_removed(path: &Path) -> bool {
        for _ in 0..100 {
            if !path.exists() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        !path.exists()
    }

    #[tokio::test]
    async fn disconnect_and_reconnect_preserve_referenced_revision_files_until_document_drops() {
        let (_tx, rx) = std::sync::mpsc::channel();
        let shutdown = CancellationToken::new();
        let bridge = Arc::new(Bridge {
            config: BridgeConfig {
                token: "test-secret".into(),
                origins: vec!["http://localhost:8765".into()],
                max_upload_bytes: 8 * 1024 * 1024,
            },
            snapshot: Arc::new(std::sync::RwLock::new(Arc::new(Snapshot::default()))),
            commands: std::sync::Mutex::new(rx),
            wake: Arc::new(tokio::sync::Notify::new()),
            owner: tokio::sync::Mutex::new(()),
            connection: std::sync::Mutex::new(None),
            shutdown: shutdown.clone(),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = axum::Router::new()
            .route("/bridge", axum::routing::get(upgrade))
            .with_state(bridge.clone());
        let server = tokio::spawn(
            axum::serve(listener, router)
                .with_graceful_shutdown(shutdown.clone().cancelled_owned())
                .into_future(),
        );

        let fixture = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/structure.fig"
        ))
        .unwrap();

        // Session 1: upload rev1 (hold Arc<Document>), replace with rev2 (hold Arc<Document>),
        // plus an unreferenced tab 8 whose revision dir should be reaped on disconnect.
        let mut ws1 = connect_authed(addr).await;
        upload_tab(&mut ws1, 7, "structure.fig", &fixture).await;
        let (rev1_doc, rev1_path) = {
            let snap = bridge.snapshot.read().unwrap().clone();
            let tab = snap.tabs.iter().find(|t| t.id == 7).unwrap();
            (Arc::clone(&tab.doc), tab.path.clone())
        };
        let rev1_dir = rev1_path.parent().unwrap().to_path_buf();
        let session1_dir = rev1_dir.parent().unwrap().to_path_buf();

        upload_tab(&mut ws1, 7, "structure.fig", &fixture).await;
        let (rev2_doc, rev2_path) = {
            let snap = bridge.snapshot.read().unwrap().clone();
            let tab = snap.tabs.iter().find(|t| t.id == 7).unwrap();
            (Arc::clone(&tab.doc), tab.path.clone())
        };
        let rev2_dir = rev2_path.parent().unwrap().to_path_buf();
        assert_ne!(rev1_path, rev2_path);

        upload_tab(&mut ws1, 8, "unreferenced.fig", &fixture).await;
        let unref_dir = {
            let snap = bridge.snapshot.read().unwrap().clone();
            snap.tabs
                .iter()
                .find(|t| t.id == 8)
                .unwrap()
                .path
                .parent()
                .unwrap()
                .to_path_buf()
        };

        // Reconnect with ws2: Welcome proves ws1 exited session() and released bridge.owner.
        let mut ws2 = connect_authed(addr).await;
        assert!(matches!(
            ws1.next().await.unwrap().unwrap(),
            WsMessage::Close(_)
        ));

        // Both referenced revisions stay readable while their Arc<Document> handles are alive.
        assert!(
            rev1_path.exists() && std::fs::read(&rev1_path).unwrap() == fixture,
            "retired rev1 must remain readable across WS reconnect while Arc<Document> is held"
        );
        assert!(
            rev2_path.exists() && std::fs::read(&rev2_path).unwrap() == fixture,
            "active rev2 must remain readable across WS reconnect while Arc<Document> is held"
        );
        assert!(session1_dir.exists());
        assert!(
            wait_removed(&unref_dir).await,
            "unreferenced tab 8 revision dir must be reaped promptly after disconnect"
        );

        // Dropping rev1_doc reaps rev1 while rev2 and session1_dir stay alive.
        drop(rev1_doc);
        assert!(wait_removed(&rev1_dir).await, "rev1 dir must be reaped");
        assert!(
            rev2_path.exists() && std::fs::read(&rev2_path).unwrap() == fixture,
            "rev2 must stay readable until its own Arc<Document> drops"
        );
        assert!(session1_dir.exists());

        // Dropping rev2_doc reaps rev2 and removes the session1 TempDir completely.
        drop(rev2_doc);
        assert!(wait_removed(&rev2_dir).await, "rev2 dir must be reaped");
        assert!(
            wait_removed(&session1_dir).await,
            "session1 TempDir must be removed once the last Arc<Document> drops"
        );

        // Plain disconnect on ws2 while holding an Arc<Document> follows the same lifecycle.
        upload_tab(&mut ws2, 1, "structure.fig", &fixture).await;
        let (ws2_doc, ws2_path) = {
            let snap = bridge.snapshot.read().unwrap().clone();
            let tab = snap.tabs.iter().find(|t| t.id == 1).unwrap();
            (Arc::clone(&tab.doc), tab.path.clone())
        };
        let ws2_dir = ws2_path.parent().unwrap().to_path_buf();
        let session2_dir = ws2_dir.parent().unwrap().to_path_buf();
        ws2.close(None).await.unwrap();
        for _ in 0..100 {
            if bridge.snapshot.read().unwrap().tabs.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(bridge.snapshot.read().unwrap().tabs.is_empty());
        assert!(
            ws2_path.exists() && std::fs::read(&ws2_path).unwrap() == fixture,
            "ws2 revision must remain readable after plain disconnect while Arc<Document> is held"
        );
        drop(ws2_doc);
        assert!(wait_removed(&ws2_dir).await);
        assert!(wait_removed(&session2_dir).await);

        shutdown.cancel();
        server.await.unwrap().unwrap();
    }
}
