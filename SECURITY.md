# Security

Report vulnerabilities privately through GitHub's "Report a vulnerability" button on the Security tab. Please do not open a public issue.

Things worth knowing when you review Barwatch:

- The tray process listens on a Unix socket in the per-user temp directory with mode 0600 and accepts JSON commands from the UI process and the `barwatch` command line. Any process running as the same user can use it.
- DNS changes and cache flushes run through `osascript ... with administrator privileges` (macOS's own dialog). Service names and addresses are validated before they reach a shell string.
- Hiding menu bar icons uses a private macOS 27 API through the Objective-C runtime, guarded by selector checks.
- External connections are listed in the README's Privacy section.
