#!/bin/sh
# User-invoked registration only; never called by build or app startup.
set -eu
case "${1-}" in
  chrome) directory="$HOME/Library/Application Support/Google/Chrome/NativeMessagingHosts" ;;
  chromium) directory="$HOME/Library/Application Support/Chromium/NativeMessagingHosts" ;;
  edge) directory="$HOME/Library/Application Support/Microsoft Edge/NativeMessagingHosts" ;;
  *) echo 'Usage: scripts/browser-host.sh chrome|chromium|edge EXTENSION_ID' >&2; exit 2 ;;
esac
id="${2-}"
case "$id" in *[!a-p]*|'') echo 'Invalid extension ID' >&2; exit 2;; esac
[ "${#id}" -eq 32 ] || { echo 'Invalid extension ID' >&2; exit 2; }
app="/Applications/BAM.app/Contents/MacOS/bam"
[ -x "$app" ] || { echo 'Install BAM in Applications first' >&2; exit 1; }
support="$HOME/Library/Application Support/BAM/browser"
umask 077
mkdir -p "$directory" "$support"
[ ! -L "$support" ] && [ ! -L "$directory" ] || { echo 'Unexpected symlink' >&2; exit 1; }
manifest="$directory/io.github.mohammadhprp.bam.json"
host="$support/native-host"
[ ! -e "$manifest" ] && [ ! -L "$manifest" ] || { echo 'Already registered; remove the old manifest manually first' >&2; exit 1; }
if [ ! -e "$host" ] && [ ! -L "$host" ]; then
  ( set -C; printf '%s\n' '#!/bin/sh' 'exec /Applications/BAM.app/Contents/MacOS/bam --native-host' > "$host" )
  chmod 700 "$host"
fi
# Only a fixed template and validated ID are interpolated. JSON escaping for
# HOME is delegated to system Python, available via Xcode command-line tools.
python3 - "$manifest" "$host" "$id" <<'PY'
import json, os, sys
manifest, host, ext = sys.argv[1:]
if os.path.islink(host) or not os.path.isfile(host):
    sys.exit("Unexpected native host")
with open(host, "r") as f:
    if f.read() != "#!/bin/sh\nexec /Applications/BAM.app/Contents/MacOS/bam --native-host\n":
        sys.exit("Native host differs; verify manually")
with open(manifest, "x") as f:
    json.dump({"name":"io.github.mohammadhprp.bam","description":"BAM link review","path":host,"type":"stdio","allowed_origins":[f"chrome-extension://{ext}/"]}, f, indent=2)
    f.write("\n")
PY
echo 'Registered the native host. Enable local control in BAM Settings for this session.'
