//! Socket hygiene: every public, internal and outbound connection must end even when its peer vanishes
//! without a FIN or a reset (NAT timeouts, mobile clients, a crashed machine) or only half-closes.
//!
//! - TCP keepalive on every socket, so the kernel notices a dead peer;
//! - an idle timeout on carried connections (nothing in either direction), and a shorter one once either
//!   direction has ended, so a half-closed connection whose other side never ends is closed too;
//! - the open file limit raised to the hard limit, and accept loops that back off when it is reached.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::Instant;
use tracing::{info, warn};

/// First keepalive probe after this much silence, then every `KEEPALIVE_INTERVAL`; a peer that answers none of
/// `KEEPALIVE_RETRIES` probes is gone (about two minutes in all).
const KEEPALIVE_TIME: Duration = Duration::from_secs(60);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
const KEEPALIVE_RETRIES: u32 = 4;
const COPY_BUFFER: usize = 32 * 1024;

/// Turns on TCP keepalive.
pub fn keepalive(stream: &TcpStream) {
    let params = socket2::TcpKeepalive::new()
        .with_time(KEEPALIVE_TIME)
        .with_interval(KEEPALIVE_INTERVAL)
        .with_retries(KEEPALIVE_RETRIES);
    let _ = socket2::SockRef::from(stream).set_tcp_keepalive(&params);
}

/// Connections the kernel queues before they are accepted. Tokio's default of 1024 overflowed in reconnect
/// storms (the kernel then drops handshakes, which the proxy reports as failed connections); the kernel caps
/// this at `net.core.somaxconn`.
const LISTEN_BACKLOG: u32 = 16 * 1024;

/// Binds a listener with a backlog deep enough for reconnect storms.
pub fn listen(address: std::net::SocketAddr) -> io::Result<tokio::net::TcpListener> {
    let socket = if address.is_ipv6() {
        tokio::net::TcpSocket::new_v6()?
    } else {
        tokio::net::TcpSocket::new_v4()?
    };
    // As std's and Tokio's own bind do, so a restarted server can bind while old connections linger.
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    socket.bind(address)?;
    socket.listen(LISTEN_BACKLOG)
}

/// TCP keepalive, and no Nagle delay: the server forwards whatever it has at once (control messages, data
/// frames, TLS records), and Nagle's wait for an ACK held small writes back for the peer's delayed ACK (40 ms).
pub fn tune(stream: &TcpStream) {
    keepalive(stream);
    let _ = stream.set_nodelay(true);
}

/// Placeholder peer address for connections accepted from a Unix domain socket (replaced by the PROXY protocol
/// header on the TLS listener).
pub const UNIX_PEER_PLACEHOLDER: std::net::SocketAddr =
    std::net::SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 0);

/// A public connection: TCP (Fly, local) or a Unix stream socket (systemd socket activation on Inferno).
pub enum Conn {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(tokio::net::UnixStream),
}

impl From<TcpStream> for Conn {
    fn from(stream: TcpStream) -> Self {
        Self::Tcp(stream)
    }
}

#[cfg(unix)]
impl From<tokio::net::UnixStream> for Conn {
    fn from(stream: tokio::net::UnixStream) -> Self {
        Self::Unix(stream)
    }
}

impl Conn {
    pub fn tune(&self) {
        if let Self::Tcp(stream) = self {
            tune(stream);
        }
    }

    pub fn set_nodelay(&self, nodelay: bool) -> io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.set_nodelay(nodelay),
            #[cfg(unix)]
            Self::Unix(_) => Ok(()),
        }
    }

    pub fn limit_unsent(&self, bytes: u32) {
        if let Self::Tcp(stream) = self {
            limit_unsent(stream, bytes);
        }
    }

    pub fn set_zero_linger(&self) -> io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.set_zero_linger(),
            #[cfg(unix)]
            Self::Unix(_) => Ok(()),
        }
    }

    pub fn split(&mut self) -> (ConnRead<'_>, ConnWrite<'_>) {
        match self {
            Self::Tcp(stream) => {
                let (read, write) = stream.split();
                (ConnRead::Tcp(read), ConnWrite::Tcp(write))
            }
            #[cfg(unix)]
            Self::Unix(stream) => {
                let (read, write) = stream.split();
                (ConnRead::Unix(read), ConnWrite::Unix(write))
            }
        }
    }
}

impl AsyncRead for Conn {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
        buffer: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(stream) => std::pin::Pin::new(stream).poll_read(context, buffer),
            #[cfg(unix)]
            Self::Unix(stream) => std::pin::Pin::new(stream).poll_read(context, buffer),
        }
    }
}

impl AsyncWrite for Conn {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
        data: &[u8],
    ) -> std::task::Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Tcp(stream) => std::pin::Pin::new(stream).poll_write(context, data),
            #[cfg(unix)]
            Self::Unix(stream) => std::pin::Pin::new(stream).poll_write(context, data),
        }
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(stream) => std::pin::Pin::new(stream).poll_flush(context),
            #[cfg(unix)]
            Self::Unix(stream) => std::pin::Pin::new(stream).poll_flush(context),
        }
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(stream) => std::pin::Pin::new(stream).poll_shutdown(context),
            #[cfg(unix)]
            Self::Unix(stream) => std::pin::Pin::new(stream).poll_shutdown(context),
        }
    }

    fn poll_write_vectored(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
        buffers: &[io::IoSlice<'_>],
    ) -> std::task::Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Tcp(stream) => std::pin::Pin::new(stream).poll_write_vectored(context, buffers),
            #[cfg(unix)]
            Self::Unix(stream) => std::pin::Pin::new(stream).poll_write_vectored(context, buffers),
        }
    }

    fn is_write_vectored(&self) -> bool {
        match self {
            Self::Tcp(stream) => stream.is_write_vectored(),
            #[cfg(unix)]
            Self::Unix(stream) => stream.is_write_vectored(),
        }
    }
}

/// Borrowed read half of a [`Conn`], without the lock `tokio::io::split` takes.
pub enum ConnRead<'a> {
    Tcp(tokio::net::tcp::ReadHalf<'a>),
    #[cfg(unix)]
    Unix(tokio::net::unix::ReadHalf<'a>),
}

impl AsyncRead for ConnRead<'_> {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
        buffer: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(read) => std::pin::Pin::new(read).poll_read(context, buffer),
            #[cfg(unix)]
            Self::Unix(read) => std::pin::Pin::new(read).poll_read(context, buffer),
        }
    }
}

/// Borrowed write half of a [`Conn`], without the lock `tokio::io::split` takes.
pub enum ConnWrite<'a> {
    Tcp(tokio::net::tcp::WriteHalf<'a>),
    #[cfg(unix)]
    Unix(tokio::net::unix::WriteHalf<'a>),
}

impl ConnWrite<'_> {
    #[cfg(unix)]
    pub fn raw_fd(&self) -> std::os::fd::RawFd {
        use std::os::fd::AsRawFd;
        match self {
            Self::Tcp(write) => AsRef::<TcpStream>::as_ref(write).as_raw_fd(),
            Self::Unix(write) => AsRef::<tokio::net::UnixStream>::as_ref(write).as_raw_fd(),
        }
    }
}

impl AsyncWrite for ConnWrite<'_> {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
        data: &[u8],
    ) -> std::task::Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Tcp(write) => std::pin::Pin::new(write).poll_write(context, data),
            #[cfg(unix)]
            Self::Unix(write) => std::pin::Pin::new(write).poll_write(context, data),
        }
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(write) => std::pin::Pin::new(write).poll_flush(context),
            #[cfg(unix)]
            Self::Unix(write) => std::pin::Pin::new(write).poll_flush(context),
        }
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(write) => std::pin::Pin::new(write).poll_shutdown(context),
            #[cfg(unix)]
            Self::Unix(write) => std::pin::Pin::new(write).poll_shutdown(context),
        }
    }
}

/// A public listener: TCP or a Unix stream socket.
pub enum Listener {
    Tcp(tokio::net::TcpListener),
    #[cfg(unix)]
    Unix(tokio::net::UnixListener),
}

impl From<tokio::net::TcpListener> for Listener {
    fn from(listener: tokio::net::TcpListener) -> Self {
        Self::Tcp(listener)
    }
}

#[cfg(unix)]
impl From<tokio::net::UnixListener> for Listener {
    fn from(listener: tokio::net::UnixListener) -> Self {
        Self::Unix(listener)
    }
}

impl Listener {
    pub async fn accept(&self) -> io::Result<(Conn, std::net::SocketAddr)> {
        match self {
            Self::Tcp(listener) => {
                let (stream, peer) = listener.accept().await?;
                Ok((Conn::Tcp(stream), peer))
            }
            #[cfg(unix)]
            Self::Unix(listener) => {
                let (stream, _) = listener.accept().await?;
                Ok((Conn::Unix(stream), UNIX_PEER_PLACEHOLDER))
            }
        }
    }
}

/// Unix stream listeners handed over by systemd socket activation (`fd 3` HTTP, `fd 4` TLS + PROXY v2).
#[cfg(unix)]
pub struct ActivatedSockets {
    pub http: tokio::net::UnixListener,
    pub tls: tokio::net::UnixListener,
}

/// Parses `LISTEN_FDS` and `LISTEN_PID` following `sd_listen_fds(3)` semantics. Returns `Ok(None)` when socket
/// activation is absent or meant for another PID, `Ok(Some(count))` when `count >= 2`, and an error when
/// `LISTEN_FDS` is malformed or `1` (both HTTP fd 3 and TLS fd 4 are required).
pub fn parse_listen_fds(
    listen_fds: Option<&str>,
    listen_pid: Option<&str>,
    pid: u32,
) -> anyhow::Result<Option<usize>> {
    let Some(fds) = listen_fds.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if let Some(target) = listen_pid.filter(|value| !value.is_empty()) {
        let target: u32 = target
            .parse()
            .map_err(|error| anyhow::anyhow!("invalid LISTEN_PID {target:?}: {error}"))?;
        if target != pid {
            return Ok(None);
        }
    }
    let count: usize = fds
        .parse()
        .map_err(|error| anyhow::anyhow!("invalid LISTEN_FDS {fds:?}: {error}"))?;
    match count {
        0 => Ok(None),
        1 => anyhow::bail!("LISTEN_FDS=1: expected at least 2 sockets (fd 3 HTTP, fd 4 TLS)"),
        n => Ok(Some(n)),
    }
}

/// Claims systemd socket-activated Unix stream listeners on fd 3 (HTTP) and fd 4 (TLS), when `LISTEN_FDS >= 2`
/// and `LISTEN_PID` is unset or matches this process.
#[cfg(unix)]
pub fn listen_fds() -> anyhow::Result<Option<ActivatedSockets>> {
    const SD_LISTEN_FDS_START: std::os::fd::RawFd = 3;
    let fds = std::env::var("LISTEN_FDS").ok();
    let pid = std::env::var("LISTEN_PID").ok();
    if parse_listen_fds(fds.as_deref(), pid.as_deref(), std::process::id())?.is_none() {
        return Ok(None);
    }
    let http = unix_listener_from_fd(SD_LISTEN_FDS_START)
        .map_err(|error| anyhow::anyhow!("socket activation fd 3 (HTTP): {error}"))?;
    let tls = unix_listener_from_fd(SD_LISTEN_FDS_START + 1)
        .map_err(|error| anyhow::anyhow!("socket activation fd 4 (TLS): {error}"))?;
    Ok(Some(ActivatedSockets { http, tls }))
}

#[cfg(unix)]
fn unix_listener_from_fd(fd: std::os::fd::RawFd) -> io::Result<tokio::net::UnixListener> {
    use std::os::fd::FromRawFd;
    // SAFETY: fcntl(F_GETFD/F_SETFD) only inspects and sets descriptor flags on `fd`; fails with EBADF if `fd`
    // is not open. Setting FD_CLOEXEC matches sd_listen_fds(3) so child processes (e.g. DNS_HOOK) do not inherit
    // the listening sockets.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: systemd passed ownership of `fd` to this process (verified via LISTEN_FDS and LISTEN_PID) and
    // `listen_fds` is called once at startup.
    let listener = unsafe { std::os::unix::net::UnixListener::from_raw_fd(fd) };
    listener.set_nonblocking(true)?;
    tokio::net::UnixListener::from_std(listener)
}

/// How long a carried connection may go without traffic.
#[derive(Debug, Clone, Copy)]
pub struct Timeouts {
    /// Nothing in either direction: long enough for idle but valid connections (WebSockets, keep-alive).
    pub idle: Duration,
    /// Once either direction has ended, the other must move within this long.
    pub half_close: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            idle: Duration::from_secs(15 * 60),
            half_close: Duration::from_secs(60),
        }
    }
}

/// When a carried connection last moved, shared by its two directions.
pub struct Activity {
    start: Instant,
    /// Milliseconds after `start`.
    last: AtomicU64,
    half_closed: AtomicBool,
}

impl Default for Activity {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            last: AtomicU64::new(0),
            half_closed: AtomicBool::new(false),
        }
    }
}

impl Activity {
    pub fn touch(&self) {
        let elapsed = self.start.elapsed().as_millis() as u64;
        self.last.fetch_max(elapsed, Ordering::Relaxed);
    }

    /// One direction ended; the other now gets `Timeouts::half_close`.
    pub fn half_close(&self) {
        self.touch();
        self.half_closed.store(true, Ordering::Relaxed);
    }

    /// Resolves once the connection has been quiet for longer than allowed.
    pub async fn expired(&self, timeouts: Timeouts) {
        loop {
            let limit = if self.half_closed.load(Ordering::Relaxed) {
                timeouts.half_close
            } else {
                timeouts.idle
            };
            let deadline =
                self.start + Duration::from_millis(self.last.load(Ordering::Relaxed)) + limit;
            let now = Instant::now();
            if now >= deadline {
                return;
            }
            // Wake at least every `half_close`, so a half-close shortens the wait.
            tokio::time::sleep_until(deadline.min(now + timeouts.half_close)).await;
        }
    }
}

/// Copies both directions until both have ended. A FIN is passed on as a half-close; the connection ends with
/// an error on a failure in either direction or when it stays quiet for longer than `timeouts` allow. The
/// caller then resets both sockets.
pub async fn splice<A, B>(a: &mut A, b: &mut B, timeouts: Timeouts) -> io::Result<()>
where
    A: AsyncRead + AsyncWrite + Unpin,
    B: AsyncRead + AsyncWrite + Unpin,
{
    let activity = Activity::default();
    let (mut a_read, mut a_write) = tokio::io::split(a);
    let (mut b_read, mut b_write) = tokio::io::split(b);
    let forward = copy(&mut a_read, &mut b_write, &activity);
    let backward = copy(&mut b_read, &mut a_write, &activity);
    tokio::pin!(forward, backward);
    let (mut forward_done, mut backward_done) = (false, false);
    while !(forward_done && backward_done) {
        tokio::select! {
            result = &mut forward, if !forward_done => {
                result?;
                forward_done = true;
            }
            result = &mut backward, if !backward_done => {
                result?;
                backward_done = true;
            }
            () = activity.expired(timeouts) => {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "connection idle"));
            }
        }
    }
    Ok(())
}

async fn copy<R, W>(read: &mut R, write: &mut W, activity: &Activity) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buffer = vec![0u8; COPY_BUFFER];
    loop {
        let read = read.read(&mut buffer).await?;
        if read == 0 {
            activity.half_close();
            return write.shutdown().await;
        }
        write.write_all(&buffer[..read]).await?;
        activity.touch();
    }
}

/// Keeps at most `bytes` not yet sent in a socket's send buffer (`TCP_NOTSENT_LOWAT`, Linux): data in flight
/// is not limited, so throughput is not either, but data for a peer that stopped reading waits in the server's
/// budgeted queue rather than in megabytes of kernel memory, and writes complete as the peer reads instead of
/// once half of a large buffer is free.
pub fn limit_unsent(stream: &TcpStream, bytes: u32) {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let value = libc::c_int::try_from(bytes).unwrap_or(libc::c_int::MAX);
        // SAFETY: setsockopt reads one int from the pointer, which outlives the call; the descriptor is open while
        // `stream` is borrowed.
        unsafe {
            libc::setsockopt(
                stream.as_raw_fd(),
                libc::IPPROTO_TCP,
                libc::TCP_NOTSENT_LOWAT,
                std::ptr::from_ref(&value).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (stream, bytes);
    }
}

/// Bytes in a socket's send queue that the peer has not acknowledged yet (Linux; `None` elsewhere). Falling,
/// it shows the peer reading even while a write waits: the kernel wakes writers only once much of a large send
/// buffer is free.
pub fn unacked(socket: std::os::fd::RawFd) -> Option<usize> {
    #[cfg(target_os = "linux")]
    {
        let mut queued: libc::c_int = 0;
        // SAFETY: TIOCOUTQ writes one int to the pointer, which outlives the call. The caller keeps the socket
        // open.
        let result = unsafe { libc::ioctl(socket, libc::TIOCOUTQ, &mut queued) };
        (result == 0).then(|| usize::try_from(queued).unwrap_or(0))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = socket;
        None
    }
}

/// Open file descriptors of this process (Linux), for `/api/admin/stats`.
pub fn open_fds() -> Option<usize> {
    std::fs::read_dir("/proc/self/fd").ok().map(Iterator::count)
}

/// The memory this process may use: the machine's, or its cgroup's limit when lower.
///
/// Under systemd sandboxes with `ProcSubset=pid`, `/proc/meminfo` is hidden and the unit's limit lives in its
/// own cgroup v2 directory (from `/proc/self/cgroup`), so either source alone is accepted.
pub fn memory_limit() -> Option<u64> {
    let total = std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|meminfo| {
            meminfo
                .lines()
                .find_map(|line| line.strip_prefix("MemTotal:"))?
                .trim()
                .trim_end_matches(" kB")
                .parse::<u64>()
                .ok()
                .map(|kb| kb * 1024)
        });
    let read_max = |path: &std::path::Path| {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|limit| limit.trim().parse::<u64>().ok())
    };
    let own_cgroup = std::fs::read_to_string("/proc/self/cgroup")
        .ok()
        .and_then(|text| {
            let rel = text.lines().find_map(|line| line.strip_prefix("0::"))?;
            let rel = rel.trim().trim_start_matches('/');
            (!rel.is_empty()).then(|| {
                std::path::Path::new("/sys/fs/cgroup")
                    .join(rel)
                    .join("memory.max")
            })
        })
        .and_then(|path| read_max(&path));
    let cgroup = own_cgroup.or_else(|| read_max(std::path::Path::new("/sys/fs/cgroup/memory.max")));
    match (total, cgroup) {
        (Some(total), Some(cgroup)) => Some(total.min(cgroup)),
        (total, cgroup) => total.or(cgroup),
    }
}

/// The open file limit asked for when the process may raise its hard limit (root, as on Fly). Fly's machines
/// start with a hard limit of 10,240, which a connection flood reached (November 2026).
pub const FD_LIMIT: u64 = 65_536;

/// The hard limit to ask for: `FD_LIMIT`, or the kernel's ceiling (`fs.nr_open`) when lower, and never below the
/// current hard limit.
pub fn fd_hard_target(hard: u64, nr_open: Option<u64>) -> u64 {
    FD_LIMIT.min(nr_open.unwrap_or(FD_LIMIT)).max(hard)
}

/// Raises the open file limit: every connection holds at least one descriptor. The hard limit goes up to
/// `fd_hard_target` when the process may (root), and the soft limit to the hard limit.
pub fn raise_fd_limit() {
    #[cfg(unix)]
    {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: getrlimit and setrlimit only read and write the struct passed to them.
        if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
            warn!(error = %io::Error::last_os_error(), "could not read the open file limit");
            return;
        }
        let (soft, hard) = (limit.rlim_cur, limit.rlim_max);
        let nr_open = std::fs::read_to_string("/proc/sys/fs/nr_open")
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok());
        let target = fd_hard_target(hard, nr_open);
        let raised = target > hard && {
            let wanted = libc::rlimit {
                rlim_cur: target,
                rlim_max: target,
            };
            // SAFETY: as above.
            unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &wanted) == 0 }
        };
        if !raised && soft < hard {
            limit.rlim_cur = limit.rlim_max;
            // SAFETY: as above.
            if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } != 0 {
                warn!(soft, hard, error = %io::Error::last_os_error(), "could not raise the open file limit");
                return;
            }
        }
        // SAFETY: as above.
        if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
            return;
        }
        info!(
            previous_soft = soft,
            previous_hard = hard,
            soft = limit.rlim_cur,
            hard = limit.rlim_max,
            "open file limit"
        );
    }
}

/// Logs a failed accept and waits before the next one. Running out of descriptors (`EMFILE`, `ENFILE`) waits
/// longer, so the loop does not spin while connections close, and is logged at most every ten seconds.
pub struct AcceptErrors {
    what: &'static str,
    logged_at: Option<Instant>,
    suppressed: u64,
}

impl AcceptErrors {
    pub fn new(what: &'static str) -> Self {
        Self {
            what,
            logged_at: None,
            suppressed: 0,
        }
    }

    pub async fn failed(&mut self, error: io::Error) {
        let exhausted = matches!(error.raw_os_error(), Some(libc::EMFILE | libc::ENFILE));
        crate::metrics::accept_error(&error);
        if self
            .logged_at
            .is_none_or(|at| at.elapsed() >= Duration::from_secs(10))
        {
            let error_class = if exhausted { "emfile" } else { "other" };
            warn!(%error, error_class, suppressed = self.suppressed, "{}", self.what);
            self.logged_at = Some(Instant::now());
            self.suppressed = 0;
        } else {
            self.suppressed += 1;
        }
        let pause = if exhausted {
            Duration::from_millis(500)
        } else {
            Duration::from_millis(50)
        };
        tokio::time::sleep(pause).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    async fn pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (client, accepted) = tokio::join!(TcpStream::connect(address), listener.accept());
        (client.unwrap(), accepted.unwrap().0)
    }

    #[test]
    fn fd_hard_target_is_bounded_by_nr_open_and_never_lowers() {
        assert_eq!(fd_hard_target(10_240, Some(1_048_576)), FD_LIMIT);
        assert_eq!(fd_hard_target(10_240, None), FD_LIMIT);
        assert_eq!(fd_hard_target(10_240, Some(32_768)), 32_768);
        assert_eq!(fd_hard_target(1_048_576, Some(1_048_576)), 1_048_576);
        assert_eq!(fd_hard_target(10_240, Some(4_096)), 10_240);
    }

    const SHORT: Timeouts = Timeouts {
        idle: Duration::from_millis(400),
        half_close: Duration::from_millis(200),
    };

    #[tokio::test]
    async fn splice_carries_data_and_half_closes() {
        let (mut visitor, mut near) = pair().await;
        let (mut far, mut target) = pair().await;
        let splicing = tokio::spawn(async move { splice(&mut near, &mut far, SHORT).await });
        visitor.write_all(b"ping").await.unwrap();
        visitor.shutdown().await.unwrap();
        let mut received = Vec::new();
        target.read_to_end(&mut received).await.unwrap();
        assert_eq!(received, b"ping");
        target.write_all(b"pong").await.unwrap();
        target.shutdown().await.unwrap();
        let mut received = Vec::new();
        visitor.read_to_end(&mut received).await.unwrap();
        assert_eq!(received, b"pong");
        splicing.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn splice_ends_idle_connections() {
        let (_visitor, mut near) = pair().await;
        let (mut far, _target) = pair().await;
        let started = Instant::now();
        let result = splice(&mut near, &mut far, SHORT).await;
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() >= SHORT.idle);
    }

    #[tokio::test]
    async fn splice_ends_half_closed_connections() {
        let (visitor, mut near) = pair().await;
        let (mut far, _target) = pair().await;
        // The visitor goes away; the target keeps its side open and says nothing.
        drop(visitor);
        let started = Instant::now();
        let result = splice(&mut near, &mut far, SHORT).await;
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < SHORT.idle);
    }

    #[tokio::test]
    async fn activity_postpones_the_timeout() {
        let activity = Activity::default();
        let started = Instant::now();
        let touching = async {
            for _ in 0..4 {
                tokio::time::sleep(Duration::from_millis(150)).await;
                activity.touch();
            }
        };
        tokio::join!(touching, activity.expired(SHORT));
        assert!(started.elapsed() >= Duration::from_millis(600 + 400));
    }
}
