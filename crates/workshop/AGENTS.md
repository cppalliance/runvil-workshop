# workshop

Runs the desktop shell binary, booting the Workshop server in-process on an ephemeral loopback port and pointing a native webview window at that exact bound origin. Server internals stay behind the public server facade crate, and shared Runvil credentials remain untouched on uninstall. Unsafe code stays confined to the Windows native webview COM bridge for dropped file paths and media permissions. Every first-party Plugin links statically into the binary.
