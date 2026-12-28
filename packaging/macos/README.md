# macOS packaging

`build-app.sh` builds `Nexora Bridge.app` and a `.dmg` with the daemon inside the bundle:

```
packaging/macos/build-app.sh                                  # this Mac's architecture
TARGET=x86_64-apple-darwin packaging/macos/build-app.sh       # Intel (rustup target add first)
```

Output in `crates/nb-ui/src-tauri/target/<target>/release/bundle/`:

- `macos/Nexora Bridge.app` — `Contents/MacOS/nexora-bridge` is the window, `Contents/MacOS/nexora-bridge-daemon` the daemon
- `dmg/Nexora Bridge_<version>_<arch>.dmg`

## What the app does on first start

1. It writes `~/Library/LaunchAgents/com.nexora.bridge.daemon.plist` for the daemon of the bundle it runs from and loads it with `launchctl bootstrap`. launchd starts the daemon now and at every login.
2. `KeepAlive` has `SuccessfulExit = false`: a crash or a failed start is restarted (at most every 10 s), a stop from the window (exit code 0) is not. Start and Restart in the window use `launchctl kickstart`.
3. Without Accessibility the daemon asks macOS once (macOS shows its own dialog and lists `nexora-bridge-daemon` in Privacy & Security > Accessibility) and then waits; the window shows what to do. It goes on by itself within 2 s of the switch being turned on.
4. On its first use of the network macOS asks whether the daemon may use the local network (Privacy & Security > Local Network). Until it is allowed, every packet to the other computer fails with "No route to host" and mDNS finds nobody, while `ping` from Terminal works. The permission applies to a daemon started after it was given: press Restart.

Moving the app rewrites the agent with the new path on the next start of the window. A build outside a bundle (`npm run tauri dev`) starts the daemon as a child and installs no agent.

## Removing it

```
launchctl bootout gui/$(id -u)/com.nexora.bridge.daemon
rm ~/Library/LaunchAgents/com.nexora.bridge.daemon.plist
rm -r "/Applications/Nexora Bridge.app"
rm -r ~/Library/Application\ Support/NexoraBridge     # settings, pairing and logs
```

The device key stays in the login Keychain (service `NexoraBridge`); delete it in Keychain Access to start over with a new identity.

## Signing (TODO)

The builds are signed ad hoc (`signingIdentity: "-"` in `tauri.macos.conf.json`). That has two costs:

- Gatekeeper blocks a downloaded copy: open it once with right-click > Open, or remove the quarantine flag with `xattr -dr com.apple.quarantine "/Applications/Nexora Bridge.app"`.
- macOS ties the Accessibility permission and the Keychain access to the code signature, and an ad-hoc signature changes with every build, so after an update the permission has to be granted again (remove the old entry first).
- macOS keeps the Local Network permission per signing identifier. Unsigned, a binary's identifier is `<name>-<UUID of the binary>`, a new one with every change of the daemon, and macOS did not ask again for the new one. `build-app.sh` therefore links `daemon-Info.plist` into the daemon, which fixes the identifier at `dev.nexora.bridge.daemon`, and checks that the bundle keeps it. Tested on macOS 26 with a small UDP probe run as a launchd job: a rebuilt binary with the same identifier at the same path keeps the permission. A binary with a new identifier at a path that already has an entry is refused with "No route to host" for good, and macOS does not ask. The entry cannot be removed in System Settings. A Mac that ran a build from before this change therefore needs the app at a new path once, for example `~/Applications`; the window rewrites the agent for the new path when it starts.

For a real release: a Developer ID Application certificate, `signingIdentity` set to it (or `APPLE_SIGNING_IDENTITY` in CI), hardened runtime, and notarization with `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID`. Certificates and passwords never go into the repository.
