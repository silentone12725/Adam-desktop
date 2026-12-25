#!/bin/sh
# Starts Adam with what this system lacks. The system's own libraries and certificates are used where it has them (its
# sound and graphics plug-ins go with those); the copies shipped beside this script fill the gaps.
self=$(readlink -f "$0")
here=${self%/*}

known=$( (ldconfig -p || /sbin/ldconfig -p || /usr/sbin/ldconfig -p) 2>/dev/null)
extra=
for d in "$here"/lib/*; do
    [ -d "$d" ] || continue
    case "$known" in
        *"${d##*/} (libc6,x86-64"*) ;;
        *) extra="$extra${extra:+:}$d" ;;
    esac
done
[ -z "$extra" ] || export LD_LIBRARY_PATH="$extra${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"

if [ -z "${CURL_CA_BUNDLE:-}" ]; then
    for ca in /etc/ssl/certs/ca-certificates.crt /etc/pki/tls/certs/ca-bundle.crt /etc/ssl/ca-bundle.pem \
        /etc/ssl/cert.pem "$here/cacert.pem"; do
        [ -f "$ca" ] || continue
        export CURL_CA_BUNDLE="$ca" SSL_CERT_FILE="${SSL_CERT_FILE:-$ca}"
        break
    done
fi

# What launch-at-login and link registration must start: this script, not the program behind it.
export ADAM_LAUNCHER="$self"
exec "$here/adam.bin" "$@"
