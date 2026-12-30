//! Configuration, from flags or the environment (Fly secrets and `[env]`).

use std::net::SocketAddr;
use std::path::PathBuf;

use clap::{Args, ValueEnum};

#[derive(Debug, Clone, Args)]
pub struct Config {
    /// The API domain; tunnels are `<id>.<domain>`.
    #[arg(long, env = "OPENTUNNEL_DOMAIN", default_value = "opentunnel.xyz")]
    pub domain: String,

    /// Public TLS: SNI routing for tunnels, and the API and website for the domain.
    #[arg(long, env = "TLS_LISTEN", default_value = "0.0.0.0:8443")]
    pub tls_listen: SocketAddr,

    /// Plain HTTP: health checks and redirects to HTTPS (or the whole app with `--http-mode serve`). `off`
    /// disables it.
    #[arg(long, env = "HTTP_LISTEN", default_value = "0.0.0.0:8080")]
    pub http_listen: String,

    #[arg(long, env = "HTTP_MODE", value_enum, default_value = "redirect")]
    pub http_mode: HttpMode,

    /// Expect a PROXY protocol (v1 or v2) header on every TLS connection, as Fly's `proxy_proto` handler sends.
    #[arg(long, env = "PROXY_PROTOCOL", default_value_t = false)]
    pub proxy_protocol: bool,

    /// MySQL (PlanetScale), e.g. `mysql://user:password@host/opentunnel?ssl-mode=VERIFY_IDENTITY`. TLS is
    /// required except for a database on loopback.
    #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
    pub database_url: Option<String>,

    /// Connections per machine. Every attach and API call holds one for a round trip to the database, which is
    /// slow from regions far from it, so reconnect bursts need room.
    #[arg(long, env = "DATABASE_POOL_SIZE", default_value_t = 50)]
    pub database_pool_size: u32,

    /// At startup, how long to keep retrying an unreachable database before exiting with an error, so the
    /// platform restarts the machine. 0 waits forever. Only startup: a running server rides out outages.
    #[arg(long, env = "STARTUP_DB_TIMEOUT_MS", default_value_t = 120_000)]
    pub startup_db_timeout_ms: u64,

    /// The built website (`vite build` output).
    #[arg(long, env = "WEBSITE_DIR", default_value = "/app/website")]
    pub website_dir: PathBuf,

    /// Serve this certificate chain for the domain instead of issuing one.
    #[arg(long, env = "TLS_CERT_FILE", requires = "tls_key_file")]
    pub tls_cert_file: Option<PathBuf>,

    #[arg(long, env = "TLS_KEY_FILE", requires = "tls_cert_file")]
    pub tls_key_file: Option<PathBuf>,

    /// Serve this PEM certificate chain for the domain instead of issuing one (alternative to `TLS_CERT_FILE`).
    #[arg(
        long,
        env = "TLS_CERT_PEM",
        requires = "tls_key_pem",
        conflicts_with_all = ["tls_cert_file", "tls_key_file"],
        allow_hyphen_values = true,
        hide_env_values = true
    )]
    pub tls_cert_pem: Option<String>,

    /// PEM private key matching `TLS_CERT_PEM`.
    #[arg(
        long,
        env = "TLS_KEY_PEM",
        requires = "tls_cert_pem",
        conflicts_with_all = ["tls_cert_file", "tls_key_file"],
        allow_hyphen_values = true,
        hide_env_values = true
    )]
    pub tls_key_pem: Option<String>,

    /// Who signs certificates. `local` is an INSECURE built-in CA for development and tests.
    #[arg(long, env = "ISSUER", value_enum, default_value = "acme")]
    pub issuer: IssuerKind,

    /// Where to write the local test CA's certificate, for clients to trust.
    #[arg(long, env = "LOCAL_CA_FILE")]
    pub local_ca_file: Option<PathBuf>,

    #[arg(long, env = "LOCAL_CA_VALIDITY_DAYS", default_value_t = 90)]
    pub local_ca_validity_days: u32,

    #[arg(
        long,
        env = "ACME_URL",
        default_value = "https://acme.zerossl.com/v2/DV90"
    )]
    pub acme_url: String,

    #[arg(long, env = "ACME_EMAIL", default_value = "acme@opentunnel.xyz")]
    pub acme_email: String,

    #[arg(long, env = "ACME_EAB_KID", hide_env_values = true)]
    pub acme_eab_kid: Option<String>,

    #[arg(long, env = "ACME_EAB_HMAC_KEY", hide_env_values = true)]
    pub acme_eab_hmac_key: Option<String>,

    /// The ACME account key, a P-256 private JWK (the Worker's secret, so the ZeroSSL account stays the same).
    #[arg(long, env = "ACME_ACCOUNT_KEY_JWK", hide_env_values = true)]
    pub acme_account_key_jwk: Option<String>,

    /// Extra PEM roots to trust for the ACME server (Pebble's).
    #[arg(long, env = "ACME_CA_BUNDLE")]
    pub acme_ca_bundle: Option<PathBuf>,

    #[arg(
        long,
        env = "ACME_DNS_PROPAGATION_TIMEOUT_MS",
        default_value_t = 10_000
    )]
    pub acme_dns_propagation_timeout_ms: u64,

    #[arg(long, env = "ACME_POLL_INTERVAL_MS", default_value_t = 5_000)]
    pub acme_poll_interval_ms: u64,

    #[arg(long, env = "DNS_PROVIDER", value_enum, default_value = "cloudflare")]
    pub dns_provider: DnsKind,

    /// The executable run with `--dns-provider exec`: `<hook> create|delete <name> <value>`.
    #[arg(long, env = "DNS_HOOK")]
    pub dns_hook: Option<PathBuf>,

    #[arg(
        long,
        env = "CLOUDFLARE_ZONE_ID",
        default_value = "43d8e5cf1c0ccc8c3868125be74a5e68"
    )]
    pub cloudflare_zone_id: String,

    /// DNS edit on the zone, only for DNS-01 challenges.
    #[arg(long, env = "CLOUDFLARE_API_TOKEN", hide_env_values = true)]
    pub cloudflare_api_token: Option<String>,

    #[arg(
        long,
        env = "CLOUDFLARE_API_URL",
        default_value = "https://api.cloudflare.com/client/v4"
    )]
    pub cloudflare_api_url: String,

    /// pebble-challtestsrv's management API, with `--dns-provider challtestsrv`.
    #[arg(
        long,
        env = "CHALLTESTSRV_URL",
        default_value = "http://127.0.0.1:8055"
    )]
    pub challtestsrv_url: String,

    #[arg(long, env = "ISSUANCE_CONCURRENCY", default_value_t = 4)]
    pub issuance_concurrency: usize,

    #[arg(long, env = "ISSUANCE_RETRY_DELAY_MS", default_value_t = 15_000)]
    pub issuance_retry_delay_ms: u64,

    /// The platform event stream's HTTP endpoint; analytics are off without it.
    #[arg(long, env = "ANALYTICS_URL")]
    pub analytics_url: Option<String>,

    #[arg(long, env = "ANALYTICS_TOKEN", hide_env_values = true)]
    pub analytics_token: Option<String>,

    /// Bearer secret for this server's /api/admin/*; the endpoints are off without it.
    #[arg(long, env = "ADMIN_TOKEN", hide_env_values = true)]
    pub admin_token: Option<String>,

    /// Running as one of many machines: the internal listener for forwarded visitors and control between
    /// machines, e.g. `[::]:9000` (bound to `FLY_PRIVATE_IP` on Fly, so only the private network reaches it).
    /// `off` (the default) runs a single machine without the mesh.
    #[arg(long, env = "INTERNAL_LISTEN", default_value = "off")]
    pub internal_listen: String,

    /// Where other machines reach this one's internal listener; defaults to `[FLY_PRIVATE_IP]:<port>`, else the
    /// bound address.
    #[arg(long, env = "INTERNAL_ADDRESS")]
    pub internal_address: Option<String>,

    /// The secret shared by all machines, required with `INTERNAL_LISTEN`.
    #[arg(long, env = "INTERNAL_TOKEN", hide_env_values = true)]
    pub internal_token: Option<String>,

    /// This machine's name in the mesh and on job leases (random when unset).
    #[arg(long, env = "FLY_MACHINE_ID")]
    pub machine_id: Option<String>,

    #[arg(long, env = "FLY_REGION", default_value = "local")]
    pub region: String,

    /// The machine's private network (6PN) address, set by Fly.
    #[arg(long, env = "FLY_PRIVATE_IP")]
    pub private_ip: Option<std::net::IpAddr>,

    /// The Fly app, set by Fly: peers are found as `<FLY_APP_NAME>.internal` unless `MESH_DNS` says otherwise.
    #[arg(long, env = "FLY_APP_NAME")]
    pub fly_app_name: Option<String>,

    /// Node hostname on Inferno; used for the machine ID when `FLY_MACHINE_ID` is unset.
    #[arg(long, env = "INFERNO_HOSTNAME")]
    pub inferno_hostname: Option<String>,

    /// Blue/green deploy slot on Inferno (`blue` or `green`); appended to `INFERNO_HOSTNAME` for the machine ID
    /// and selects the slot's port from `MESH_PORTS` (and offsets `METRICS_LISTEN` by +1 on `green`).
    #[arg(long, env = "INFERNO_SLOT")]
    pub inferno_slot: Option<String>,

    /// Region on Inferno; used when `FLY_REGION` is unset.
    #[arg(long, env = "INFERNO_REGION")]
    pub inferno_region: Option<String>,

    /// WireGuard mesh address on Inferno; used when `FLY_PRIVATE_IP` is unset.
    #[arg(long, env = "INFERNO_MESH_IP")]
    pub inferno_mesh_ip: Option<std::net::IpAddr>,

    /// A DNS name whose addresses are the other machines (at this machine's internal port, or each port in
    /// `MESH_PORTS`); `off` disables it. Defaults to `<FLY_APP_NAME>.internal`.
    #[arg(long, env = "MESH_DNS")]
    pub mesh_dns: Option<String>,

    /// Ports probed on every IP resolved from `MESH_DNS` (comma-separated, e.g. `9000,9001` for blue/green slots
    /// on the same host). When `INFERNO_SLOT` is set, `blue` binds the first port and `green` the second.
    #[arg(long, env = "MESH_PORTS", value_delimiter = ',')]
    pub mesh_ports: Vec<u16>,

    /// Other machines' internal addresses (`host:port`, comma-separated), in addition to `MESH_DNS`.
    #[arg(long, env = "MESH_PEERS", value_delimiter = ',')]
    pub mesh_peers: Vec<String>,

    /// How often the peers' DNS name is resolved again.
    #[arg(long, env = "MESH_DISCOVERY_MS", default_value_t = 5_000)]
    pub mesh_discovery_ms: u64,

    /// How often a mesh link sends a ping when it has nothing else to send.
    #[arg(long, env = "MESH_PING_MS", default_value_t = 1_000)]
    pub mesh_ping_ms: u64,

    /// A peer that sent nothing for this long is down: its link is closed and its bridges dropped.
    #[arg(long, env = "MESH_DEAD_MS", default_value_t = 5_000)]
    pub mesh_dead_ms: u64,

    /// A peer's mesh address must be the one its connection comes from (and, on Fly, what
    /// `<machine>.vm.<app>.internal` resolves to). Only for unusual networks; forwards go to that address.
    #[arg(long, env = "MESH_VERIFY_ADDRESS", default_value_t = true, action = clap::ArgAction::Set)]
    pub mesh_verify_address: bool,

    /// A tunnel connection with no traffic in either direction for this long is closed.
    #[arg(long, env = "CONNECTION_IDLE_TIMEOUT_MS", default_value_t = 900_000)]
    pub connection_idle_timeout_ms: u64,

    /// Once either direction of a tunnel connection has ended, the other is closed after this long without
    /// traffic.
    #[arg(long, env = "HALF_CLOSE_TIMEOUT_MS", default_value_t = 60_000)]
    pub half_close_timeout_ms: u64,

    /// Tunnels one client address may create: this many an hour on average (cluster-wide, counted in the
    /// database; IPv6 addresses by /64). 0 disables the limit.
    #[arg(long, env = "CREATE_RATE_PER_HOUR", default_value_t = 30)]
    pub create_rate_per_hour: u32,

    /// ... and this many at once.
    #[arg(long, env = "CREATE_RATE_BURST", default_value_t = 10)]
    pub create_rate_burst: u32,

    /// New certificates (a bind with a new CSR) one tunnel may request: this many a day on average. Binding the
    /// CSR it already has, and renewals, do not count. 0 disables the limit.
    #[arg(long, env = "ISSUANCE_RATE_PER_DAY", default_value_t = 5)]
    pub issuance_rate_per_day: u32,

    /// ... and this many at once.
    #[arg(long, env = "ISSUANCE_RATE_BURST", default_value_t = 5)]
    pub issuance_rate_burst: u32,

    /// While more certificate jobs than this are pending (cluster-wide), creating tunnels and requesting new
    /// certificates answer 503 instead of queueing more. 0 disables it.
    #[arg(long, env = "ISSUANCE_BACKLOG_LIMIT", default_value_t = 200)]
    pub issuance_backlog_limit: u64,

    /// Proxies whose `CF-Connecting-IP` header names the client (CIDRs, comma-separated). Defaults to
    /// Cloudflare's published ranges; `off` trusts no header. Requests from anywhere else are counted by their own
    /// address, whatever headers they send.
    #[arg(long, env = "TRUSTED_PROXY_RANGES", value_delimiter = ',')]
    pub trusted_proxy_ranges: Vec<String>,

    /// Public connections one bridge carries at once; a client advertising a lower `max_conns` gets that.
    #[arg(long, env = "MAX_CONNS_PER_BRIDGE", default_value_t = 256)]
    pub max_conns_per_bridge: usize,

    /// Public connections one tunnel carries at once on this machine, over all its bridges.
    #[arg(long, env = "MAX_CONNS_PER_TUNNEL", default_value_t = 1024)]
    pub max_conns_per_tunnel: usize,

    /// Bytes of connection data this machine holds in memory at once, both directions and all bridges
    /// together, on top of each bridge's and connection's own budget.
    #[arg(long, env = "BUFFERED_BYTES_LIMIT", default_value_t = 256 * 1024 * 1024)]
    pub buffered_bytes_limit: usize,

    /// Serves Prometheus metrics at `/metrics`, e.g. `[::]:9091` (Fly's scraper; no `[[services]]` entry exposes
    /// it). `off` (the default) disables it.
    #[arg(long, env = "METRICS_LISTEN", default_value = "off")]
    pub metrics_listen: String,

    /// After SIGTERM, how long the server keeps accepting connections (and serving the API) while bridges move
    /// to other machines; the proxy may still send new connections here for a few seconds.
    #[arg(long, env = "SHUTDOWN_DRAIN_MS", default_value_t = 10_000)]
    pub shutdown_drain_ms: u64,

    /// `json` lines (on Fly) or human-readable `text`.
    #[arg(long, env = "LOG_FORMAT", value_enum, default_value = "text")]
    pub log_format: crate::logging::LogFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HttpMode {
    Redirect,
    Serve,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum IssuerKind {
    Acme,
    Local,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum DnsKind {
    Cloudflare,
    /// An executable (`DNS_HOOK`) that creates and deletes the records, for self-hosted servers.
    Exec,
    Challtestsrv,
}

/// Decodes an env value passed either verbatim (starting with `raw_prefix`, e.g. `"-----"` for PEM or `"{"` for
/// JSON) or as single-line standard base64, avoiding newline/quote escaping issues in env transports.
fn decode_raw_or_base64(value: &str, raw_prefix: &str, name: &str) -> anyhow::Result<String> {
    use anyhow::Context as _;
    use base64::Engine as _;
    let trimmed = value.trim();
    if trimmed.starts_with(raw_prefix) {
        return Ok(value.to_owned());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(trimmed)
        .with_context(|| format!("{name} is neither raw ({raw_prefix}...) nor valid base64"))?;
    String::from_utf8(bytes).with_context(|| format!("{name} base64 is not valid UTF-8"))
}

/// Default internal port for `INTERNAL_LISTEN=auto` when `MESH_PORTS` is unset (`blue` = 9000, `green` = 9001).
const DEFAULT_INTERNAL_PORT: u16 = 9000;

/// Resolves the machine ID from Fly or Inferno environment values: `FLY_MACHINE_ID`, else
/// `<INFERNO_HOSTNAME>-<INFERNO_SLOT>` (or `<INFERNO_HOSTNAME>` when `INFERNO_SLOT` is unset).
pub fn machine_id_from(
    fly_machine_id: Option<&str>,
    inferno_hostname: Option<&str>,
    inferno_slot: Option<&str>,
) -> Option<String> {
    if let Some(id) = fly_machine_id.filter(|value| !value.is_empty()) {
        return Some(id.to_owned());
    }
    let host = inferno_hostname.filter(|value| !value.is_empty())?;
    match inferno_slot.filter(|value| !value.is_empty()) {
        Some(slot) => Some(format!("{host}-{slot}")),
        None => Some(host.to_owned()),
    }
}

impl Config {
    /// This instance's machine ID, falling back from `FLY_MACHINE_ID` to `INFERNO_HOSTNAME` (+ `INFERNO_SLOT`).
    pub fn resolved_machine_id(&self) -> Option<String> {
        machine_id_from(
            self.machine_id.as_deref(),
            self.inferno_hostname.as_deref(),
            self.inferno_slot.as_deref(),
        )
    }

    /// This instance's region, falling back from `FLY_REGION` to `INFERNO_REGION`, else `"local"`.
    pub fn resolved_region(&self) -> &str {
        if !self.region.is_empty() && self.region != "local" {
            return &self.region;
        }
        self.inferno_region
            .as_deref()
            .filter(|value| !value.is_empty())
            .unwrap_or("local")
    }

    /// This instance's private mesh IP, falling back from `FLY_PRIVATE_IP` to `INFERNO_MESH_IP`.
    pub fn resolved_private_ip(&self) -> Option<std::net::IpAddr> {
        self.private_ip.or(self.inferno_mesh_ip)
    }

    /// `0` for `blue`, `1` for `green`, `None` when `INFERNO_SLOT` is unset.
    pub fn slot_index(&self) -> anyhow::Result<Option<usize>> {
        match self.inferno_slot.as_deref() {
            None | Some("") => Ok(None),
            Some("blue") => Ok(Some(0)),
            Some("green") => Ok(Some(1)),
            Some(other) => anyhow::bail!("unknown INFERNO_SLOT {other:?} (expected blue or green)"),
        }
    }

    fn slot_mesh_port(&self, index: usize) -> anyhow::Result<u16> {
        if self.mesh_ports.is_empty() {
            return DEFAULT_INTERNAL_PORT
                .checked_add(u16::try_from(index).unwrap_or(u16::MAX))
                .ok_or_else(|| anyhow::anyhow!("internal port overflow for slot {index}"));
        }
        self.mesh_ports.get(index).copied().ok_or_else(|| {
            anyhow::anyhow!(
                "MESH_PORTS has {} port(s), need at least {} for INFERNO_SLOT={}",
                self.mesh_ports.len(),
                index + 1,
                self.inferno_slot.as_deref().unwrap_or("")
            )
        })
    }

    /// Resolves `INTERNAL_LISTEN` to the socket address to bind, applying `FLY_PRIVATE_IP` / `INFERNO_MESH_IP`
    /// and `INFERNO_SLOT` + `MESH_PORTS` selection.
    pub async fn resolve_internal_listen(&self) -> anyhow::Result<Option<SocketAddr>> {
        use anyhow::Context as _;
        let configured = self.internal_listen.as_str();
        match configured {
            "" | "off" => Ok(None),
            "auto" => {
                let ip = self
                    .resolved_private_ip()
                    .context("INTERNAL_LISTEN=auto requires INFERNO_MESH_IP or FLY_PRIVATE_IP")?;
                let index = self.slot_index()?.unwrap_or(0);
                let port = self.slot_mesh_port(index)?;
                Ok(Some(SocketAddr::new(ip, port)))
            }
            _ => {
                let mut address = tokio::net::lookup_host(configured)
                    .await
                    .with_context(|| format!("INTERNAL_LISTEN {configured}"))?
                    .next()
                    .with_context(|| format!("INTERNAL_LISTEN {configured} has no address"))?;
                // On Fly and Inferno, the private network only: never every interface.
                if address.ip().is_unspecified()
                    && let Some(private) = self.resolved_private_ip()
                {
                    address.set_ip(private);
                }
                if let Some(index) = self.slot_index()?
                    && !self.mesh_ports.is_empty()
                    && address.port() != 0
                {
                    address.set_port(self.slot_mesh_port(index)?);
                }
                Ok(Some(address))
            }
        }
    }

    /// Resolves `METRICS_LISTEN`, offsetting the port by +1 on `INFERNO_SLOT=green` so `blue` and `green` never
    /// collide during a rollout on the same host.
    pub fn resolved_metrics_listen(&self) -> anyhow::Result<Option<SocketAddr>> {
        use anyhow::Context as _;
        match self.metrics_listen.as_str() {
            "" | "off" => Ok(None),
            raw => {
                let mut address: SocketAddr = raw.parse().context("METRICS_LISTEN")?;
                if self.slot_index()? == Some(1) && address.port() != 0 {
                    let port = address
                        .port()
                        .checked_add(1)
                        .context("METRICS_LISTEN port overflow for INFERNO_SLOT=green")?;
                    address.set_port(port);
                }
                Ok(Some(address))
            }
        }
    }

    /// Returns `ACME_ACCOUNT_KEY_JWK`, accepting either raw JSON (`{...}`) or standard base64-encoded JSON.
    pub fn configured_acme_account_key_jwk(&self) -> anyhow::Result<Option<String>> {
        self.acme_account_key_jwk
            .as_deref()
            .filter(|value| !value.is_empty())
            .map(|value| decode_raw_or_base64(value, "{", "ACME_ACCOUNT_KEY_JWK"))
            .transpose()
    }

    /// Loads the configured static API-domain certificate and private key PEM, from `TLS_CERT_PEM`/`TLS_KEY_PEM`
    /// (raw PEM or standard base64-encoded PEM) or `TLS_CERT_FILE`/`TLS_KEY_FILE`. Returns `Ok(None)` when neither
    /// is set.
    pub fn configured_tls_certificate(&self) -> anyhow::Result<Option<(String, String)>> {
        use anyhow::Context as _;
        let cert_pem = self
            .tls_cert_pem
            .as_deref()
            .filter(|value| !value.is_empty());
        let key_pem = self
            .tls_key_pem
            .as_deref()
            .filter(|value| !value.is_empty());
        let has_files = self.tls_cert_file.is_some() || self.tls_key_file.is_some();
        match (cert_pem, key_pem) {
            (Some(_), Some(_)) if has_files => {
                anyhow::bail!(
                    "set either TLS_CERT_PEM/TLS_KEY_PEM or TLS_CERT_FILE/TLS_KEY_FILE, not both"
                )
            }
            (Some(cert), Some(key)) => {
                return Ok(Some((
                    decode_raw_or_base64(cert, "-----", "TLS_CERT_PEM")?,
                    decode_raw_or_base64(key, "-----", "TLS_KEY_PEM")?,
                )));
            }
            (Some(_), None) | (None, Some(_)) => {
                anyhow::bail!("TLS_CERT_PEM and TLS_KEY_PEM must both be set")
            }
            (None, None) => {}
        }
        match (&self.tls_cert_file, &self.tls_key_file) {
            (Some(certificate), Some(key)) => {
                let chain = std::fs::read_to_string(certificate)
                    .with_context(|| format!("reading {}", certificate.display()))?;
                let key = std::fs::read_to_string(key)
                    .with_context(|| format!("reading {}", key.display()))?;
                Ok(Some((chain, key)))
            }
            (Some(_), None) | (None, Some(_)) => {
                anyhow::bail!("TLS_CERT_FILE and TLS_KEY_FILE must both be set")
            }
            (None, None) => Ok(None),
        }
    }

    pub fn mesh(&self) -> crate::mesh::MeshConfig {
        let ms = |value: u64| std::time::Duration::from_millis(value.max(1));
        let dns = match self.mesh_dns.as_deref() {
            Some("" | "off") => None,
            Some(name) => Some(name.to_owned()),
            None => self
                .fly_app_name
                .as_deref()
                .filter(|app| !app.is_empty())
                .map(|app| format!("{app}.internal")),
        };
        // Fly names every machine `<id>.vm.<app>.internal`; only with the default peer name.
        let machine_dns = match (self.mesh_dns.as_deref(), self.fly_app_name.as_deref()) {
            (None, Some(app)) if !app.is_empty() => Some(format!("{{}}.vm.{app}.internal")),
            _ => None,
        };
        crate::mesh::MeshConfig {
            dns,
            ports: self.mesh_ports.clone(),
            peers: self
                .mesh_peers
                .iter()
                .filter(|peer| !peer.is_empty())
                .cloned()
                .collect(),
            discovery: ms(self.mesh_discovery_ms),
            ping: ms(self.mesh_ping_ms),
            dead: ms(self.mesh_dead_ms),
            machine_dns,
            verify_address: self.mesh_verify_address,
            ..crate::mesh::MeshConfig::default()
        }
    }

    pub fn bridge_limits(&self) -> crate::service::BridgeLimits {
        crate::service::BridgeLimits {
            conns_per_bridge: self.max_conns_per_bridge.max(1),
            conns_per_tunnel: self.max_conns_per_tunnel.max(1),
            buffered_bytes: self.buffered_bytes_limit.max(1024 * 1024),
        }
    }

    pub fn timeouts(&self) -> crate::net::Timeouts {
        crate::net::Timeouts {
            idle: std::time::Duration::from_millis(self.connection_idle_timeout_ms.max(1)),
            half_close: std::time::Duration::from_millis(self.half_close_timeout_ms.max(1)),
        }
    }
}
