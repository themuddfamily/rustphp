//! Socket helpers shared by every loopback server in the workspace.
use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream};

/// Accepts one connection and makes the accepted socket blocking.
///
/// Windows sockets inherit the listener's non-blocking mode (Unix sockets do
/// not), so a connection accepted from a polled (`set_nonblocking(true)`)
/// listener would answer every read that finds no data yet with `WouldBlock`,
/// and read timeouts would never apply. Callers that want a non-blocking peer
/// set that explicitly afterwards. `WouldBlock` from the listener itself is
/// returned unchanged, so polling accept loops keep working.
pub fn accept_blocking(listener: &TcpListener) -> io::Result<(TcpStream, SocketAddr)> {
    let (stream, peer) = listener.accept()?;
    stream.set_nonblocking(false)?;
    Ok((stream, peer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    #[test]
    fn a_connection_from_a_polled_listener_blocks_until_data_arrives() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            accept_blocking(&listener).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let (mut server, _) = loop {
            match accept_blocking(&listener) {
                Ok(accepted) => break accepted,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "no connection accepted");
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("accept: {error}"),
            }
        };
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            client.write_all(b"late").unwrap();
            client
        });
        // A non-blocking socket would fail here at once with WouldBlock.
        server
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut bytes = [0; 4];
        server.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"late");
        drop(writer.join().unwrap());
    }
}
