#!/bin/sh
# quasar-sink's macOS program signed with the project's own certificate (a hook of the
# macOS build in sink/.goreleaser.yaml): macOS knows a program by its signature — the
# designated requirement "identifier io.github.extoor.quasar-sink and certificate root =
# H<the certificate's hash>" is the same in every version signed by that certificate, so
# a permission given once (the Local Network one) stays across upgrades; the linker's own
# (ad hoc) signature is a new program in every build. The certificate is self-made, not
# Apple's: the quarantine still comes off in the cask's hook.
#   sh sink/deploy/macos-sign.sh <program>
# QS_SIGN_PEM: a PEM file with the key and the certificate (the release writes it from the
# secret MACOS_SIGN_PEM); without it the program is left as the linker signed it, unless
# QS_SIGN_REQUIRED=1 (the release: a release unsigned would be a new program again).
set -eu
bin=$1
if [ -z "${QS_SIGN_PEM:-}" ]; then
    if [ "${QS_SIGN_REQUIRED:-}" = 1 ]; then
        echo "macos-sign: no certificate (QS_SIGN_PEM), $bin not signed" >&2
        exit 1
    fi
    echo "macos-sign: no certificate (QS_SIGN_PEM): $bin as the linker signed it" >&2
    exit 0
fi
rcodesign sign --pem-file "$QS_SIGN_PEM" --binary-identifier io.github.extoor.quasar-sink "$bin"
rcodesign verify "$bin"
