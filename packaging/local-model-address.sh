# Sourced by install.sh: the address of a model on this machine, as it's
# written down (#1422).
#
# The agent and the broker's egress take one only as http://localhost:<port>
# (crates/hatchling-model/src/endpoint.rs, whose tests run this and hold the
# two together). So nothing else is taken here, and 127.0.0.1, which is the
# same server, is written down as localhost.

# Checks ENDPOINT, and sets it and HOSTPORT to the address written down, and
# RENAMED to what to say of it, where it's written down by another name.
local_model_address() {
  RENAMED=
  case "$ENDPOINT" in
    http://localhost:*|http://127.0.0.1:*) ;;
    *) fail "--model-endpoint must be http://localhost:<port>/...: for a hosted model, --hosted openrouter, openai or anthropic (docs/hosted-models.md)" ;;
  esac
  case "$ENDPOINT" in
    *[!A-Za-z0-9._~:/%-]*) fail "--model-endpoint has a character an address doesn't: $ENDPOINT" ;;
  esac
  HOSTPORT=${ENDPOINT#http://}
  HOSTPORT=${HOSTPORT%%/*}
  # The port as a number is written: up to five digits, and no 0 first.
  case "${HOSTPORT#*:}" in
    ''|0*|*[!0-9]*|??????*) fail "--model-endpoint has no port: $ENDPOINT" ;;
  esac
  [ "${HOSTPORT#*:}" -le 65535 ] || fail "--model-endpoint has no port: $ENDPOINT"
  case "$HOSTPORT" in
    127.0.0.1:*)
      RENAMED="$ENDPOINT is taken as http://localhost${ENDPOINT#http://127.0.0.1}: the same server, by the name Hatchling uses for this machine"
      ENDPOINT=http://localhost${ENDPOINT#http://127.0.0.1}
      HOSTPORT=localhost:${HOSTPORT#*:}
      ;;
  esac
}
