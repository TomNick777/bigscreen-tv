# Streaming component boundary

BigScreen presents one unified device experience and bundles pinned, SHA-256-verified upstream streaming components as separate executables/installers (no static linking):

| Role | Upstream component & pinned version | Packaging & provenance |
| --- | --- | --- |
| Receive and render a stream | [moonlight-stream/moonlight-qt](https://github.com/moonlight-stream/moonlight-qt/releases/tag/v6.2.0) `v6.2.0` (`MoonlightPortable-x64-6.2.0.zip`) | Bundled as separate portable runtime in `resources/streaming/moonlight/`. SHA-256: `6F91D268B41ED5CA8066D9D7578DC403B8DB190991FF48F00B1700465F8F7EBF`. License: GPL-3.0. |
| Host, encode & virtual display (SudoVDA) | [ClassicOldSong/Apollo](https://github.com/ClassicOldSong/Apollo/releases/tag/v0.4.6) `v0.4.6` (`Apollo-0.4.6.exe`) | Bundled as separate official installer in `resources/streaming/installers/`. SHA-256: `42B2AEFAACB3474511517A56B96EE9F0517F30AC38B5DD2FDA9FD5B478F5021A`. License: GPL-3.0. |
| Virtual gamepad driver | [nefarius/ViGEmBus](https://github.com/nefarius/ViGEmBus/releases/tag/v1.22.0) `v1.22.0` (`ViGEmBus_1.22.0_x64_x86_arm64.exe`) | Bundled as separate official installer in `resources/streaming/installers/`. SHA-256: `89220A7865076B342892F98865F3499FB7C4CFD673159E89D352C360FD014C6A`. License: BSD-3-Clause. |

All bundled assets are verified against their pinned SHA-256 digests in `scripts/prepare-streaming.ps1` and documented in `src-tauri/resources/Third-party notices.txt`. Users can replace any component path in Settings → 集成工具.

## Security boundary

- LAN discovery (`_bigscreen._tcp.local.`) only publishes candidate identifier, display name, BigScreen version, and whether incoming streaming is enabled.
- Optional Tailscale discovery checks the fixed BigScreen control port on Windows devices in the local Tailscale peer list. The server accepts these requests on its own Tailscale IPv4 address. The discovery response omits the host's LAN address and MAC. Tailscale routes the media over a direct connection or a relay. [Tailscale connection types](https://tailscale.com/docs/reference/connection-types)
- Discovery never grants access. Establishing mutual trust requires an explicit invite and user confirmation on the receiving device over HTTPS + mTLS, pinning each device's ECDSA P-256 certificate SHA-256 fingerprint (TOFU).
- All trusted peer control, shared media/TMDB/watch-progress sync, and one-time Moonlight pairing PIN submission run exclusively over mTLS with pinned certificate fingerprints and per-peer bearer tokens.
- Pairing, app listing, and streaming for each BigScreen device use its own Moonlight profile. BigScreen keeps these pairings separate when a different host later takes the same IP address. [Moonlight portable settings](https://github.com/moonlight-stream/moonlight-qt/blob/v6.2.0/app/main.cpp#L398-L404)
- Process launch and window creation (`window_ready`) are reported as distinct observable states rather than first-frame proof.
