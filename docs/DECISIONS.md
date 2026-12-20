# Decisions
Format: date · problem · choice · why

- 2026-12-20 · Project name · "Nexora Bridge", crates prefixed `nb-`, daemon `nexora-bridge-daemon` · ARCHITECTURE.md originally said "Setu"; renamed.
- 2026-12-20 · Repo language · English only (docs, code, commits); chat with Fahim stays Bangla · Fahim's request.
- 2026-12-20 · Plain UDP can lose or reorder a button-up, leaving a button stuck · Control messages carry a sequence number, are sent twice and filtered; every packet has magic + protocol version + session id · Small stopgap until QUIC streams in v0.3.
- 2026-12-20 · v0.1 UDP has no authentication, so anyone on the LAN could inject clicks · `--listen` accepts one address only: this computer, or the one given with `--allow <ip>` · Safe by default. An IP can still be spoofed, so use trusted networks only until v0.3.
- 2026-12-20 · A grabbed mouse with a dead peer would lock the user out · Heartbeat (500 ms, 2 s timeout) already in v0.1; control only goes to a peer that answers and returns when it stops · Planned for v0.4, but v0.1 is not safe to use without it.
- 2026-12-20 · `Enter` needs the remote screen size, but `Hello` (display list) does not exist yet · `Enter.x/y` are normalized to 0..=65535 and mapped by the receiver onto its rightmost display · Neither side needs the other's layout.
- 2026-12-20 · ARCHITECTURE.md puts router/net on tokio and inject on its own thread · v0.1 uses plain threads and injects on the receiving thread · Blocking UDP needs no runtime and this saves a thread switch per event. Revisit with QUIC in v0.3.
- 2026-12-20 · First motion after a pause would wait for the coalescing timer · It is sent at once; later motion is added up for 2 ms · No added latency when movement starts.
