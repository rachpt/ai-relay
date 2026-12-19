//! Manual: cargo test --locked --test proxy_soak -- --ignored --nocapture
//! AI_RELAY_SOAK_SECS=86400 for 24h; AI_RELAY_SOAK_CONNECT=1 adds a tunnel per round.
use ai_relay::{
    config::Config,
    proxy::{self, ProxyHandle},
};
use std::{io, net::SocketAddr, ops::RangeInclusive, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    time::{Instant, sleep, sleep_until, timeout},
};

type Socket = BufReader<TcpStream>;
const LOOPBACK: &str = "127.0.0.1:0";
const ROUND_LIMIT: Duration = Duration::from_secs(5);

fn setting(name: &str, default: u64, valid: RangeInclusive<u64>) -> u64 {
    let Some(value) = std::env::var_os(name) else {
        return default;
    };
    value
        .to_str()
        .and_then(|s| s.parse().ok())
        .filter(|n| valid.contains(n))
        .unwrap_or_else(|| panic!("{name} must be in {valid:?}"))
}

async fn pair(
    proxy: SocketAddr,
    upstream: &TcpListener,
    request: &str,
) -> io::Result<(Socket, Socket)> {
    let mut client = TcpStream::connect(proxy).await?;
    client.write_all(request.as_bytes()).await?;
    let (peer, _) = upstream.accept().await?;
    Ok((BufReader::new(client), BufReader::new(peer)))
}

async fn head(socket: &mut Socket) -> io::Result<String> {
    let mut input = socket.take(4096);
    let mut text = String::new();
    while !text.ends_with("\r\n\r\n") {
        assert_ne!(input.read_line(&mut text).await?, 0, "incomplete HTTP head");
    }
    Ok(text)
}

async fn receive<const N: usize>(socket: &mut Socket, expected: &[u8; N]) -> io::Result<()> {
    let mut bytes = [0; N];
    socket.read_exact(&mut bytes).await?;
    assert!(&bytes == expected, "unexpected payload");
    Ok(())
}

async fn tunnel(proxy: &ProxyHandle, upstream: &TcpListener) -> io::Result<()> {
    let target = upstream.local_addr()?;
    let request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n");
    let (mut client, mut peer) = pair(proxy.local_addr(), upstream, &request).await?;
    assert!(head(&mut client).await?.starts_with("HTTP/1.1 200 "));
    assert_eq!(proxy.metrics().snapshot().active_tunnels, 1);
    client.write_all(b"ping").await?;
    client.shutdown().await?;
    receive(&mut peer, b"ping").await?;
    assert_eq!(peer.read(&mut [0]).await?, 0);
    peer.write_all(b"pong").await?;
    peer.shutdown().await?;
    receive(&mut client, b"pong").await?;
    assert_eq!(client.read(&mut [0]).await?, 0);
    Ok(())
}

async fn round(
    proxy: &ProxyHandle,
    upstream: &TcpListener,
    connect: bool,
    n: u64,
) -> io::Result<()> {
    let addr = proxy.local_addr();
    let metrics = proxy.metrics();
    let get = "GET /events HTTP/1.1\r\nHost: test\r\n\r\n";
    let (mut events, mut source) = pair(addr, upstream, get).await?;
    assert!(head(&mut source).await?.starts_with("GET /events "));
    // Withhold the second nine-byte event so only client cancellation can end the stream.
    source
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 18\r\n\r\ndata: 1\n\n")
        .await?;
    let headers = head(&mut events).await?;
    assert!(headers.starts_with("HTTP/1.1 200 ") && headers.contains("text/event-stream"));
    receive(&mut events, b"data: 1\n\n").await?;

    let post =
        "POST /data HTTP/1.1\r\nHost: test\r\nConnection: close\r\nContent-Length: 4\r\n\r\nping";
    let (mut client, mut peer) = pair(addr, upstream, post).await?;
    assert!(head(&mut peer).await?.starts_with("POST /data "));
    receive(&mut peer, b"ping").await?;
    let busy = metrics.snapshot();
    assert_eq!(busy.active_requests, 2);
    assert_eq!(busy.inbound_connections, 2);
    peer.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\npong")
        .await?;
    assert!(head(&mut client).await?.starts_with("HTTP/1.1 200 "));
    receive(&mut client, b"pong").await?;
    assert_eq!(client.read(&mut [0]).await?, 0);
    if connect {
        tunnel(proxy, upstream).await?;
    }

    assert_eq!(metrics.snapshot().errors, n - 1);
    drop(events);
    assert!(matches!(
        source.read(&mut [0]).await.map_err(|e| e.kind()),
        Ok(0) | Err(io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted)
    ));
    loop {
        let s = metrics.snapshot();
        if s.active_requests == 0 && s.active_tunnels == 0 && s.inbound_connections == 0 {
            assert_eq!(s.total_requests, n * (2 + u64::from(connect)));
            assert_eq!(s.errors, n, "exactly one cancellation per round");
            assert!(!s.saturated);
            return Ok(());
        }
        sleep(Duration::from_millis(10)).await;
    }
}

fn sample(start: Instant, rounds: u64, connect: bool) {
    let secs = start.elapsed().as_secs();
    let tunnels = rounds * u64::from(connect);
    eprint!("elapsed_s={secs} http_ok={rounds} sse_cancel_ok={rounds} connect_ok={tunnels}");
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            APP_MEMORY_INFORMATION, GetCurrentProcess, GetProcessHandleCount,
            GetProcessInformation, ProcessAppMemoryInfo,
        };
        let mut count = 0;
        let mut memory = APP_MEMORY_INFORMATION::default();
        // SAFETY: the current-process pseudo-handle needs no close. Both writable outputs
        // live through the calls; the information class and size match the supplied struct.
        let (handles, commit) = unsafe {
            let process = GetCurrentProcess();
            let handles = (GetProcessHandleCount(process, &mut count) != 0).then_some(count);
            let ok = GetProcessInformation(
                process,
                ProcessAppMemoryInfo,
                (&raw mut memory).cast(),
                size_of::<APP_MEMORY_INFORMATION>() as u32,
            );
            (handles, (ok != 0).then_some(memory.PrivateCommitUsage))
        };
        eprint!(" handles={handles:?} private_commit_bytes={commit:?}");
    }
    eprintln!();
}

#[tokio::test]
#[ignore = "manual loopback soak; 10s by default, set AI_RELAY_SOAK_SECS=86400 for 24h"]
async fn mixed_loopback_soak() -> Result<(), Box<dyn std::error::Error>> {
    let seconds = setting("AI_RELAY_SOAK_SECS", 10, 1..=86_400);
    let connect = setting("AI_RELAY_SOAK_CONNECT", 0, 0..=1) == 1;
    let upstream = TcpListener::bind(LOOPBACK).await?;
    let target = upstream.local_addr()?;
    let mut cfg = Config::default();
    cfg.upstream.url = format!("http://{target}/");
    cfg.proxy.connect_enabled = connect;
    cfg.proxy.connect_allowed_ports = vec![target.port()];
    cfg.network.max_active_requests = 2;
    cfg.network.response_body_idle_timeout_secs = 0;
    cfg.network.shutdown_grace_secs = 1;
    let listener = TcpListener::bind(LOOPBACK).await?;
    let proxy = timeout(
        Duration::from_secs(15),
        proxy::start_on_listener(cfg, listener),
    )
    .await
    .expect("proxy startup timed out")?;

    let start = Instant::now();
    let end = start + Duration::from_secs(seconds);
    let mut next_sample = start;
    let mut rounds = 0;
    while Instant::now() < end {
        timeout(ROUND_LIMIT, round(&proxy, &upstream, connect, rounds + 1))
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "timeout after {rounds} rounds: {:?}",
                    proxy.metrics().snapshot()
                )
            })?;
        rounds += 1;
        if Instant::now() >= next_sample {
            sample(start, rounds, connect);
            next_sample = Instant::now() + Duration::from_secs(300);
        }
        sleep_until(end.min(Instant::now() + Duration::from_millis(500))).await;
    }
    assert!(rounds > 0);
    sample(start, rounds, connect);
    timeout(ROUND_LIMIT, proxy.shutdown())
        .await
        .expect("proxy shutdown timed out")?;
    Ok(())
}
