#!/usr/bin/env bash
#
# Print plugin.toml checksum tables for releases of a HashiCorp product, taken from
# the product's SHA256SUMS file after checking HashiCorp's PGP signature on it.
#
# Usage: qlty-plugins/plugins/scripts/hashicorp-sha256.sh <product> <version>...
# Example: qlty-plugins/plugins/scripts/hashicorp-sha256.sh terraform 1.16.0 >> qlty-plugins/plugins/linters/terraform/plugin.toml
#
# Requires curl, gpg and awk.

set -euo pipefail

# HashiCorp's release signing key, as published at https://www.hashicorp.com/trust/security
readonly HASHICORP_KEY_FINGERPRINT="C874011F0AB405110D02105534365D9472D7468F"
readonly HASHICORP_KEY_URL="https://www.hashicorp.com/.well-known/pgp-key.txt"

# HashiCorp's platform names, and the os_cpu names plugin.toml uses for them
readonly PLATFORMS=(
	"linux_amd64:linux_x86_64"
	"linux_arm64:linux_aarch64"
	"darwin_amd64:macos_x86_64"
	"darwin_arm64:macos_aarch64"
	"windows_amd64:windows_x86_64"
)

if [[ $# -lt 2 ]]; then
	echo "Usage: $0 <product> <version>..." >&2
	exit 1
fi

product="$1"
shift

workdir="$(mktemp -d)"
trap 'rm -rf "${workdir}"' EXIT

export GNUPGHOME="${workdir}/gnupg"
mkdir -m 700 "${GNUPGHOME}"

fetch() {
	curl --proto '=https' --tlsv1.2 --fail --silent --show-error --location --max-time 60 --output "$2" "$1"
}

fetch "${HASHICORP_KEY_URL}" "${workdir}/hashicorp.asc"

if ! gpg --batch --quiet --import "${workdir}/hashicorp.asc" 2>"${workdir}/gpg.log"; then
	echo "Could not import HashiCorp's key from ${HASHICORP_KEY_URL}:" >&2
	cat "${workdir}/gpg.log" >&2
	exit 1
fi

# Tables are printed only once every version has checked out, so a failure appends nothing.
tables="${workdir}/tables.toml"
: >"${tables}"

for version in "$@"; do
	base="https://releases.hashicorp.com/${product}/${version}/${product}_${version}_SHA256SUMS"
	sums="${workdir}/${product}_${version}_SHA256SUMS"
	signature="${sums}.sig"

	fetch "${base}" "${sums}"
	fetch "${base}.72D7468F.sig" "${signature}"

	if ! status="$(gpg --batch --status-fd 1 --verify "${signature}" "${sums}" 2>"${workdir}/gpg.log")"; then
		echo "${product} ${version}: gpg could not verify SHA256SUMS:" >&2
		cat "${workdir}/gpg.log" >&2
		exit 1
	fi

	# gpg reports GOODSIG only when the signing key is neither revoked nor expired; for
	# those it reports REVKEYSIG or EXPKEYSIG instead, alongside VALIDSIG, and exits 0.
	good="$(awk '$2 == "GOODSIG" { print $3 }' <<<"${status}")"
	signer="$(awk '$2 == "VALIDSIG" { print $NF }' <<<"${status}")"

	if [[ -z ${good} || ${signer} != "${HASHICORP_KEY_FINGERPRINT}" ]]; then
		echo "${product} ${version}: SHA256SUMS is not signed by HashiCorp's key ${HASHICORP_KEY_FINGERPRINT}, or the key is revoked or expired:" >&2
		echo "${status}" >&2
		exit 1
	fi

	{
		echo
		echo "[plugins.downloads.${product}.sha256.\"${version}\"]"

		for platform in "${PLATFORMS[@]}"; do
			hashicorp_platform="${platform%%:*}"
			qlty_platform="${platform##*:}"
			file="${product}_${version}_${hashicorp_platform}.zip"
			sha256="$(awk -v file="${file}" '$2 == file { print $1 }' "${sums}")"

			if [[ -z ${sha256} ]]; then
				echo "${product} ${version}: no ${file} in SHA256SUMS, skipping ${qlty_platform}" >&2
				continue
			fi

			echo "${qlty_platform} = \"${sha256}\""
		done
	} >>"${tables}"
done

cat "${tables}"
