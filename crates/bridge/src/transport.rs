//! TCP/WebSocket adapter for the transport-neutral binary service.
use super::service::{BinaryTransport, Receive};
use std::{
    io::{Cursor, Read, Write},
    net::TcpStream,
};
use tungstenite::{Message, WebSocket};
// Preserve bytes read during bounded HTTP header inspection for the maintained
// WebSocket handshake parser (including any pipelined first frame).
pub(crate) struct Transport {
    pub(crate) prefix: Cursor<Vec<u8>>,
    pub(crate) stream: TcpStream,
}
impl Read for Transport {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        let n = self.prefix.read(bytes)?;
        if n != 0 {
            Ok(n)
        } else {
            self.stream.read(bytes)
        }
    }
}
impl Write for Transport {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.stream.write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.stream.flush()
    }
}

impl BinaryTransport for WebSocket<Transport> {
    fn receive(&mut self, max_bytes: usize) -> Result<Receive, String> {
        match self.read() {
            Ok(Message::Binary(bytes)) if bytes.len() <= max_bytes => {
                Ok(Receive::Binary(bytes.to_vec()))
            }
            Ok(Message::Binary(_)) => Err("binary request exceeds transport byte budget".into()),
            Ok(Message::Close(_)) => Ok(Receive::Closed),
            Ok(Message::Ping(_) | Message::Pong(_)) => {
                self.flush().map_err(|error| error.to_string())?;
                Ok(Receive::Control)
            }
            Ok(_) => Err("only binary application messages are supported".into()),
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                Ok(Receive::Idle)
            }
            Err(_) => Ok(Receive::Closed),
        }
    }
    fn send(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        WebSocket::send(self, Message::Binary(bytes.into())).map_err(|error| error.to_string())
    }
    fn close(&mut self) -> Result<(), String> {
        WebSocket::close(self, None).map_err(|error| error.to_string())
    }
}
