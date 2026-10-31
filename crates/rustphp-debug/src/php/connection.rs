//! One DBGp connection from a PHP engine, and the listener that accepts them.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{unbounded, Receiver, RecvTimeoutError};

use super::dbgp::{parse_packet, Command, Init, Packet, PacketReader, Response};

/// A connected engine. Responses to synchronous [`DbgpConnection::call`]s
/// are matched by transaction id; everything else (asynchronous `run` /
/// `step_*` answers, streams, notifications) is returned by
/// [`DbgpConnection::poll`] in arrival order.
pub struct DbgpConnection {
    writer: TcpStream,
    packets: Receiver<Result<Packet, String>>,
    queued: VecDeque<Packet>,
    next_tid: u64,
    closed: bool,
    pub init: Init,
    pub peer: Option<SocketAddr>,
    /// Decrements the listener's connection count when dropped.
    _slot: Option<ConnectionSlot>,
}

struct ConnectionSlot(Arc<AtomicUsize>);
impl Drop for ConnectionSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl DbgpConnection {
    /// Reads the `init` packet of a freshly accepted engine connection.
    pub fn handshake(stream: TcpStream, timeout: Duration) -> anyhow::Result<Self> {
        let peer = stream.peer_addr().ok();
        let _ = stream.set_nodelay(true);
        let mut reader = stream.try_clone()?;
        let (tx, rx) = unbounded();
        std::thread::Builder::new()
            .name("dbgp-reader".into())
            .spawn(move || {
                let mut packets = PacketReader::default();
                let mut buffer = [0u8; 65536];
                loop {
                    match reader.read(&mut buffer) {
                        Ok(0) => {
                            let _ = tx.send(Err("connection closed".into()));
                            return;
                        }
                        Ok(n) => {
                            packets.push(&buffer[..n]);
                            loop {
                                match packets.next_packet() {
                                    Ok(Some(xml)) => {
                                        if tx.send(parse_packet(&xml)).is_err() {
                                            return;
                                        }
                                    }
                                    Ok(None) => break,
                                    Err(error) => {
                                        let _ = tx.send(Err(error));
                                        return;
                                    }
                                }
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(error) => {
                            let _ = tx.send(Err(error.to_string()));
                            return;
                        }
                    }
                }
            })?;
        let init = match rx.recv_timeout(timeout) {
            Ok(Ok(Packet::Init(init))) => init,
            Ok(Ok(other)) => anyhow::bail!("DBGp: expected <init>, got {other:?}"),
            Ok(Err(error)) => anyhow::bail!("DBGp: {error}"),
            Err(_) => anyhow::bail!("DBGp: no <init> packet within {timeout:?}"),
        };
        Ok(DbgpConnection {
            writer: stream,
            packets: rx,
            queued: VecDeque::new(),
            next_tid: 1,
            closed: false,
            init,
            peer,
            _slot: None,
        })
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Sends `command` without waiting; returns its transaction id.
    pub fn send(&mut self, command: &Command) -> anyhow::Result<u64> {
        anyhow::ensure!(!self.closed, "debug connection closed");
        let tid = self.next_tid;
        self.next_tid += 1;
        if let Err(error) = self.writer.write_all(&command.encode(tid)) {
            self.closed = true;
            return Err(error.into());
        }
        Ok(tid)
    }

    /// Sends `command` and waits for its response.
    pub fn call(&mut self, command: &Command, timeout: Duration) -> anyhow::Result<Response> {
        let tid = self.send(command)?;
        self.wait_response(tid, timeout)
    }

    /// Waits for the response to `tid`, queueing other packets.
    pub fn wait_response(&mut self, tid: u64, timeout: Duration) -> anyhow::Result<Response> {
        if let Some(i) = self
            .queued
            .iter()
            .position(|p| matches!(p, Packet::Response(r) if r.transaction_id == tid))
        {
            if let Some(Packet::Response(r)) = self.queued.remove(i) {
                return Ok(r);
            }
        }
        let deadline = Instant::now() + timeout;
        loop {
            anyhow::ensure!(!self.closed, "debug connection closed");
            let left = deadline.saturating_duration_since(Instant::now());
            match self.packets.recv_timeout(left) {
                Ok(Ok(Packet::Response(r))) if r.transaction_id == tid => return Ok(r),
                Ok(Ok(other)) => self.queued.push_back(other),
                Ok(Err(error)) => {
                    self.closed = true;
                    anyhow::bail!("debug connection: {error}");
                }
                Err(RecvTimeoutError::Timeout) => {
                    anyhow::bail!("no answer from the PHP debugger within {timeout:?}")
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.closed = true;
                    anyhow::bail!("debug connection closed");
                }
            }
        }
    }

    /// The next packet not consumed by a [`Self::call`]; waits up to
    /// `timeout`. A closed connection reports `Err` once, then `None`.
    pub fn poll(&mut self, timeout: Duration) -> Option<Result<Packet, String>> {
        if let Some(packet) = self.queued.pop_front() {
            return Some(Ok(packet));
        }
        if self.closed {
            return None;
        }
        match self.packets.recv_timeout(timeout) {
            Ok(Ok(packet)) => Some(Ok(packet)),
            Ok(Err(error)) => {
                self.closed = true;
                Some(Err(error))
            }
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => {
                self.closed = true;
                Some(Err("connection closed".into()))
            }
        }
    }

    /// Queued (not yet polled) notifications, e.g. `breakpoint_resolved`
    /// that arrived before a `breakpoint_set` response.
    pub fn queued(&self) -> impl Iterator<Item = &Packet> {
        self.queued.iter()
    }

    /// Closes the socket (the engine continues without the debugger).
    pub fn close(&mut self) {
        self.closed = true;
        let _ = self.writer.shutdown(std::net::Shutdown::Both);
    }
}

impl Drop for DbgpConnection {
    fn drop(&mut self) {
        let _ = self.writer.shutdown(std::net::Shutdown::Both);
    }
}

/// An accepted engine connection waiting for the IDE.
pub struct IncomingConnection {
    pub connection: DbgpConnection,
    /// The local port it arrived on.
    pub port: u16,
}

/// Listens for engine connections on several ports (IPv4 and IPv6).
pub struct XdebugListener {
    incoming: Receiver<IncomingConnection>,
    stop: Arc<AtomicBool>,
    addresses: Vec<SocketAddr>,
}

impl XdebugListener {
    /// Binds every port on `0.0.0.0` (or `127.0.0.1` when `loopback_only`)
    /// and `[::]` where available; fails when no port could be bound.
    /// Connections beyond `max_connections` simultaneous ones are refused.
    pub fn start(
        ports: &[u16],
        loopback_only: bool,
        max_connections: usize,
    ) -> anyhow::Result<Self> {
        let mut listeners = Vec::new();
        let mut errors = Vec::new();
        for &port in ports {
            let v4 = if loopback_only {
                "127.0.0.1"
            } else {
                "0.0.0.0"
            };
            let v6 = if loopback_only { "[::1]" } else { "[::]" };
            let mut bound_port = port;
            for host in [v4, v6] {
                match TcpListener::bind(format!("{host}:{bound_port}")) {
                    Ok(listener) => {
                        // Port 0: the IPv6 socket takes the port IPv4 got.
                        bound_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
                        listeners.push((listener, bound_port));
                    }
                    Err(error) if host == v4 => errors.push(format!("port {port}: {error}")),
                    Err(_) => {} // No IPv6 (or dual-stack already took it).
                }
            }
        }
        anyhow::ensure!(
            !listeners.is_empty(),
            "Cannot listen: {}",
            errors.join("; ")
        );
        let addresses = listeners
            .iter()
            .filter_map(|(l, _)| l.local_addr().ok())
            .collect();
        let (tx, rx) = unbounded();
        let stop = Arc::new(AtomicBool::new(false));
        let active = Arc::new(AtomicUsize::new(0));
        for (listener, port) in listeners {
            listener.set_nonblocking(true)?;
            let (tx, stop, active) = (tx.clone(), stop.clone(), active.clone());
            std::thread::Builder::new()
                .name(format!("xdebug-listen-{port}"))
                .spawn(move || {
                    while !stop.load(Ordering::Acquire) {
                        match listener.accept() {
                            Ok((stream, _)) => {
                                let _ = stream.set_nonblocking(false);
                                if active.load(Ordering::Acquire) >= max_connections.max(1) {
                                    // Too many sessions: the engine runs on undebugged.
                                    drop(stream);
                                    continue;
                                }
                                active.fetch_add(1, Ordering::AcqRel);
                                let slot = ConnectionSlot(active.clone());
                                let tx = tx.clone();
                                std::thread::spawn(move || {
                                    if let Ok(mut connection) =
                                        DbgpConnection::handshake(stream, Duration::from_secs(10))
                                    {
                                        connection._slot = Some(slot);
                                        let _ = tx.send(IncomingConnection { connection, port });
                                    }
                                });
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                                std::thread::sleep(Duration::from_millis(25));
                            }
                            Err(_) => std::thread::sleep(Duration::from_millis(100)),
                        }
                    }
                })?;
        }
        Ok(XdebugListener {
            incoming: rx,
            stop,
            addresses,
        })
    }

    /// The next accepted connection, if any.
    pub fn try_next(&self) -> Option<IncomingConnection> {
        self.incoming.try_recv().ok()
    }

    /// Waits up to `timeout` for a connection.
    pub fn next_timeout(&self, timeout: Duration) -> Option<IncomingConnection> {
        self.incoming.recv_timeout(timeout).ok()
    }

    pub fn addresses(&self) -> &[SocketAddr] {
        &self.addresses
    }

    /// The first bound port.
    pub fn port(&self) -> u16 {
        self.addresses.first().map(|a| a.port()).unwrap_or(0)
    }
}

impl Drop for XdebugListener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(port: u16, idekey: &str) -> TcpStream {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let init = format!(
            r#"<init fileuri="file:///srv/a.php" language="PHP" protocol_version="1.0" appid="1" idekey="{idekey}"><engine version="3.5.3">Xdebug</engine></init>"#
        );
        write!(stream, "{}\0{init}\0", init.len()).unwrap();
        stream
    }

    /// Settings › PHP › Debug: "Max. simultaneous connections" refuses
    /// engines beyond the limit until a session ends; "Can accept external
    /// connections" decides between loopback and all interfaces.
    #[test]
    fn max_connections_and_external_binding() {
        let listener = XdebugListener::start(&[0], true, 1).unwrap();
        assert!(listener.addresses().iter().all(|a| a.ip().is_loopback()));
        let port = listener.port();
        let _first = engine(port, "ONE");
        let held = listener
            .next_timeout(Duration::from_secs(5))
            .expect("first engine accepted");
        assert_eq!(held.connection.init.idekey.as_deref(), Some("ONE"));
        // Beyond the limit: the socket is closed without a handshake.
        let mut refused = engine(port, "TWO");
        refused
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut byte = [0u8; 1];
        assert!(matches!(refused.read(&mut byte), Ok(0) | Err(_)));
        assert!(listener.next_timeout(Duration::from_millis(300)).is_none());
        // Ending the session frees the slot.
        drop(held);
        std::thread::sleep(Duration::from_millis(100));
        let _third = engine(port, "THREE");
        let accepted = listener
            .next_timeout(Duration::from_secs(5))
            .expect("slot freed");
        assert_eq!(accepted.connection.init.idekey.as_deref(), Some("THREE"));

        let external = XdebugListener::start(&[0], false, 2).unwrap();
        assert!(external.addresses().iter().any(|a| a.ip().is_unspecified()));
    }
}
