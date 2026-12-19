#!/usr/bin/env bash
# Throwaway certificates for ci/tak/stand_in.py: a CA, a server certificate for "takserver" and
# a client certificate, all X.509 v3. CI only. Runs with OpenSSL or LibreSSL.
#
#   ci/tak/test_certs.sh <dir>
set -euo pipefail
mkdir -p "$1" && cd "$1"
openssl req -x509 -newkey rsa:2048 -nodes -keyout ca.key -out ca.pem -days 2 -subj /CN=pidgin-test-ca \
  -addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign,cRLSign \
  -addext subjectKeyIdentifier=hash 2>/dev/null
cert() {
  openssl req -newkey rsa:2048 -nodes -keyout "$1.key" -out "$1.csr" -subj "/CN=$1" 2>/dev/null
  # Key identifiers spelled out: LibreSSL (macOS) does not add them, and Python 3.13 requires them.
  printf '%s\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid,issuer\n' "$2" > "$1.ext"
  openssl x509 -req -in "$1.csr" -CA ca.pem -CAkey ca.key -CAcreateserial -out "$1.pem" -days 2 -extfile "$1.ext" 2>/dev/null
}
cert takserver "subjectAltName=DNS:takserver
extendedKeyUsage=serverAuth
keyUsage=critical,digitalSignature,keyEncipherment"
cert sender "extendedKeyUsage=clientAuth
keyUsage=critical,digitalSignature,keyEncipherment"
