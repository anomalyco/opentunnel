#!/usr/bin/env bash
# Deploy opentunnel-server to an Inferno stage: builds the release binary (with dist/website embedded, glibc <= 2.41)
# and registers it in the stage's Inferno bucket via Thermite. Fly deploys remain separate (.github/workflows/deploy.yml).
#   ./deploy.sh dev
#   ./deploy.sh production
# Runs strictly under the per-app least-privilege IAM role (inferno-<stage>-deploy-opentunnel):
#   - CI: GitHub OIDC (aws-actions/configure-aws-credentials sets AWS_SESSION_TOKEN).
#   - Local: assumes the role via AWS_PROFILE=anomaly-<stage> and unsets AWS_PROFILE.
set -euo pipefail

STAGE="${1:?usage: ./deploy.sh <dev|production> [thermite apply args...]}"
shift
DIR="$(cd "$(dirname "$0")" && pwd)"

case "$STAGE" in
  dev)
    PROFILE="anomaly-dev"
    ROLE_ARN="arn:aws:iam::438095551154:role/inferno-dev-deploy-opentunnel"
    export THERMITE_BACKEND="s3://anomaly-thermite-dev/opentunnel?region=us-east-1&kms=alias/thermite/inferno"
    ;;
  production)
    PROFILE="anomaly-production"
    ROLE_ARN="arn:aws:iam::161170470658:role/inferno-production-deploy-opentunnel"
    export THERMITE_BACKEND="s3://anomaly-thermite-production/opentunnel?region=us-east-1&kms=alias/thermite/inferno"
    ;;
  *)
    echo "unknown stage: $STAGE (expected dev or production)" >&2
    exit 2
    ;;
esac

if [[ ! -f "$DIR/thermite.lock" ]]; then
  echo "error: $DIR/thermite.lock is missing; run 'thermite lock' once anomalyco/inferno SNI passthrough lands" >&2
  exit 1
fi

if [[ -z "${AWS_SESSION_TOKEN:-}" ]]; then
  read -r AWS_ACCESS_KEY_ID AWS_SECRET_ACCESS_KEY AWS_SESSION_TOKEN < <(
    AWS_PROFILE="$PROFILE" aws sts assume-role \
      --role-arn "$ROLE_ARN" \
      --role-session-name local-deploy \
      --query 'Credentials.[AccessKeyId,SecretAccessKey,SessionToken]' \
      --output text
  )
  export AWS_ACCESS_KEY_ID AWS_SECRET_ACCESS_KEY AWS_SESSION_TOKEN
  export AWS_REGION=us-east-1
  unset AWS_PROFILE
fi

# Build before invoking Thermite: thermite 0.0.7 caps plugin process.exec calls at a 30s sliceMs budget,
# which a cold Rust release build exceeds. build.Build still verifies glibc/CA roots and hashes the output.
bash "$DIR/scripts/build-inferno.sh" "$DIR/out/opentunnel-server"
export INFERNO_PREBUILT=1

exec thermite apply --stage "$STAGE" --dir "$DIR" --yes "$@"
