#!/bin/sh
# Creates, installs, and uploads a persistent self-signed macOS Code Signing
# certificate ("Other Place Signing") so every build—both GitHub Actions
# releases and local builds across your Macs—shares the same signature and
# Designated Requirement.
#
# Usage:
#   scripts/macos-cert.sh create [path/to/other-place-signing.p12]
#   scripts/macos-cert.sh install <path/to/other-place-signing.p12>
#   scripts/macos-cert.sh github  <path/to/other-place-signing.p12>
set -eu

CERT_CN="Other Place Signing"
OPENSSL=/usr/bin/openssl
[ -x "$OPENSSL" ] || OPENSSL=openssl

usage() {
    cat <<'EOF'
Usage:
  scripts/macos-cert.sh create [out.p12]   Create a 20-year self-signed code signing cert
  scripts/macos-cert.sh install <cert.p12> Import the cert into this Mac's login keychain
  scripts/macos-cert.sh github <cert.p12>  Upload MACOS_CERT_P12 and MACOS_CERT_PASSWORD to GitHub

Keep the generated .p12 file backed up (e.g. in your password manager) and
never commit it to git. Using the same .p12 in GitHub Actions and on any Mac
where you build locally keeps the app's signature identical across updates.
EOF
}

prompt_password() {
    label="$1"
    if [ -n "${CERT_PASSWORD:-}" ]; then
        printf '%s' "$CERT_PASSWORD"
        return 0
    fi
    printf '%s: ' "$label" >&2
    stty -echo 2>/dev/null || true
    IFS= read -r pw
    stty echo 2>/dev/null || true
    printf '\n' >&2
    if [ -z "$pw" ]; then
        echo "Password cannot be empty." >&2
        exit 1
    fi
    printf '%s' "$pw"
}

cmd="${1:-}"
case "$cmd" in
    create)
        out="${2:-$HOME/other-place-signing.p12}"
        if [ -e "$out" ]; then
            echo "Refusing to overwrite existing file: $out" >&2
            exit 1
        fi
        pw=$(prompt_password "Choose a password to protect $out")
        if [ -z "${CERT_PASSWORD:-}" ]; then
            pw2=$(prompt_password "Confirm password")
            if [ "$pw" != "$pw2" ]; then
                echo "Passwords do not match." >&2
                exit 1
            fi
        fi

        tmp=$(mktemp -d)
        trap 'rm -rf "$tmp"' EXIT

        "$OPENSSL" req -x509 -newkey rsa:2048 -nodes \
            -keyout "$tmp/key.pem" -out "$tmp/cert.pem" \
            -days 7300 -subj "/CN=$CERT_CN" \
            -addext "basicConstraints=critical,CA:FALSE" \
            -addext "keyUsage=critical,digitalSignature" \
            -addext "extendedKeyUsage=codeSigning" 2>/dev/null

        umask 077
        # Export PKCS#12 using macOS-compatible ciphers.
        if "$OPENSSL" version | grep -q "^OpenSSL 3\|^OpenSSL 4"; then
            "$OPENSSL" pkcs12 -export -legacy \
                -inkey "$tmp/key.pem" -in "$tmp/cert.pem" \
                -out "$out" -passout "pass:$pw"
        else
            "$OPENSSL" pkcs12 -export \
                -inkey "$tmp/key.pem" -in "$tmp/cert.pem" \
                -out "$out" -passout "pass:$pw"
        fi
        chmod 600 "$out"

        sha1=$("$OPENSSL" x509 -in "$tmp/cert.pem" -noout -fingerprint -sha1 | sed 's/.*=//; s/://g')
        echo "Created $out"
        echo "Certificate CN:   $CERT_CN"
        echo "SHA-1 thumbprint: $sha1"
        echo ""
        echo "Next steps:"
        echo "  1. Upload to GitHub Actions:  scripts/macos-cert.sh github \"$out\""
        echo "  2. (Optional, for local builds on this Mac): scripts/macos-cert.sh install \"$out\""
        echo "  3. Save \"$out\" + its password in your password manager (never commit it)."
        ;;

    install)
        p12="${2:-}"
        [ -n "$p12" ] && [ -f "$p12" ] || {
            echo "Usage: scripts/macos-cert.sh install <cert.p12>" >&2
            exit 2
        }
        [ "$(uname -s)" = Darwin ] || {
            echo "install only runs on macOS." >&2
            exit 1
        }
        pw=$(prompt_password "Password for $p12")
        keychain="$HOME/Library/Keychains/login.keychain-db"
        security import "$p12" -k "$keychain" -P "$pw" -T /usr/bin/codesign
        echo "Imported into $keychain."
        echo "Local runs of scripts/bundle-macos.sh will now auto-detect \"$CERT_CN\"."
        ;;

    github)
        p12="${2:-}"
        [ -n "$p12" ] && [ -f "$p12" ] || {
            echo "Usage: scripts/macos-cert.sh github <cert.p12>" >&2
            exit 2
        }
        pw=$(prompt_password "Password for $p12")
        if command -v gh >/dev/null 2>&1; then
            base64 < "$p12" | tr -d '\n' | gh secret set MACOS_CERT_P12
            printf '%s' "$pw" | gh secret set MACOS_CERT_PASSWORD
            echo "Uploaded MACOS_CERT_P12 and MACOS_CERT_PASSWORD to GitHub Actions secrets."
        else
            echo "gh CLI not found. Set these two GitHub Actions repository secrets manually:"
            echo "  MACOS_CERT_P12      = output of: base64 < \"$p12\" | tr -d '\\n'"
            echo "  MACOS_CERT_PASSWORD = the password you chose for $p12"
        fi
        ;;

    -h|--help|"")
        usage
        exit 0
        ;;

    *)
        echo "Unknown command: $cmd" >&2
        usage >&2
        exit 2
        ;;
esac
