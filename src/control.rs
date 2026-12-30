use std::future;
use std::io::{self, BufRead, BufReader, Read};
use std::thread;

use tokio::sync::mpsc::{self, UnboundedReceiver};

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// Turn protection off but keep relaying for apps that still use the proxy address.
    Stop,
    /// The controlling app quit or crashed.
    Exit,
}

/// Commands from the menu bar or tray app that owns this process, read from stdin.
pub struct Control(Option<UnboundedReceiver<()>>);

impl Control {
    pub fn new(enabled: bool) -> Self {
        Self(enabled.then(|| read_stop_lines(io::stdin())))
    }

    /// Never resolves when there is no controlling app.
    pub async fn next(&mut self) -> Command {
        match &mut self.0 {
            Some(stops) => stops.recv().await.map_or(Command::Exit, |()| Command::Stop),
            None => future::pending().await,
        }
    }
}

// A plain thread, because a pending tokio stdin read would block runtime shutdown.
fn read_stop_lines<R: Read + Send + 'static>(input: R) -> UnboundedReceiver<()> {
    let (stops, receiver) = mpsc::unbounded_channel();
    thread::spawn(move || {
        for line in BufReader::new(input).lines().map_while(Result::ok) {
            if line.trim() == "stop" && stops.send(()).is_err() {
                break;
            }
        }
    });
    receiver
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reads_stop_then_exits_when_the_controller_is_gone() {
        let mut control = Control(Some(read_stop_lines(&b"noise\nstop\r\n"[..])));
        assert_eq!(control.next().await, Command::Stop);
        assert_eq!(control.next().await, Command::Exit);
    }
}
