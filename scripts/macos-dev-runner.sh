#!/bin/sh
set -eu

identity=${APPLE_SIGNING_IDENTITY:-}
if [ -z "$identity" ]; then
  identities=$(/usr/bin/security find-identity -v -p codesigning)
  identity=$(printf '%s\n' "$identities" | awk '
    /"Apple Development: / { identity = $2; count++ }
    END { if (count == 1) print identity }
  ')
fi

case "$identity" in
  ""|-)
    printf '%s\n' 'Minicoder dev signing needs one Apple Development certificate in Keychain, or APPLE_SIGNING_IDENTITY set to its certificate name or hash.' >&2
    ;;
  *)
    /usr/bin/codesign --force --sign "$identity" \
      --identifier dev.minicoder.desktop --timestamp=none "$1"
    ;;
esac

exec "$@"
