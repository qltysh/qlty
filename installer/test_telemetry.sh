#!/bin/sh

# Runs only the telemetry part of install.sh, with a curl that saves the event instead
# of sending it.

set -eu

installer="$(dirname "$0")/install.sh"
work_dir=$(mktemp -d)
trap 'rm -rf "$work_dir"' EXIT

mkdir "$work_dir/bin"
cat >"$work_dir/bin/curl" <<'EOF'
#!/bin/sh
while [ $# -gt 0 ]; do
	[ "$1" = -d ] && printf '%s' "$2" >"$EVENT_FILE"
	shift
done
exit "${CURL_EXIT:-0}"
EOF
chmod +x "$work_dir/bin/curl"

{
	echo 'set -eu'
	echo 'target=test-target'
	sed -n '/^sends_usage_data() {/,/^if command -v qlty/p' "$installer" | sed '$d'
} >"$work_dir/telemetry.sh"

run() {
	rm -f "$work_dir/event.json"
	env -u QLTY_TELEMETRY -u QLTY_INSTALL_SOURCE "$@" \
		PATH="$work_dir/bin:$PATH" EVENT_FILE="$work_dir/event.json" \
		sh "$work_dir/telemetry.sh"
}

fail() {
	echo "FAILED: $1" >&2
	exit 1
}

expect() {
	jq -e "$1" "$work_dir/event.json" >/dev/null || fail "$2"
}

expect_nothing_sent() {
	[ ! -e "$work_dir/event.json" ] || fail "$1 sent an event"
}

run
expect '.event == "CLI Installed"' 'no event sent by default'
expect '.properties | has("Install Source") | not' 'sent a source that was not set'

run QLTY_INSTALL_SOURCE=docs
expect '.properties["Install Source"] == "docs"' 'did not send a known source'

run QLTY_INSTALL_SOURCE='private "name"'
expect '.properties["Install Source"] == "other"' 'did not send an unknown source as other'

run QLTY_TELEMETRY=off
expect_nothing_sent off

run QLTY_TELEMETRY=errors
expect_nothing_sent errors

run CURL_EXIT=7 || fail 'a failed request failed the install'

echo 'All telemetry checks passed'
