//! One runtime owns the endpoint and its handshakes. Once admitted, each pipe
//! drives its own streams. The game only needs the latest invitation route.
use super::*;
use iroh::{EndpointAddr, Watcher, endpoint::Incoming};
use std::{sync::Arc, time::Instant};
use tokio::{sync::Semaphore, time::timeout};

pub(super) enum Role {
    Host(Book),
    Guest(EndpointAddr, [u8; 48]),
}

pub(super) struct Worker {
    pub route: Route,
    pub identity: Identity,
    pub chat: Chat,
    pub send: mpsc::Sender<Notice>,
    pub publish: watch::Sender<Option<(EndpointId, String)>>,
}

impl Worker {
    pub fn spawn(
        self,
        builder: Builder,
        role: Role,
        stopped: oneshot::Receiver<()>,
    ) -> Result<std::thread::JoinHandle<()>> {
        std::thread::Builder::new()
            .name("multiplayer".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| problem("cannot start the multiplayer runtime"))
                    .and_then(|rt| rt.block_on(self.run(builder, role, stopped)));
                if let Err(fault) = result {
                    let _ = self.send.try_send(Notice::Failed(fault));
                }
            })
            .map_err(|_| problem("cannot start the multiplayer thread"))
    }

    async fn run(&self, builder: Builder, role: Role, mut stopped: oneshot::Receiver<()>) -> Result {
        let open = async {
            // Only this computer has a part in it, and it can take long to tell its network interfaces.
            let endpoint = builder.bind().await.map_err(|_| problem("cannot open the multiplayer endpoint"))?;
            if matches!(self.route, Route::Internet { .. }) {
                let relay = within(HANDSHAKE, endpoint.online()).await;
                relay.ok_or_else(|| problem("the configured relay did not become available"))?;
            }
            Ok::<_, Fault>(endpoint)
        };
        let endpoint = tokio::select! {
            _ = &mut stopped => return Ok(()),
            result = open => result?,
        };
        let play = async {
            match role {
                Role::Host(book) => self.host(&endpoint, book).await,
                Role::Guest(address, proof) => {
                    let dial = self.dial(&endpoint, address, proof);
                    let pipe =
                        within(HANDSHAKE, dial).await.ok_or_else(|| problem("the host did not answer in time"))??;
                    deliver(&self.send, pipe)?;
                    // The guest has one pipe. Keep its endpoint alive until the game leaves.
                    std::future::pending().await
                }
            }
        };
        let result = tokio::select! {
            _ = stopped => Ok(()),
            result = play => result,
        };
        let _ = timeout(Duration::from_secs(2), endpoint.close()).await;
        result
    }

    async fn dial(&self, endpoint: &Endpoint, address: EndpointAddr, proof: [u8; 48]) -> Result<Pipe> {
        let host = address.id;
        let conn = endpoint.connect(address, PROTOCOL).await.map_err(|_| problem("the host is unreachable"))?;
        if conn.remote_id() != host {
            return Err(bad());
        }
        let (mut write, mut read) = conn.open_bi().await.map_err(|_| pipe::gone())?;
        let mut hello = proof.to_vec();
        self.identity.write(&mut hello)?;
        hello.extend(self.chat.capability());
        pipe::write(&mut write, &hello).await?;
        let answer = pipe::read(&mut read, 1 + VOICE_CHAT.len()).await?;
        if answer[0] != 0 {
            return Err(rejected(answer[0]));
        }
        if &answer[1..] != self.chat.capability() {
            return Err(rejected(10));
        }
        Ok(Pipe::open(conn, write, read, false, self.chat.clone()))
    }

    async fn host(&self, endpoint: &Endpoint, book: Book) -> Result {
        let accept = async {
            let slots = Arc::new(Semaphore::new(16));
            let members = Arc::new(Semaphore::new(crate::PLAYERS - 1));
            while let Some(incoming) = endpoint.accept().await {
                let Ok(slot) = slots.clone().try_acquire_owned() else {
                    incoming.refuse();
                    continue;
                };
                let (book, send, members, identity) = (book.clone(), self.send.clone(), members.clone(), self.identity);
                let chat = self.chat.clone();
                tokio::spawn(async move {
                    let _slot = slot;
                    let _ = within(HANDSHAKE, admit(incoming, identity, book, members, send, chat)).await;
                });
            }
            Ok(())
        };
        tokio::select! {
            result = self.route_updates(endpoint) => result,
            result = accept => result,
        }
    }

    async fn route_updates(&self, endpoint: &Endpoint) -> Result {
        match &self.route {
            Route::Lan(ip) => {
                let address = endpoint
                    .addr()
                    .ip_addrs()
                    .copied()
                    .find(|a| a.ip() == *ip)
                    .ok_or_else(|| problem("the LAN interface has no reachable address"))?;
                self.publish.send_replace(Some((endpoint.id(), format!("lan:{address}"))));
                std::future::pending().await
            }
            Route::Internet { .. } => {
                // Invitations carry a relay hint even after a direct path is selected.
                // An outage changes admission only. Never tear down healthy direct paths.
                let hint = self.route.hint()?;
                let mut status = endpoint.home_relay_status();
                let mut relays = status.get();
                loop {
                    let online = relays.iter().any(|status| status.is_connected());
                    self.publish.send_replace(online.then(|| (endpoint.id(), hint.clone())));
                    relays = status.updated().await.map_err(|_| pipe::gone())?;
                }
            }
        }
    }
}

fn deliver(send: &mpsc::Sender<Notice>, pipe: Pipe) -> Result {
    send.try_send(Notice::Connected(Box::new(pipe))).map_err(|_| pipe::gone())
}

async fn admit(
    incoming: Incoming,
    identity: Identity,
    book: Book,
    members: Arc<Semaphore>,
    send: mpsc::Sender<Notice>,
    chat: Chat,
) -> Result {
    let conn = incoming.await.map_err(|_| pipe::gone())?;
    let (mut write, mut read) = conn.accept_bi().await.map_err(|_| pipe::gone())?;
    let hello = pipe::read(&mut read, 256).await?;
    let mut bytes = hello.as_slice();
    let proof = crate::take(&mut bytes, 48)?;
    let other = Identity::read(&mut bytes)?;
    if !bytes.is_empty() && bytes != VOICE_CHAT {
        return Err(malformed());
    }
    let member = members.try_acquire_owned();
    let code = if !book.take(proof, Instant::now()) {
        1
    } else if member.is_err() {
        9
    } else if bytes != chat.capability() {
        10
    } else {
        identity.compare(&other)
    };
    let mut reply = [code; 1 + VOICE_CHAT.len()];
    let capability = if code == 0 { chat.capability() } else { &[] };
    let answer = &mut reply[..1 + capability.len()];
    answer[1..].copy_from_slice(capability);
    pipe::write(&mut write, answer).await?;
    if code != 0 {
        let _ = write.finish();
        let _ = write.stopped().await;
        return Ok(());
    }
    let mut pipe = Pipe::open(conn, write, read, true, chat);
    pipe.member = member.ok();
    deliver(&send, pipe)
}
