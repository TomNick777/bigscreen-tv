# Streaming component boundary

BigScreen presents one device experience, but it does not currently vendor, link, or redistribute the media implementations.

| Role | Upstream used by the current integration | Current packaging state |
| --- | --- | --- |
| Receive and render a stream | [moonlight-stream/moonlight-qt](https://github.com/moonlight-stream/moonlight-qt) | Detected as a separately installed executable; no version is pinned or copied into this repository. |
| Host and encode a stream | [ClassicOldSong/Apollo](https://github.com/ClassicOldSong/Apollo), with compatible Sunshine installations supported | Detected as a separately installed executable; no version is pinned or copied into this repository. |

Both named upstream repositories currently identify their projects as GPL-3.0. That observation is not a redistribution approval or a complete license analysis. Before a single installer embeds, links, downloads, or republishes either component, the release owner must record and review:

- the exact source commit and binary version;
- the complete license and notices for that version and its bundled dependencies;
- corresponding-source and installation-information obligations;
- whether process separation, modification, linking, or installer aggregation changes the obligations;
- the trusted build/signing provenance and immutable artifact digest;
- how users receive notices, source, updates, and the ability to replace the component.

Until that review is completed, BigScreen must fail closed when a component is missing and direct the user to the upstream-supported manual installation path. It must not silently fetch or elevate an unpinned binary.

## Security boundary

- LAN discovery only publishes a candidate identifier, display name, BigScreen version, and whether the user enabled incoming streaming.
- Discovery does not authenticate a device. A name, IP address, MAC address, or shared network never grants access.
- Incoming permission and outgoing permission are directional. Enabling this device as a host does not authorize it to connect to another host, and an existing Moonlight pairing does not enable incoming access here.
- BigScreen currently reuses Moonlight's supported certificate-pinned pairing for compatibility. The unified-device flow remains unavailable until it can bind an explicit BigScreen authorization to that cryptographic identity without exporting long-term secrets or sending PINs over plaintext.
- Process launch and window creation are observable states, not proof that a video frame was presented.
