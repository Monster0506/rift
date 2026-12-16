mod channel_backend;
pub(crate) mod client;
pub(crate) mod daemon;
mod protocol;
pub(crate) mod session;

use std::io::{self, BufReader};
use std::net::TcpStream;

use crossbeam_channel::Receiver;

type Frames = Receiver<io::Result<Vec<u8>>>;

#[cfg(windows)]
struct InterruptibleReader {
    socket: BufReader<TcpStream>,
    stop: Receiver<()>,
}

#[cfg(windows)]
impl io::Read for InterruptibleReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.stop.is_empty() {
            match self.socket.read(buf) {
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) => {}
                result => return result,
            }
        }
        Ok(0)
    }
}

fn with_frame_reader<T>(
    reader: BufReader<TcpStream>,
    stream: &mut TcpStream,
    run: impl FnOnce(&mut TcpStream, &Frames) -> T,
) -> T {
    let (tx, rx) = crossbeam_channel::bounded(8);
    #[cfg(windows)]
    let (cancel, stop) = crossbeam_channel::bounded(1);
    let thread = std::thread::spawn(move || {
        #[cfg(windows)]
        let mut reader = {
            if let Err(err) = reader
                .get_ref()
                .set_read_timeout(Some(std::time::Duration::from_millis(100)))
            {
                let _ = tx.send(Err(err));
                return;
            }
            BufReader::new(InterruptibleReader {
                socket: reader,
                stop,
            })
        };
        #[cfg(not(windows))]
        let mut reader = reader;
        loop {
            let frame = crate::transport::read_framed(&mut reader);
            let failed = frame.is_err();
            if tx.send(frame).is_err() || failed {
                break;
            }
        }
    });
    let result = run(stream, &rx);
    drop(rx);
    #[cfg(windows)]
    let _ = cancel.send(());
    let _ = stream.shutdown(std::net::Shutdown::Both);
    let _ = thread.join();
    result
}
