//! Bound the connection itself as well as replies. A local bus can accept
//! a socket and never finish authentication, before method timeouts apply.
use std::time::Duration;
use zbus::{Connection, connection::Builder};

pub(crate) async fn connect(builder: Builder<'_>, budget: Duration) -> zbus::Result<Connection> {
    tokio::time::timeout(budget, builder.method_timeout(budget).build())
        .await
        .map_err(std::io::Error::from)?
}

// zbus fills the lazy property cache with a raw GetAll call that bypasses
// the method timeout. Apply the same budget to the entire property read.
pub(crate) async fn property<T>(proxy: &zbus::Proxy<'_>, name: &str) -> zbus::Result<T>
where
    T: serde::de::DeserializeOwned + zbus::Type,
{
    let budget = proxy
        .connection()
        .method_timeout()
        .ok_or_else(|| zbus::Error::Failure("Missing D-Bus method timeout".into()))?;
    tokio::time::timeout(budget, proxy.get_property(name))
        .await
        .map_err(std::io::Error::from)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_silent_bus_cannot_pin_the_worker_during_authentication() {
        let (client, _silent) = std::os::unix::net::UnixStream::pair().unwrap();
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            connect(Builder::unix_stream(client), Duration::from_millis(40)),
        )
        .await
        .expect("connection exceeded its own timeout");
        assert!(matches!(
            result,
            Err(zbus::Error::InputOutput(error)) if error.kind() == std::io::ErrorKind::TimedOut
        ));
    }

    #[tokio::test]
    async fn a_silent_property_cache_fill_cannot_pin_the_worker() {
        use std::io;
        use tokio::sync::mpsc;
        use zbus::{
            Message, Proxy,
            connection::socket::{BoxedSplit, ReadHalf, WriteHalf},
            export::async_trait::async_trait,
        };

        #[derive(Debug)]
        struct Replies(mpsc::UnboundedReceiver<Message>);
        #[async_trait]
        impl ReadHalf for Replies {
            async fn receive_message(
                &mut self,
                _: u64,
                _: &mut Vec<u8>,
                _: &mut Vec<std::os::fd::OwnedFd>,
            ) -> zbus::Result<Message> {
                self.0
                    .recv()
                    .await
                    .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof).into())
            }
        }

        #[derive(Debug)]
        struct Service {
            replies: mpsc::UnboundedSender<Message>,
            get_all: mpsc::UnboundedSender<()>,
        }
        #[async_trait]
        impl WriteHalf for Service {
            async fn send_message(&mut self, msg: &Message) -> zbus::Result<()> {
                let header = msg.header();
                // Accept the signal match, then leave the cache fill unanswered.
                if header.member().unwrap().as_str() == "GetAll" {
                    self.get_all.send(()).unwrap();
                } else {
                    self.replies
                        .send(Message::method_return(&header).build(&())?)
                        .unwrap();
                }
                Ok(())
            }

            async fn close(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let (replies, rx) = mpsc::unbounded_channel();
        let (get_all, mut calls) = mpsc::unbounded_channel();
        let socket = BoxedSplit::new(
            Box::new(Replies(rx)),
            Box::new(Service { replies, get_all }),
        );
        let builder = Builder::authenticated_socket(socket, "123456789abcdef0123456789abcdef0");
        let bus = connect(builder, Duration::from_millis(100)).await.unwrap();
        let proxy = Proxy::new(&bus, ":1.2", "/demo", "org.example.Device")
            .await
            .unwrap();
        let result =
            tokio::time::timeout(Duration::from_secs(2), property::<String>(&proxy, "Name"))
                .await
                .expect("cache fill exceeded the method timeout");
        calls.try_recv().expect("GetAll was never issued");
        assert!(matches!(
            result,
            Err(zbus::Error::InputOutput(error)) if error.kind() == io::ErrorKind::TimedOut
        ));
    }
}
