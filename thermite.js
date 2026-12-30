// opentunnel-server deployed to Inferno (single binary with embedded dist/website).
//
//   ./deploy.sh dev
//   ./deploy.sh production
//
// Generate thermite.lock once the anomalyco/inferno SNI passthrough commit (tls: "passthrough", memory) lands:
//   GITHUB_TOKEN=... thermite lock
//
// Set each stage's runtime secrets once before applying:
//   thermite secret set <NAME> --stage <dev|production> < value
// Note: pass ACME_ACCOUNT_KEY_JWK, TLS_CERT_PEM, and TLS_KEY_PEM as single-line base64 (`base64 -w0`)
// under thermite 0.0.7, which only escapes sealed secrets once across nested JSON.stringify calls.
// opentunnel-server accepts both raw PEM/JSON and standard base64 for those three variables.

const build = thermite.plugin("thermite:build", {})
const inferno = thermite.plugin("github.com/anomalyco/inferno/thermite")

const binary = build.Build("opentunnel-server", {
  cwd: ".",
  command: ["bash", "scripts/build-inferno.sh", "./out/opentunnel-server"],
  // INFERNO_PREBUILT lets deploy.sh run the Rust build outside thermite 0.0.7's 30s driver sliceMs cap.
  inherit: ["HOME", "CARGO_HOME", "RUSTUP_HOME", "DOCKER_HOST", "INFERNO_BUILD_DOCKER", "INFERNO_PREBUILT"],
  inputs: [
    thermite.asset("./Cargo.toml"),
    thermite.asset("./Cargo.lock"),
    thermite.asset("./crates"),
    thermite.asset("./package.json"),
    thermite.asset("./bun.lock"),
    thermite.asset("./bunfig.toml"),
    thermite.asset("./tsconfig.base.json"),
    thermite.asset("./index.html"),
    thermite.asset("./vite.config.ts"),
    thermite.asset("./packages/website/package.json"),
    thermite.asset("./packages/website/tsconfig.json"),
    thermite.asset("./packages/website/src"),
    thermite.asset("./packages/website/public"),
    thermite.asset("./scripts/build-inferno.sh"),
    thermite.asset("./scripts/check-ca-roots.sh"),
  ],
  output: "./out/opentunnel-server",
  timeoutMs: 1200000,
})

const domain =
  thermite.stage === "production"
    ? "opentunnel.xyz"
    : "opentunnel.inferno.dev.anoma.ly"

const app = inferno.App("opentunnel", {
  artifact: { path: binary.path, hash: binary.hash },
  routes: [
    { host: domain, tls: "passthrough" },
    { host: `*.${domain}`, tls: "passthrough" },
  ],
  memory: "8G",
  env: {
    OPENTUNNEL_DOMAIN: domain,
    PROXY_PROTOCOL: "true",
    RUST_LOG: "info",
    LOG_FORMAT: "json",
    MESH_DNS: "global.opentunnel.app.internal",
    MESH_PORTS: "9000,9001",
    INTERNAL_LISTEN: "auto",
    METRICS_LISTEN: "127.0.0.1:9091",

    DATABASE_URL: thermite.secret("DATABASE_URL"),
    INTERNAL_TOKEN: thermite.secret("INTERNAL_TOKEN"),
    ADMIN_TOKEN: thermite.secret("ADMIN_TOKEN"),
    ACME_EAB_KID: thermite.secret("ACME_EAB_KID"),
    ACME_EAB_HMAC_KEY: thermite.secret("ACME_EAB_HMAC_KEY"),
    ACME_ACCOUNT_KEY_JWK: thermite.secret("ACME_ACCOUNT_KEY_JWK"),
    CLOUDFLARE_API_TOKEN: thermite.secret("CLOUDFLARE_API_TOKEN"),
    ANALYTICS_URL: thermite.secret("ANALYTICS_URL"),
    ANALYTICS_TOKEN: thermite.secret("ANALYTICS_TOKEN"),
    TLS_CERT_PEM: thermite.secret("TLS_CERT_PEM"),
    TLS_KEY_PEM: thermite.secret("TLS_KEY_PEM"),
  },
})

export const fleet = app.fleet
export const version = app.version
export const sha256 = app.sha256
