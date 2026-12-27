# Browser link review and local control

BAM does not watch the clipboard or browse your history. The optional Chromium extension offers one right-click action on an HTTP(S) link: **Review download in BAM**. BAM always opens review; it never automatically starts the URL from a browser request.

Setup is explicit:

1. Install BAM. Open the browser extensions page, enable developer mode, and Load unpacked the `browser/chromium` directory.
2. Copy its 32-character extension identifier. From the repository run `scripts/browser-host.sh chrome EXTENSION_ID` (or `chromium` or `edge`).
3. In BAM Settings enable Local control explicitly for the current session. It stops on exit and is never enabled at startup. Right-click a link to review it. The extension toolbar badge indicates success or an unavailable session.

No host permissions, active-tab access, cookies, browsing history, broad request interception or background network access. The native bridge invokes the installed BAM binary; the extension does not handle the session token.

## Local companion CLI

While Local control is enabled:
```sh
/Applications/BAM.app/Contents/MacOS/bam --control status
/Applications/BAM.app/Contents/MacOS/bam --control pause-all
/Applications/BAM.app/Contents/MacOS/bam --control resume-all
printf '%s\n' 'https://example.test/file' | /Applications/BAM.app/Contents/MacOS/bam --control review
```

The CLI is intended for explicit same-account automation, not network exposure. Status returns aggregate counts only, without identifiers, paths, URLs or credentials. The review input is read from stdin; avoid putting real signed URLs into shell history. Pause and resume respect normal queue controls. Authentication uses a new owner-only session token per opt-in and an owner-only Unix-domain socket. No TCP port, LAN access or remote server. The token and socket are removed on normal exit. If BAM crashes, close all BAM instances before manually removing only `session.token` and `session.sock` from `~/Library/Application Support/BAM/control`; stale sessions are never silently replaced.

To uninstall browser integration, remove the extension through its browser extensions page and the named manifest `io.github.mohammadhprp.bam.json` from that browser's NativeMessagingHosts directory. The native bridge wrapper may then be removed from `~/Library/Application Support/BAM/browser/native-host`. Disabling Local control in BAM immediately stops accepting new commands.

Chrome/Chromium/Edge manifests use native messaging. Browser-specific installation is manual and must be checked by the user, not performed by the app.
