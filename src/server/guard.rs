//! Limits on what one client can hold open. Anyone on this computer can
//! connect to a loopback port, long before a token or a cookie is checked.
use axum::{
    Router,
    extract::connect_info::Connected,
    serve::{IncomingStream, Listener},
};
use std::{
    future::Future,
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context, Poll, ready},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::{oneshot, watch},
    time::{Instant, Sleep, sleep},
};

/// A request and its reply fit in seconds. A connection that has received
/// nothing from this server for longer is closed.
const QUIET: Duration = Duration::from_secs(30);
/// When this many connections are open, the next one replaces the one that has
/// been inactive the longest.
const SEATS: usize = 256;
/// After a request to stop, connections in the middle of a request get this long.
const DRAIN: Duration = Duration::from_secs(5);
/// The most a client may send before this server answers. Both servers read
/// bodies of up to 16 KiB, and a browser adds its own fields.
const REQUEST: usize = 64 * 1024;
/// A refusal can go out while the client still sends the body. Closing at once
/// makes the system reset the connection, and Windows then throws away the
/// answer that the client has not read. So what still arrives is thrown away
/// here instead, up to this size and for this long.
const LATE: usize = 1024 * 1024;
const LINGER: Duration = Duration::from_secs(2);

type Open = Mutex<Vec<(Arc<AtomicU64>, oneshot::Sender<()>)>>;

struct Door {
    socket: TcpListener,
    open: Arc<Open>,
    seats: usize,
    quiet: Duration,
    start: Instant,
    stopping: watch::Receiver<bool>,
}

/// The address of the other end of a connection.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Peer(pub SocketAddr);
impl Connected<IncomingStream<'_, Door>> for Peer {
    fn connect_info(stream: IncomingStream<'_, Door>) -> Self {
        Self(*stream.remote_addr())
    }
}

struct Seat {
    stream: TcpStream,
    // The time of the last byte in either direction, in milliseconds since the start.
    active: Arc<AtomicU64>,
    start: Instant,
    quiet: Duration,
    limit: Pin<Box<Sleep>>,
    replaced: oneshot::Receiver<()>,
    // Bytes received since the last byte sent.
    unanswered: usize,
    gone: bool,
    // What may still arrive after the last answer. None until that is sent.
    late: Option<usize>,
    stopping: watch::Receiver<bool>,
    open: Arc<Open>,
}

fn millis(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

impl Listener for Door {
    type Io = Seat;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Seat, SocketAddr) {
        loop {
            let (stream, peer) = match self.socket.accept().await {
                Ok(pair) => pair,
                Err(e) => {
                    // The other end went away first. Anything else, such as too
                    // many open files, needs time to clear.
                    if !matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionRefused
                            | io::ErrorKind::ConnectionAborted
                            | io::ErrorKind::ConnectionReset
                    ) {
                        sleep(Duration::from_secs(1)).await;
                    }
                    continue;
                }
            };
            let active = Arc::new(AtomicU64::new(millis(self.start)));
            let (replace, replaced) = oneshot::channel();
            let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
            if open.len() >= self.seats
                && let Some(oldest) =
                    (0..open.len()).min_by_key(|&i| open[i].0.load(Ordering::Relaxed))
            {
                // Dropping the sender wakes that connection, which then closes.
                open.swap_remove(oldest);
            }
            open.push((Arc::clone(&active), replace));
            drop(open);
            return (
                Seat {
                    stream,
                    active,
                    start: self.start,
                    quiet: self.quiet,
                    limit: Box::pin(sleep(self.quiet)),
                    replaced,
                    unanswered: 0,
                    gone: false,
                    late: None,
                    stopping: self.stopping.clone(),
                    open: Arc::clone(&self.open),
                },
                peer,
            );
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }
}

impl Seat {
    /// An error when this connection has lost its seat, been quiet too long or sent too much.
    fn check(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        self.gone = self.gone
            || self.unanswered > REQUEST
            || Pin::new(&mut self.replaced).poll(cx).is_ready()
            || self.limit.as_mut().poll(cx).is_ready();
        if self.gone {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }
    fn received(&mut self, bytes: usize) {
        if bytes > 0 {
            self.active.store(millis(self.start), Ordering::Relaxed);
            self.unanswered = self.unanswered.saturating_add(bytes);
        }
    }
    fn sent(&mut self) {
        self.active.store(millis(self.start), Ordering::Relaxed);
        self.unanswered = 0;
        let quiet = self.quiet;
        self.limit.as_mut().reset(Instant::now() + quiet);
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(active, _)| !Arc::ptr_eq(active, &self.active));
    }
}

impl AsyncRead for Seat {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.check(cx)?;
        let before = buf.filled().len();
        let result = Pin::new(&mut self.stream).poll_read(cx, buf);
        self.received(buf.filled().len() - before);
        self.check(cx)?;
        result
    }
}

impl AsyncWrite for Seat {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.check(cx)?;
        let result = Pin::new(&mut self.stream).poll_write(cx, buf);
        if matches!(result, Poll::Ready(Ok(n)) if n > 0) {
            self.sent();
        }
        result
    }
    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.check(cx)?;
        let result = Pin::new(&mut self.stream).poll_write_vectored(cx, bufs);
        if matches!(result, Poll::Ready(Ok(n)) if n > 0) {
            self.sent();
        }
        result
    }
    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }
    /// Say that nothing more comes, then wait for the client to finish too.
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let mut left = if let Some(left) = self.late {
            left
        } else {
            ready!(Pin::new(&mut self.stream).poll_shutdown(cx))?;
            // Never later than the limit that already holds.
            let end = self.limit.deadline().min(Instant::now() + LINGER);
            self.limit.as_mut().reset(end);
            LATE
        };
        loop {
            self.late = Some(left);
            // A server that stops does not wait for anybody.
            if left == 0 || *self.stopping.borrow() || self.check(cx).is_err() {
                return Poll::Ready(Ok(()));
            }
            let mut space = [0; 4096];
            let mut buf = ReadBuf::new(&mut space);
            // This is not activity, so a new client can still take the seat.
            match ready!(Pin::new(&mut self.stream).poll_read(cx, &mut buf)) {
                Ok(()) if !buf.filled().is_empty() => {
                    left = left.saturating_sub(buf.filled().len());
                }
                _ => return Poll::Ready(Ok(())),
            }
        }
    }
}

/// Serve until `stop` completes, then let running requests finish for a short while.
pub(crate) async fn serve(
    socket: TcpListener,
    app: Router,
    stop: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
    serve_with(socket, app, stop, SEATS, QUIET, DRAIN).await
}

async fn serve_with(
    socket: TcpListener,
    app: Router,
    stop: impl Future<Output = ()> + Send + 'static,
    seats: usize,
    quiet: Duration,
    drain: Duration,
) -> io::Result<()> {
    let (stopping, mut asked) = watch::channel(false);
    let mut late = asked.clone();
    tokio::spawn(async move {
        stop.await;
        let _ = stopping.send(true);
        // Keep the sender, so that the receivers below see the value and not a closed channel.
        stopping.closed().await;
    });
    let door = Door {
        socket,
        open: Arc::default(),
        seats,
        quiet,
        start: Instant::now(),
        stopping: asked.clone(),
    };
    let app = app.into_make_service_with_connect_info::<Peer>();
    let served = axum::serve(door, app).with_graceful_shutdown(async move {
        let _ = asked.wait_for(|stop| *stop).await;
    });
    tokio::select! {
        result = async { served.await } => result,
        () = async {
            let _ = late.wait_for(|stop| *stop).await;
            sleep(drain).await;
        } => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        http::StatusCode,
        routing::{get, post},
    };
    use std::{
        io::{Read, Write},
        net::TcpStream as Client,
        sync::mpsc,
        thread,
    };

    const ASK: &[u8] = b"GET / HTTP/1.1\r\nhost: x\r\n\r\n";
    const HALF: &[u8] = b"GET / HTTP/1.1\r\nhost: x\r\nx-slow: ";

    struct Server {
        addr: SocketAddr,
        stop: Option<oneshot::Sender<()>>,
        done: mpsc::Receiver<io::Result<()>>,
    }

    fn start(seats: usize, quiet: Duration, drain: Duration) -> Server {
        let (ready, addr) = mpsc::channel();
        let (finish, done) = mpsc::channel();
        let (stop, stopped) = oneshot::channel::<()>();
        thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap();
            let result = runtime.block_on(async {
                let socket = TcpListener::bind(("127.0.0.1", 0)).await?;
                ready.send(socket.local_addr()?).unwrap();
                let app = Router::new().route("/", get(|| async { "ok" })).route(
                    "/refuse",
                    post(|| async { StatusCode::UNSUPPORTED_MEDIA_TYPE }),
                );
                let stop = async move {
                    let _ = stopped.await;
                };
                serve_with(socket, app, stop, seats, quiet, drain).await
            });
            let _ = finish.send(result);
        });
        Server {
            addr: addr.recv_timeout(Duration::from_secs(10)).unwrap(),
            stop: Some(stop),
            done,
        }
    }

    impl Server {
        fn connect(&self) -> Client {
            Client::connect(self.addr).unwrap()
        }
    }

    /// Whether the server has closed this connection, waiting up to `within`.
    fn closed(stream: &mut Client, within: Duration) -> bool {
        match stream.set_read_timeout(Some(within)) {
            Ok(()) => {}
            // macOS refuses the option once the other end has closed.
            Err(e) if cfg!(target_os = "macos") && e.kind() == io::ErrorKind::InvalidInput => {
                return true;
            }
            Err(e) => panic!("{e}"),
        }
        match stream.read(&mut [0]) {
            Ok(n) => n == 0,
            Err(e) => !matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ),
        }
    }

    /// Read one whole reply, so that nothing is left for the next read.
    fn replied(stream: &mut Client) -> bool {
        let mut reply = Vec::new();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        while !reply.ends_with(b"\r\n\r\nok") {
            let mut byte = [0];
            match stream.read(&mut byte) {
                Ok(1) => reply.push(byte[0]),
                _ => return false,
            }
        }
        reply.starts_with(b"HTTP/1.1 200")
    }

    fn answered(stream: &mut Client) -> bool {
        stream.write_all(ASK).is_ok() && replied(stream)
    }

    #[test]
    fn a_silent_or_half_sent_request_is_closed_but_a_used_connection_stays() {
        // Long enough that a busy machine still asks on `used` in time.
        let quiet = Duration::from_secs(3);
        let server = start(8, quiet, quiet);
        let mut silent = server.connect();
        let mut half = server.connect();
        half.write_all(HALF).unwrap();
        let mut used = server.connect();
        // A byte now and then is not enough: only a finished request earns more time.
        for _ in 0..4 {
            thread::sleep(quiet / 3);
            let _ = half.write_all(b"a");
            assert!(answered(&mut used));
        }
        assert!(closed(&mut silent, Duration::from_millis(50)));
        assert!(closed(&mut half, Duration::from_millis(50)));
        assert!(answered(&mut used));
        assert!(!closed(&mut used, quiet / 3));
        assert!(closed(&mut used, quiet * 3));
    }

    #[test]
    fn a_new_connection_takes_the_seat_of_the_most_idle_one() {
        let server = start(3, Duration::from_secs(60), Duration::ZERO);
        let mut idle = Vec::new();
        for _ in 0..3 {
            let mut stream = server.connect();
            assert!(answered(&mut stream));
            idle.push(stream);
            thread::sleep(Duration::from_millis(20));
        }
        // Use the first again, so the second is now the most idle.
        assert!(answered(&mut idle[0]));
        thread::sleep(Duration::from_millis(20));
        let mut fresh = server.connect();
        assert!(answered(&mut fresh));
        assert!(closed(&mut idle[1], Duration::from_secs(2)));
        assert!(answered(&mut idle[0]));
        assert!(answered(&mut idle[2]));
        assert!(answered(&mut fresh));
        // Many strangers that say nothing cannot keep a real client out.
        let strangers: Vec<_> = (0..50).map(|_| server.connect()).collect();
        assert!(answered(&mut server.connect()));
        drop(strangers);
    }

    #[test]
    fn a_request_larger_than_any_real_one_is_cut_off() {
        let server = start(8, Duration::from_secs(60), Duration::ZERO);
        let mut large = server.connect();
        let mut usual = server.connect();
        large.write_all(HALF).unwrap();
        // The other end may close before everything is written.
        let _ = large.write_all(&vec![b'a'; REQUEST]);
        assert!(closed(&mut large, Duration::from_secs(5)));
        // The count starts again after each reply.
        for _ in 0..4 {
            usual.write_all(HALF).unwrap();
            usual.write_all(&vec![b'a'; REQUEST / 2]).unwrap();
            usual.write_all(b"\r\n\r\n").unwrap();
            assert!(replied(&mut usual));
        }
    }

    #[test]
    fn stopping_does_not_wait_for_a_request_that_never_ends() {
        let mut server = start(8, Duration::from_secs(60), Duration::from_millis(300));
        let mut half = server.connect();
        half.write_all(HALF).unwrap();
        let mut idle = server.connect();
        assert!(answered(&mut idle));
        server.stop.take().unwrap().send(()).unwrap();
        let done = server.done.recv_timeout(Duration::from_secs(5));
        assert!(matches!(done, Ok(Ok(()))));
        assert!(closed(&mut half, Duration::from_secs(1)));
        assert!(closed(&mut idle, Duration::from_secs(1)));
    }

    /// Send a request that is refused before its body, and read the whole answer.
    fn refused(server: &Server, length: usize) -> Client {
        let mut stream = server.connect();
        write!(
            stream,
            "POST /refuse HTTP/1.1\r\nhost: x\r\ncontent-length: {length}\r\n\r\n"
        )
        .unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut answer = Vec::new();
        while !answer.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            answer.push(byte[0]);
        }
        assert!(answer.starts_with(b"HTTP/1.1 415"));
        stream
    }

    #[test]
    fn a_body_that_comes_after_the_refusal_does_not_reset_the_connection() {
        let server = start(8, Duration::from_secs(60), Duration::ZERO);
        let piece = [b'a'; 16 * 1024];
        let mut client = refused(&server, piece.len() * 8);
        // Nothing follows the answer, and the connection has ended in order.
        assert_eq!(client.read(&mut [0]).unwrap(), 0);
        for _ in 0..8 {
            // After a reset, the second of these would fail.
            client.write_all(&piece).unwrap();
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(client.read(&mut [0]).unwrap(), 0);
    }

    /// How long the server still takes what this client sends.
    fn kept(client: &mut Client, piece: &[u8]) -> (usize, Duration) {
        let start = std::time::Instant::now();
        let mut sent = 0;
        while start.elapsed() < Duration::from_secs(10) && client.write_all(piece).is_ok() {
            sent += piece.len();
            thread::sleep(Duration::from_millis(5));
        }
        (sent, start.elapsed())
    }

    #[test]
    fn after_a_refusal_size_time_seats_and_stopping_still_have_limits() {
        let mut server = start(2, Duration::from_secs(60), Duration::from_secs(20));
        // Too much. What the system itself still holds comes on top.
        let (sent, time) = kept(&mut refused(&server, 1 << 30), &[0; 64 * 1024]);
        assert!(sent < LATE * 8, "{sent}");
        assert!(time < LINGER, "{time:?}");
        // Too long, a byte at a time.
        let (_, time) = kept(&mut refused(&server, 1 << 30), b"a");
        assert!(time < LINGER * 3, "{time:?}");
        // A seat that only waits goes to the next client.
        let mut first = refused(&server, 1 << 30);
        let _second = refused(&server, 1 << 30);
        let mut third = server.connect();
        assert!(answered(&mut third));
        let (_, time) = kept(&mut first, b"a");
        assert!(time < LINGER / 2, "{time:?}");
        // Idle connections end at once when the server stops.
        let start = std::time::Instant::now();
        server.stop.take().unwrap().send(()).unwrap();
        assert!(closed(&mut third, Duration::from_secs(5)));
        drop(third);
        let done = server.done.recv_timeout(Duration::from_secs(10));
        assert!(matches!(done, Ok(Ok(()))));
        assert!(start.elapsed() < LINGER * 3);
    }
}
