#!/bin/bash
# Sign only the staged Mac bundle. The host and screen peer requirements depend on these identifiers.
set -euo pipefail
cd "$(dirname "$0")/.."
case "${1:-main}" in
  # The production vault was created by a host with this exact designated requirement.
  main) app=dist/mac-arm64/Nimbus.app; id=app.nimbus.mac; host=codync-host ;;
  dev) app="dist/mac-arm64/Nimbus Dev.app"; id=app.nimbus.mac.dev; host="$id.host" ;;
  *) exit 64 ;;
esac

sign() {
  /usr/bin/codesign --force --options runtime --timestamp --sign "${NIMBUS_SIGN_IDENTITY:-Developer ID Application:}" "$@"
}

contents="$app/Contents"
frameworks="$contents/Frameworks"
while IFS= read -r -d '' file; do
  sign "$file"
done < <(find "$frameworks" -type f \( -name '*.dylib' -o -name chrome_crashpad_handler -o -name ShipIt \) -print0)
for framework in "$frameworks"/*.framework; do sign "$framework"; done
for helper in "$frameworks"/*.app; do sign --entitlements resources/entitlements.mac.plist "$helper"; done
sign -i "$host" "$contents/Resources/codync-host"
sign -i "$id.speech" "$contents/Resources/codync-speech"
sign -i "$id.capture" "$contents/Helpers/nimbus-screen"
for driver in agent-desktop agent-desktop-macos-helper; do
  sign -i "$id.$driver" "$contents/Helpers/$driver"
done
sign --entitlements resources/entitlements.mac.plist "$app"
