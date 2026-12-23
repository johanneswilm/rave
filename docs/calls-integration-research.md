# Voice+video calls in Rave: research and recommended route

Status: research report — nothing here is implemented yet.
Scope: fork `johanneswilm/rave`, Rave v0.25 `rave-aio` with `RAVE_CHAT=on` (internal Continuwuity homeserver, mautrix-whatsapp v26.12 + mautrix-signal v26.12), Synology DS1019+ (Celeron J3455, 4×1.5 GHz, 8 GB RAM, DSM 7.4.1, Docker 24.0.2/Compose 2.20, kernel 4.4.302), home internet line behind DSM nginx on 443.
Networks: WhatsApp, Signal, Google (Meet, i.e. what Gmail/Google Chat 1:1 "calls" open).

---

## 1. Executive summary

**Recommended route, phased per network:**

- **WhatsApp — Route A (sidecar), concretely via [waxum](https://github.com/imtaqin/waxum):** keep mautrix-whatsapp for messages; link a second, call-capable companion device ([whatsapp-rust](https://github.com/oxidezap/whatsapp-rust)-based waxum, MIT) used only for calls. Waxum already ships exactly the surface Rave needs — ring/accept/reject REST + an `incoming_call` webhook + a bidirectional media WebSocket carrying plain 16 kHz mono PCM — so the "sidecar" is mostly configuration plus a thin audio bridge and a small ringing UI. **Estimated to a working WhatsApp 1:1 call answerable in the Rave browser UI: ~2–3 person-weeks**, most of it in Rave's own frontend/backend, not in the WhatsApp stack.
- **Signal — Route E, via signal-cli's new voice-call support:** keep mautrix-signal for messages; link [signal-cli](https://github.com/AsamK/signal-cli) (GPL-3.0, v0.14.11) as one extra linked device. Since April 2026 signal-cli supports **1:1 voice calling** through a RingRTC-based subprocess (`signal-call-tunnel`) whose audio appears as per-call virtual PulseAudio devices on Linux. A small bridge pumps that audio into the same browser-audio path built for WhatsApp. **~1–2 person-weeks after the WhatsApp path exists.** Signal calls stay voice-only 1:1; group/video remain out of reach without reimplementing Signal's SFU client — say so plainly and keep the phone as the device for those.
- **Google Meet — Route F: do not attempt bot automation.** There is no open-source Meet protocol client; the only working automation technique is headless-Chrome bots (Vexa et al.), which join as an *extra bot participant* (wrong shape for "answer my call in Rave"), cost ~1–2 GB RAM per concurrent call, and carry real ToS/anti-automation risk on a personal Google account. What Rave *can* do for Meet is deep links, with no automation: scheduled meetings are already joinable from Rave's calendar (Google Calendar sync + the event's Join action), an outgoing ad-hoc "Start Meet call" could create a Meet link via the Calendar API for sharing, and incoming ad-hoc calls are simply undetectable from outside Google's apps — they keep ringing in Gmail/Chat and on the phone (§8).
- **Where the browser audio ends up:** for the first working version, a direct browser↔Rave-backend WebRTC audio hop (webrtc-rs, G.711/PCMU so no server-side codec is needed) is the least effort. The standardized alternative — self-hosted LiveKit + lk-jwt-service as a MatrixRTC focus (Route D) — is **supported by Continuwuity today** (MSC4143 transports endpoint, simplified sliding sync; delayed events since the December 2026 release) and is worth consolidating onto once Signal calls join, because it gives standard Element Call clients and group-call headroom for free.

**Why this is least effort:** every hard part of the WhatsApp call media path (MLow codec, E2E-SRTP, relay/DTLS/SCTP, jitter, FEC, multi-device call semantics) is already implemented, MIT-licensed and live-tested in whatsapp-rust — 7 months of very active hardening (1:1 calls merged June 2026, group calls + call links July 2026, ~60 voip PRs since). Waxum wraps it in the REST/WS shape a webmail app wants. The remaining work is glue Rave would have had to write for *any* engine: ringing UI, an audio pump, and call-log lines. The alternative routes all spend months re-deriving the same stack in another language (Route C), discarding a mature bridge (Route B), or fighting a proprietary protocol (Route F).

---

## 2. Route comparison

| | Coverage (W / S / M) | User-visible effort | Dev effort | Maintenance | Ban / ToS risk | NAS impact | Prior art maturity |
|---|---|---|---|---|---|---|---|
| **A. Sidecar (whatsapp-rust via waxum)** for calls, mautrix-whatsapp keeps messages | WhatsApp 1:1 audio+video today; group calls + call links in the library, not yet in waxum | Install 1 container, link 1 extra device, normal call UX in Rave | **2–3 pw** | Track whatsapp-rust/waxum releases; pin + update monthly | Same class as the existing whatsmeow bridge ("bans are rare but possible"); a call-capable companion looks more like real WA Web than the passive one does | +1 small container (~50–150 MB RAM); MLow encode cost per live call (measure, POC 1); outbound UDP only | **High**: whatsapp-rust ~1.3k stars, live-tested calls; waxum ships call REST/WS today |
| **B. Replace mautrix-whatsapp with a whatsapp-rust-based bridge** | same as A | One WhatsApp stack instead of two | **+4–8 pw** on top of A: rewrite a Matrix bridge (rooms, receipts, media, history) over whatsapp-rust | You own the whole bridge | same | same, minus one stack eventually | **Low**: no Matrix bridge on whatsapp-rust exists (checked; the named `whatsapp-rust-bridge` repos are unrelated/Baileys or WASM) |
| **C. Finish whatsmeow-voip (Go) + mautrix PR** | WhatsApp 1:1 audio eventually | none extra | **4–8 person-months**: signaling + real-time engine (ICE/TURN, DTLS/SRTP session, jitter/FEC ≈ 13–14k non-test LOC of Rust to re-derive in Pion) + mautrix integration; upstream appetite unproven (#1114 closed as duplicate, #1231 unanswered) | You own a media engine | same as A (same account shape) | one stack, Go engine in mautrix container | Medium (crypto/framing/MLow KAT-verified in Go; nothing live) |
| **D. MatrixRTC consolidation (LiveKit + lk-jwt + Element Call or minimal UI)** | Any engine; standard UI; future groups | Standard call UI; 2 extra containers | **1–2 pw** once A exists (config + token flow + UI choice) | LiveKit upgrades; ports | none | LiveKit ~100–200 MB RAM, UDP 50000-60000 (trimmable) + TCP 7881 | **High**: documented Continuwuity path |
| **E. Signal via signal-cli (calls-only linked device)** | Signal 1:1 **voice** only | Link one extra device; ringing in Rave like WhatsApp | **1–2 pw** (after A): signal-cli + tunnel build, JSON-RPC glue, audio pump | signal-cli is mature/active; tunnel is young, unlicensed upstream (build yourself) | Low: signal-cli is an accepted, 5k-star companion client | signal-cli JVM ~500 MB (use native-image: ~100–200 MB) + tunnel per call | **Medium**: shipped in signal-cli v0.14.x; headless docs still thin (#2155) |
| **F. Meet headless-Chrome bot** | Meet (join, not "your call") | A "bot" appears as an extra participant — awkward for 1:1 | **2–4 pw** to adapt Vexa-style bot + relay | Constant breakage as Meet DOM changes | **High**: Google anti-automation; use a throwaway account | 1–2 GB RAM + CPU spikes per call | Medium (transcription bots work; bidirectional voice demos exist) |
| **G. Official APIs / DMA interop** | none for calls today | – | – | – | none | – | WhatsApp/Messenger DMA calls deadline **2027-09-07**, not shipped; Signal/Google offer nothing |

---

## 3. Route A in detail — WhatsApp sidecar

### 3.1 The engine: whatsapp-rust

[whatsapp-rust](https://github.com/oxidezap/whatsapp-rust) (MIT, v0.9.0, actively maintained, pushed 2026-12-23) is the only open-source WhatsApp Web companion with a working call media path. Evidence from the tree (`wacore/src/voip/`):

| File | Lines (non-test) | Role |
|---|---|---|
| `engine.rs` | ~5.0k | sans-IO call engine: codec choice, keying, counters, silence diagnostics |
| `driver.rs` | ~5.4k | real-time driver task: pacing, jitter, NACK/PLI, timeouts |
| `session.rs` | ~1.9k | media pipeline assembly |
| `fec.rs` + `fec_receive.rs` | ~1.0k | audio FEC encode/decode |
| `stun.rs` / `rtp.rs` / `rtcp.rs` | ~1.6k | framing (KAT-pinned) |
| `e2e_srtp.rs` / `hbh_srtp.rs` / `warp.rs` / `sframe.rs` | ~1.2k | the exact WhatsApp media-crypto stack |
| `mlow/` | ~944 KB | full pure-Rust MLow codec (encoder+decoder, golden-roundtrip tested) |
| `h264.rs` | ~3.6k | H.264 RTP packetization/reassembly/keyframe recovery (video) |

What it does (from the [official VoIP guide](https://github.com/oxidezap/whatsapp-rust-docs/blob/main/guides/voip-calls.mdx)):

- **1:1 voice and video**, incoming and outgoing; the callee flow (`accept(...).start()`) sends `<preaccept>`/`<accept>`, decrypts the offer's callKey, connects the relay and starts media — ringing policy stays under app control (no auto-answer unless you build it).
- **Group calls** (≤32) and reusable **call links** with waiting rooms (PR #1130, merged 2026-07-29), reactions, hand-raise, screen share. Known gaps: no mute/remove-participant APIs; the group codec-capability walk (MLow bit 31) is not mutual-AND yet.
- **Audio I/O is application-supplied PCM**: `AudioSource`/`AudioSink` are just channels of 16 kHz mono `Vec<i16>`, 60 ms (960 samples) per frame. There is **no dependency on sound devices in the library** — `cpal`/ALSA lives only in the `voip-cli` example. A headless NAS feeds PCM from anywhere. There is also an encoded-audio bypass (`.encoded_audio(...)` with Opus profiles, PT111/48k or PT120/16k) if you already produce Opus packets.
- **Video** is codec-neutral H.264 Annex-B access units in/out (bring your own ffmpeg); the CLI drives webcam/screen/file through ffmpeg pipes.
- **Multi-device call semantics are handled**: companion answering (recv-key rekey to the device that answered), sibling dismiss (a sibling answering tears the call down cleanly), per-device rejects (`busy`, `enc`) that do not kill an outgoing call (PR #1494), missed-call surfacing.
- **It sends offer receipts** (`src/voip/direct_ingress.rs`: `send_offer_receipt` / `build_offer_ack_receipt`, with dedicated tests in `src/voip/direct_tests.rs`) — this matters for the coexistence analysis below.
- Validation: byte-exact MLow golden roundtrip, KAT vectors for crypto/packetization, in-tree DTLS/SCTP loopback, and **live tested against real WhatsApp apps over 3G/WiFi/5G** including outbound webcam video (guide, "Validation").
- Maturity timeline: VoIP 1:1 PR #918 (June 2026), group calls PR #1130 (July 2026), then a steady stream of interop fixes (#1111 codec negotiation, #1351 hangup/mute actually reaching the peer, #1355/#1385 video keyframes, #1496 STAP-A param sets, #1498 video timeouts, #2225 sibling-reject ringing, #2466 late sibling timeouts…). This is a project that debugs live-interop failures weekly.

Headless note: `examples/voip-cli` (loopback / `listen accept` / `call <jid>`) uses cpal for audio, so on a sound-device-less NAS you either run a tiny PulseAudio instance in its container or — better — write a ~200-line custom shell around the library (channels in/out), or skip this entirely by using waxum (next).

### 3.2 The sidecar: waxum

[waxum](https://github.com/imtaqin/waxum) (MIT, 158 stars, pushed 2026-12-23, Docker image `fdciabdul/waxum`, or a single native binary) is a WhatsApp REST-gateway built on a pinned whatsapp-rust rev with the `voip` feature. Relevant surface (from its README + `src/api/web/calls/`):

- `POST /sessions/{sid}/calls/*` — ring, hangup, accept, reject.
- `incoming_call` **webhook** — the trigger for Rave's ringing UI.
- `WS /sessions/{sid}/calls/media/ws?call_id=<id>&kind=audio` — **attach live audio to an accepted inbound call**; and `?to=<jid>` to dial. The WS carries **plain PCM: i16, 16 kHz mono, 960-sample (60 ms) frames** in both directions; waxum encodes/decodes MLow internally (`encode_pcm_to_mlow_native`, `handlers.rs`). `kind=av` adds H.264 video transport (bring your own encoder/decoder).
- `record: true` on a TTS call writes the peer's decoded audio as WAV (`GET .../calls/{cid}/recording.wav`) — exactly what POC 1 needs to prove audio flows.
- Caveats: single-maintainer project; it pins an older whatsapp-rust rev and its README claims "group voice call — blocked upstream, whatsapp-rust has no multi-party client" — that statement **contradicts** whatsapp-rust v0.9's group-call support and is most likely stale relative to the pin; verify in POC 1. If waxum stalls, the fallback is a thin custom daemon over the whatsapp-rust crate (the library API is the stable interface, and it is designed for embedding — pluggable media backend, PR #1509).

### 3.3 Coexistence analysis (the linchpin)

Setup under Route A: phone (primary) + mautrix-whatsapp/whatsmeow (linked device #1, messages) + waxum/whatsapp-rust (linked device #2, calls). Facts and reasoning:

1. **Device-count is fine.** WhatsApp allows **phone + 4 linked devices** (10 with Meta Verified multi-agent). Two companions use half the budget. Two caveats from WhatsApp's own help pages: a linked device unused for 30 days is disconnected, and with more than 4 linked devices "calls ring only on the main phone" — irrelevant at 2 companions. (Sources: faq.whatsapp.com "About linked devices", "About multi-agent".)
2. **Call-event ownership.** 1:1 call signaling fans out to all devices; companions are "not part of outgoing 1:1 call signaling at all" (whatsmeow #1231's own observation: the companion sees only incoming offers). A ringing 1:1 call rings phone + whatsapp-rust simultaneously. Whoever accepts first wins; whatsapp-rust implements "sibling dismiss — if a sibling device declines or answers elsewhere, the call tears down cleanly on this device" and treats per-device `busy`/`enc` rejects as one-device-only (PR #1494). So the intended UX works: **Rave shows a ring banner; if the user answers on the phone, the sidecar's ringing dissolves; if the user clicks Answer in Rave, the sidecar accepts and the phone stops.** The docs' explicit design note — no `<preaccept>`/`<accept>` is sent until the app calls `accept(...).start()`, so ringing UI/answer policy stays entirely under app control — is what makes this clean.
3. **The #1231 pathology and why a call-capable companion should help, not hurt.** whatsmeow #1231 (open, 2 user-confirmed cases) reports that a **purely passive** whatsmeow companion can make the *primary phone's* calls hang at "Connecting…" on **some accounts**, fixed instantly by unlinking. Key observations in that issue: the companion receives zero `preaccept`/`transport` stanzas, never claims calls, and yet outgoing calls on the phone break too — so the lever is the companion's **registration in the device list**, not its live signaling. The reporter's leading hypothesis: real WA Web answers an inbound `<offer>` with an **offer receipt addressed to the caller** (`<receipt to={caller} id={call id}><offer/></receipt>`), and a signaling-only companion violates a per-device obligation that call setup now has to satisfy. **whatsapp-rust does exactly the thing whatsmeow lacks**: it sends the offer receipt for every incoming call stanza (code cited above). So a whatsapp-rust companion is the closest thing to a real WA Web device, and the natural experiment is: does a call-capable companion cure the phone-call breakage on an affected account? That is unknown — no public report tests it — and it is what **POC 1** measures first. Note the direction of the risk: Route A does not *remove* the passive whatsmeow device; if the user's account turns out to be one of the affected ones, POC 1 fails its first acceptance criterion, and the fallback paths are: (a) keep waxum as the only WhatsApp client and write the small webhook→Matrix bridge (route B-lite, a real cost), or (b) accept phone-call-only-works-without-bridge on that account, which is not acceptable for a daily driver — test before building.
4. **The current bridge is harmless to ringing.** mautrix-whatsapp treats call events as notice-only: `handlewhatsapp.go` renders "Incoming call. Use the WhatsApp app to answer." and **never rejects** (no `RejectCall` anywhere in the connector; `CallTerminate`/`CallAccept`/`UnknownCallEvent` are ignored — PR #1151 only edits the notice afterwards). A bridge that rejected would end calls for every other device; this one does not.
5. **Ban/detection risk.** The disclaimer on whatsapp-rust mirrors whatsmeow's: unofficial client, may violate Meta's ToS, suspension possible. Rave's own chat docs already say third-party clients are allowed with "bans rare but possible." Placing *calls* from a non-official client is new surface (GA 2026-07-28); no reports of call-specific bans exist in the whatsapp-rust/waxum issue trackers (checked). Mitigations: personal low-volume use, one dedicated linked slot, keep versions current (projects chase server-side protocol changes quickly), don't auto-dial.

### 3.4 Video and group calls in Route A

- **Video**: works in the library (H.264 Annex-B in/out, PT/negotiation, keyframe recovery, FEC, retransmission; live-tested with a real webcam). Waxum exposes a `kind=av` WS ("bring your own H.264 encoder/decoder, e.g. ffmpeg"). A browser path exists (browsers decode H.264 natively; WebCodecs can feed/extract frames), but this is a second project after audio works. Treat 1:1 WhatsApp **video in Rave as a stretch goal, not v1**.
- **Group calls**: supported by whatsapp-rust (roster/epoch/waiting-room state machine, group mixing in `group_audio.rs`), not yet by waxum. Bridging a WhatsApp group call into a Matrix room as a MatrixRTC session is meaningful extra work (roster sync, per-participant tracks). Not v1.

---

## 4. Route B — replace the whatsmeow bridge entirely

There is **no Matrix bridge built on whatsapp-rust** as of December 2026 (searched; `WhiskeySockets/whatsapp-rust-bridge` is an archived Baileys-era project, `oxidezap/whatsapp-rust-bridge` is a WASM browser bridge). So Route B means writing and maintaining a full mautrix-class bridge (rooms, receipts, media, LID/PN mapping, history sync, encryption of the Matrix side) on top of a young library, solely to avoid running a second linked device. The only scenario that justifies it is a POC 1 failure of the coexistence test on the user's account. Cost: **+4–8 person-weeks** over Route A, plus permanent ownership of a bridge. Not recommended otherwise. Note waxum itself consumes whatsapp-rust webhooks and could serve as the message gateway for a Rave-side mini-bridge if it ever came to that, which would be less work than a full Matrix bridge — but still more work than two companion devices.

## 5. Route C — finish whatsmeow-voip (Go)

[whatsmeow-voip](https://github.com/fenleon/whatsmeow-voip) (MPL-2.0, one commit, stalled since 2026-10-13) has completed and KAT-verified: E2E-SRTP/WARP-MI/HBH-SRTP/SFrame/SSRC crypto, RTP/RTCP/STUN framing, and a full MLow codec port whose decoder matches reference PCM. Per its own README, **not** started: live signaling integration in whatsmeow, the real-time media engine, and mautrix-whatsapp integration.

Size check against the Rust reference (non-test lines): `engine.rs` ~5.0k + `driver.rs` ~5.4k + `session.rs` ~1.9k + FEC ~1.0k ≈ **13–14k lines of intricate real-time code to re-derive in Go/Pion**, followed by the same live-interop bug chase whatsapp-rust spent July–December on (relay port 3480 requirement, codec-capability races, sibling timeouts, etc. — all documented in whatsmeow-voip's spec §14 source list). Realistic estimate for a skilled Go/WebRTC developer: **4–8 person-months**, with schedule risk from the upstream dependency: whatsmeow closed the call-media feature request (#1114) as *duplicate* without commitment, and #1231 has zero maintainer response; mautrix rules require pre-discussion in the Matrix room before PRs. This route only makes sense as a community effort, not to serve one NAS. Not recommended; revisit if the whatsmeow ecosystem picks it up.

## 6. Route D — MatrixRTC / Element Call / LiveKit on Continuwuity

This is not a competing WhatsApp route; it is the standardized way to present *whatever engine wins* to a browser, and the way to get a free, standard call UI. Findings:

- **Continuwuity supports MatrixRTC.** `[global.matrix_rtc] foci = [{ type = "livekit", livekit_service_url = ... }]` is in the config reference; the stable MSC4143 transports endpoint `GET /_matrix/client/v1/rtc/transports` shipped in v26.11.0 (PR #1442), unstable endpoint earlier. Official setup guide: <https://continuwuity.org/calls/livekit>. The maintainers' checklist issue notes "MatrixRTC works fine without any server-side co-operation at the time of writing" — the homeserver only needs to advertise the focus and support the surrounding MSCs.
- **Element Call prerequisites are met by a current Continuwuity**, each with a date: MSC3266 room summaries (supported), **MSC4140 delayed events** merged 2026-12-04 (PR #2583) — *not* in stable 26.11.1, so run ≥ the December release; note quirk [#2735](https://forgejo.ellis.link/continuwuation/continuwuity/issues/2735): Continuwuity advertises only `org.matrix.msc4140.stable`, so Element Web/Desktop won't schedule delayed leaves until you add `"org.matrix.msc4140": true` via the reverse proxy (workaround documented in the issue). MSC4222 `state_after` since v26.6.0. **Simplified sliding sync (MSC4186)** is implemented (`src/api/client/sync/v5.rs`, stable endpoint in milestone 27.1) — enough for Element Call/Element X-style clients.
- **Containers needed**: LiveKit (Apache-2.0) + lk-jwt-service (AGPL-3.0). LiveKit listens on 7880 (WS/HTTP) and needs **UDP 50000–60000** (trimmable, e.g. 50000–50100 for a home) plus TCP 7881 fallback. Inbound UDP to the NAS must be port-forwarded on the router (DSM nginx cannot proxy UDP/ICE). Auth flow for a server-side client: Rave requests a Matrix **OpenID token** from Continuwuity for its user, exchanges it at lk-jwt-service for a LiveKit JWT — no browser↔homeserver access needed.
- **Element Call web app** (AGPL-3.0) is a full Matrix client: embedding it in Rave as an iframe (the rave-office "own origin" pattern) requires giving the browser access to the internal homeserver (proxy the client API paths through nginx) and solving its OIDC/auth bootstrap — doable but fiddly in a non-federated internal setup. The lighter alternative is a **minimal Rave-native UI** on `livekit-client` JS (Apache-2.0): Rave backend mints the JWT, hands `url+token+room` to the page, the page publishes mic/subscribes audio. This keeps the browser talking only to Rave+LiveKit. Decision deferred to POC 3; both are small once LiveKit runs.
- **Jitsi instead of LiveKit**: Jitsi's stack (jicofo+jvb+prosody) is heavier to operate, and injecting a server-side participant cleanly means Jigasi/SIP gymnastics. LiveKit's server SDKs are designed for exactly this (its Go SDK is pion-based). LiveKit is the better fit; Jitsi adds moving parts without adding capability here.

**Verdict**: run Route A first with a direct browser↔backend audio hop (fewest new containers); stand up LiveKit when the Signal path (below) needs the same browser plumbing, or when group calls/Element Call become interesting. The bridge code that pumps waxum PCM into a room is ~200–400 lines either way.

## 7. Route E — Signal calls

Signal has no open-source call stack outside the official apps — except that **signal-cli recently grew one**:

- **signal-cli** (GPL-3.0, 5.1k stars, v0.14.11, 2026-12-07) merged 1:1 **voice calling** in [PR #1932](https://github.com/AsamK/signal-cli/pull/1932) (2026-04-01, author `visigoth`): commands `startCall`, `acceptCall`, `hangupCall` (JSON-RPC/DBus + CLI), with call events surfaced to clients. Architecture per [docs/CALL_TUNNEL.md](https://github.com/AsamK/signal-cli/blob/master/docs/CALL_TUNNEL.md): per call, signal-cli spawns **`signal-call-tunnel`**, a Rust subprocess wrapping **RingRTC** (Signal's WebRTC layer; build downloads a ~100 MB prebuilt WebRTC lib from Signal's artifact server). Signal protocol signaling is relayed stdin/stdout as NDJSON (`receivedOffer`/`sendAnswer`/`receivedIce`/`proceed` with TURN creds…). Audio I/O is via **virtual audio devices created per call on Linux** (PulseAudio modules `signal_input_<call_id>` / `signal_output_<call_id>`, auto-created/destroyed) so any external process can pump audio with standard PulseAudio APIs.
- **Licensing**: signal-cli GPL-3.0; **RingRTC and libsignal are AGPL-3.0** (LICENSE files verified). For a personal, self-hosted deployment of separate processes this is unproblematic; Rave stays MIT and never embeds that code — it talks JSON-RPC and reads a PulseAudio source. Do not ship binaries of the tunnel in Rave releases without complying with AGPL. One real snag: `visigoth/signal-call-tunnel` (the upstream referenced by the signal-cli docs ecosystem) has **no license file**, so build it from source for yourself; forks (e.g. a fork adding a generic custom-audio backend and pipe-audio) exist but carry the same status.
- **Deployment shape**: link signal-cli as **one additional linked device** (Signal allows **5 linked devices** per account; mautrix-signal/signalmeow occupies one, signal-cli a second — fits). Keep mautrix-signal for messages; signal-cli handles only call events (optionally ignore its message stream). The JVM is the main NAS cost (~400–600 MB RSS); a GraalVM **native-image** build is supported and the call path's reflection metadata has been actively fixed recently (#2144 `TurnServerInfo`, #2188 group-call reflection), suggesting real people run calls on native builds. Issue #2155 documents the current headless gaps: the tunnel is **not bundled** in release archives and headless audio docs are pending — you build the tunnel yourself (Rust toolchain on any PC, copy the binary).
- **What you get**: Signal 1:1 *voice*, both directions, ring/accept/decline/hangup in Rave, remote party sees a normal call. **Not**: video calls, group calls (those need Signal's SFU with credentials only official clients fetch), and no prior art of any third-party group-call client exists.
- **Effort**: **1–2 person-weeks** after the WhatsApp browser path exists: build/link (0.5–1 d), JSON-RPC glue in Rave backend (0.5–1 d), PulseAudio source→bridge pump (1–2 d), ringing UI reuse (0.5 d), testing/edge cases (2–3 d).

If this proves too fragile in practice, the honest fallback stands: **Signal calls stay on the phone**; mautrix-signal keeps rendering call notices (as it does today, per mautrix/signal#662).

## 8. Route F — Google Meet

### Deep links: what Rave can do with Google without any automation

Splitting "Meet calls" into three cases changes the answer:

- **Scheduled meetings — already solved.** Rave syncs Google Calendar two-way, and any event with a meeting link gets a **Join** action in the calendar (`frontend/src/components/calendar/EventDetail.tsx`, "joinMeeting"), which opens `meet.google.com/…` in a new tab; the call happens entirely in Google's UI with the user's logged-in Google account. No bot, no ToS exposure, nothing to maintain.
- **Outgoing ad-hoc calls — cheap to add.** A "Start Meet call" action could create an ad-hoc Meet conference via the Calendar API (`conferenceData`; Rave already holds a Google Calendar OAuth client for calendar sync) and drop the link into a mail/chat or open `meet.google.com` to share. Recipient experience is a normal Google call.
- **Incoming ad-hoc calls — undetectable.** An incoming Gmail/Chat 1:1 call produces no mail (nothing for IMAP) and no calendar event; Google has no consumer API for Chat/Meet call signaling (the Chat API is Workspace-only; no webhook/pub/sub for calls on personal accounts). The only ways to see one are the phone's notification or a logged-in browser session watching Gmail/Chat — i.e. the headless-bot shape rejected below. And even with detection, a browser cannot answer inside Google's UI without a human click through Google's own ringing screen, so a triggered popup adds nothing over keeping `mail.google.com`/`chat.google.com` open in a tab.

So the pragmatic Meet story is: Rave stays the **launcher** (scheduled Join today, "Start Meet call" if wanted), Google stays the **call UI**, and incoming ad-hoc calls keep ringing in Gmail/Chat and on the phone. This is qualitatively different from the bot route below and needs none of its mitigations.

### Bot joining (rejected)

- **No open-source protocol client exists.** Meet's media/signaling protocol is proprietary; every working automation goes through a real browser. The Meet REST API only manages spaces, it does not join calls.
- **Prior art**: [Vexa](https://github.com/Vexa-ai/vexa) (3.1k stars, active) runs one disposable Chromium+Playwright container per meeting (Xvfb + PulseAudio inside), joins with humanized typing/clicking, captures DOM audio via Web Audio, and — in its interactive mode — speaks via TTS into a PulseAudio null sink remapped as the browser's mic. `amiller/port-call` demonstrates full bidirectional voice against real Meet this way. So the technique works.
- **Why it's still the wrong shape here**: a bot **joins as an extra participant** with its own Google identity — for a 1:1 Gmail/Chat call the user's "answer in Rave" would become "peer sees a second account barge into the call after accepting", which is not the UX being asked for. Resource cost is ~1–2 GB RAM and meaningful CPU spikes per concurrent call on an 8 GB NAS that also runs the homeserver, bridges and now a call stack. ToS/anti-automation risk on a personal Google account is real (Google challenges headless browsers aggressively; the mitigation — throwaway bot accounts — makes the UX problem worse). Reliability is a treadmill: Meet DOM changes break joins.
- **Recommendation**: keep Meet on the phone/browser. If a concrete need appears later (e.g. "record/transcribe my Meet meetings from Rave"), do a scoped spike reusing Vexa's bot container on a test account, with acceptance "bot joins a 1:1 Meet, relays 5 min of bidirectional audio" before investing further. **Estimate if attempted: 2–4 person-weeks, low confidence in durability.**

## 9. Route G — other approaches

- **DMA third-party interop**: WhatsApp/Messenger interoperability covers text/files (phase 1, 2024), group text (phase 2, Dec 2026 — Balsio first partner) — **calls are phase 3 with deadline 2027-09-07 and not offered**; and the interop program is for designated third-party *providers* under NDA'd reference offers, not for self-hosted apps. Signal is not a DMA gatekeeper; Google Chat/Meet are not offered either. Not a route for 2026; re-check late 2027.
- **Official WhatsApp Business Cloud API**: messaging only, **no calls** for this API shape, and it is a different number/identity from the companion account. Not applicable.
- **Commercial open-source SDKs**: nothing ships WhatsApp-call media besides whatsapp-rust (whatsmeow-voip is the Go attempt; Baileys has none). For browser media, LiveKit (Apache-2.0) and webrtc-rs (Apache-2.0/MIT) are the reusable pieces — both already used in this plan.

---

## 10. Rave-side integration design (winning route)

### 10.1 Containers

| Container | New? | Role | Resources |
|---|---|---|---|
| `rave-aio` | existing | unchanged (Rave, Continuwuity, mautrix bridges) | unchanged |
| `waxum` | **new** | WhatsApp calls sidecar: own linked device, own SQLite session store, REST+WS, webhooks to Rave | ~50–150 MB RAM idle; MLow encode+decode per live call (measure; see risks) |
| `call-media` (phase 1) | **new, small** | pump: waxum media WS ↔ browser WebRTC (webrtc-rs in Rave's Rust backend, or a tiny Go/pion sidecar if kept out-of-process) | ~20–50 MB |
| `livekit` + `lk-jwt-service` (phase 2, optional) | new | MatrixRTC focus; standard call UI / future groups | ~100–200 MB RAM idle |
| `signal-cli` + `signal-call-tunnel` (phase 3, optional) | new | Signal voice calls; PulseAudio daemon in the same compose network for virtual devices | ~100–500 MB depending on native-image vs JVM |

### 10.2 Ringing / answering flow (minimal UI)

1. WhatsApp peer calls → WhatsApp rings phone **and** waxum. Waxum emits `incoming_call` webhook → Rave backend → WebSocket to the browser tab(s): banner in the chat view (Rave's chat is a Next.js/React frontend; the existing "call line" renderer is the natural home — the line gains **Answer / Decline** buttons and a ringing state instead of "answer on your phone").
2. Answer → Rave backend: `POST /calls/accept` on waxum, opens `media/ws?call_id=…`, and wires the browser media hop (POC 2 design: `RTCPeerConnection` with audio; negotiation G.711 PCMU in both directions so no server-side codec exists — Chrome/Firefox/Safari all send/recv PCMU; backend depacketizes G.711↔PCM i16/16k and feeds the waxum WS). Browser mic capture uses the standard `getUserMedia` path — the browser's own AEC/AGC applies.
3. In-call controls: mute (stop sending + waxum `set_muted` equivalent), hangup (`terminate`), duration timer. Call end → Rave writes a call line with outcome (answered / missed / declined) — replacing today's non-actionable line, and fixing the "no notification for answered calls" note in the chat docs at the same time.
4. Outgoing calls: composer/header "call" button → `POST /calls/ring` (`to=`), same media WS with `to=` once accepted; ringtone-less "calling…" state with cancel.
5. **No automatic answering ever** — ringing requires a human click, which is both the right UX and the safest behavior for an unofficial client.

### 10.3 Ports and network

| Direction | What | Where |
|---|---|---|
| Outbound TCP | waxum → WhatsApp web socket; signal-cli → Signal | existing NAT |
| Outbound UDP | waxum → WhatsApp media relays (port **3480** observed in whatsapp-rust validation; per-call UDP socket) | ensure Synology firewall allows outbound UDP; no router config |
| Inbound UDP | browser ↔ NAS media (phase 1: webrtc-rs; phase 2: LiveKit 50000–60000 + TCP 7881) | **router port-forward a small UDP range to the NAS** for use away from home; nothing needed on the LAN |
| Inbound TCP/HTTPS | Rave 443 (existing DSM nginx) proxies the new signaling/WS paths; LiveKit WS can ride the same origin | unchanged pattern |

### 10.4 Encryption-at-rest impact

None new by default. Call media is live-only; nothing is written to disk unless the waxum `record` option is used (keep it off, or route recordings into the user's data dir where the archive-encryption plan would cover them anyway). The sidecars do add credential/session stores — waxum's WhatsApp session SQLite, signal-cli's account DB — which join the same class as the existing bridges' session data: plaintext at rest, explicitly out of the scope of the archive-encryption investigation ("Chat … bridges hold network sessions"). Waxum's README recommends OS/disk-level encryption for its DB, matching Rave's existing position. The call Key/relay material exists only in memory during a call; WhatsApp 1:1 call media remains E2E-encrypted end to end (the relay never sees plaintext — whatsapp-rust encryption section).

---

## 11. Phased plan with POCs (ordered by information value)

### POC 1 — WhatsApp sidecar coexistence + audio proof *(the linchpin; 0.5–1 day)*

Run `fdciabdul/waxum` on the NAS (or any box), link as a second WhatsApp companion alongside the untouched mautrix-whatsapp.

Acceptance criteria:
1. **Phone calls still work**: place and receive a normal 1:1 call on the phone with waxum linked (this is the #1231 test in both directions — if the phone's calls break with waxum linked, stop and reassess Route A vs B).
2. Ringing co-ownership: incoming call rings phone + waxum webhook fires; answering on the phone clears the webhook-side ringing without action; accepting via waxum `POST /calls/accept` (with `record: true` via a TTS-free manual flow or `text` answer) produces a `recording.wav` with intelligible audio, while the phone shows the call answered elsewhere.
3. Outgoing: waxum dials the phone (second WhatsApp account or a friend), phone answers, two-way audio confirmed by the recording/`media` WS echo.
4. Measure: waxum container CPU% during a 2-minute call on the J3455 (MLow encode cost), RAM, and webhook→ring latency.
Time: half a day of setup + a day of calling windows.

### POC 2 — audio reaches a browser *(3–5 days)*

Build the pump: waxum media WS ↔ browser `RTCPeerConnection` (PCMU both ways) via webrtc-rs in the Rave backend (or a throwaway Go/pion binary first if faster).

Acceptance: two-way call in a plain test page on the LAN; stable 10-minute call; jitter/latency acceptable by ear; clean hangup both ways; CPU of the pump <10% of a core. If Opus-vs-PCMU quality disappoints, revisit codecs (browser Opus + a Rust/Go Opus decoder in the pump) as a marked follow-up, not a blocker.

### POC 3 — Rave UI *(2–4 days)*

Ring banner (backend WS event), Answer/Decline, mute/hangup, call lines with outcomes, outgoing-call button. Acceptance: a full 1:1 WhatsApp call answered, conducted and ended inside Rave with no phone involvement; missed calls render red call lines as today.

### POC 4 — Signal feasibility spike *(1–2 days; can run parallel to POC 2)*

Build signal-cli (+native-image if convenient) and `signal-call-tunnel`; link as an extra device; accept a call via JSON-RPC; `parecord` 10 s from the per-call virtual source.

Acceptance: inbound Signal call rings the phone + signal-cli accepts; recording contains peer audio; outbound `startCall` rings the peer. Decide go/no-go on the basis of build/packaging pain. If go: pump the PulseAudio source into the POC 2 bridge (1 week) and reuse the POC 3 UI.

### POC 5 — MatrixRTC consolidation decision *(2–3 days; only after WhatsApp works)*

Stand up LiveKit + lk-jwt-service per the Continuwuity guide on the NAS; configure `[global.matrix_rtc]` foci (mind: Continuwuity ≥ Dec-2026 release for MSC4140; the #2735 `org.matrix.msc4140` unstable-flag proxy tweak if Element Web is ever used); join from a page using livekit-client.

Acceptance: 2-way audio through LiveKit; idle RAM/CPU measured; re-point the pump to publish into the LiveKit room instead of raw WebRTC (≈1 day). Then decide: keep raw WebRTC (fewest containers) or standardize on MatrixRTC (standard UI, group future). Either outcome is fine; the point is to choose with numbers.

### Explicitly deferred

- WhatsApp video in Rave (needs H.264 path via waxum `kind=av` + browser WebCodecs — a project of its own).
- WhatsApp group calls / call links (library supports; waxum does not yet; MatrixRTC mapping extra).
- Signal video/group (not feasible outside official clients today).
- Meet bot (Section 8).

---

## 12. Risks and unknowns

| # | Risk / unknown | Severity | Mitigation / how to verify |
|---|---|---|---|
| 1 | **#1231 coexistence**: a passive whatsmeow companion breaks the *phone's* calls on some accounts; unknown whether adding a call-capable companion fixes, ignores or worsens it for the user's account | **High — test first** | POC 1 criterion 1 before building anything. Fallbacks documented (Route B-lite via waxum webhooks, or move messages to waxum and drop whatsmeow) |
| 2 | **Ban/detection risk** of calls from an unofficial WhatsApp client (call GA is recent; no call-specific ban reports found) | Medium | Personal, low-volume, human-in-the-loop answering; pinned versions; keep waxum/whatsapp-rust current; never auto-dial |
| 3 | **MLow encode CPU** on a 1.5 GHz J3455 core (pure-Rust encoder is the expensive path; whatsapp-rust's own docs note the encoder costs more than Opus and cite a 21% single-optimization win) | Medium | Measure in POC 1. Fallbacks: use the encoded-Opus profile when the peer negotiates it (decode-side MLow still needed occasionally), or accept 1 concurrent call limit; 4 cores are available |
| 4 | **waxum single-maintainer / stale pin** (claims group calls are upstream-blocked vs whatsapp-rust v0.9's group support) | Medium | POC 1 verifies against current pin; fallback is a thin custom daemon over the whatsapp-rust crate (~1 week, its embedding API — `AudioSource`/`AudioSink` channels, pluggable backend — is designed for this) |
| 5 | **signal-call-tunnel licensing/packaging** (no LICENSE upstream; not bundled in signal-cli releases; headless docs pending #2155) | Low–Medium | Build from source for personal use; GPL/AGPL obligations only bite if Rave redistributes binaries; signal-cli itself is the stable, GPL-3, actively-released layer |
| 6 | **Browser media away from home** needs inbound UDP (router forward) or TURN | Low | Document in setup docs; LAN-first usage matches Rave's threat model; coturn can be added later |
| 7 | **Continuwuity version coupling** for the MatrixRTC route (MSC4140 only in ≥ Dec-2026 release; #2735 unstable-flag quirk) | Low | Only affects Phase 2; pin a recent release; the proxy workaround is documented upstream |
| 8 | **WhatsApp relay port 3480/UDP blocked** by NAS firewall or ISP CGNAT | Low | Test in POC 1 (relay allocate failure surfaces explicitly in whatsapp-rust: `RelayAllocateFailed`) |
| 9 | **Audio quality tuning** (G.711 bandwidth, jitter buffer simplicity) | Low | Acceptable for v1; Opus path is a known follow-up inside waxum's WS contract |
| 10 | Meet remains uncovered | Accepted | Phone/browser for Meet; revisit only on concrete demand |

Open questions (explicitly unverifiable from public sources): whether WhatsApp's server treats a call-capable companion differently in call setup (the #1231 cure test); current WhatsApp-side device-count behavior for >4 linked devices with calls (help pages say calls ring only on the phone — only relevant if the user expands); waxum's group-call status against its pinned rev; actual MLow encode CPU on Silvermont-class cores (no public numbers).

---

## 13. Sources

**Libraries and code**
- whatsapp-rust: <https://github.com/oxidezap/whatsapp-rust> — `wacore/src/voip/` (module map in `mod.rs`; sizes verified), `examples/voip-cli`
- whatsapp-rust VoIP guide: <https://github.com/oxidezap/whatsapp-rust-docs/blob/main/guides/voip-calls.mdx> (features, API, multi-device behavior, validation, roadmap; PR references #918 #1050 #1130 #1111 #1128 #1351 #1385 #1494 #1496 #1498 #1509)
- waxum: <https://github.com/imtaqin/waxum> (README call table; `src/api/web/calls/models.rs`, `handlers.rs` — PCM WS contract, MLOW encode path; Cargo pin of whatsapp-rust)
- whatsmeow-voip: <https://github.com/fenleon/whatsmeow-voip> (README stage list; `docs/whatsapp-calls-protocol-spec.md` §13 open questions, §14 sources)
- signal-cli: <https://github.com/AsamK/signal-cli> — `docs/CALL_TUNNEL.md`, PR #1932, issues #2144 #2155 #2188
- signal-call-tunnel: <https://github.com/visigoth/signal-call-tunnel> (no LICENSE file, verified via API)
- ringrtc / libsignal licenses: <https://github.com/signalapp/ringrtc/blob/main/LICENSE> , <https://github.com/signalapp/libsignal/blob/main/LICENSE> (both AGPL-3.0)
- Element Call self-hosting: <https://github.com/element-hq/element-call/blob/main/docs/self_hosting.md> (required MSCs, LiveKit+lk-jwt-service)
- LiveKit: <https://github.com/livekit/livekit> (Apache-2.0), <https://github.com/livekit/rust-sdks> (Apache-2.0)

**Issues and PRs**
- whatsmeow #1231 (passive companion breaks phone calls; offer-receipt hypothesis): <https://github.com/tulir/whatsmeow/issues/1231>
- whatsmeow #1114 (call media request, closed as duplicate): <https://github.com/tulir/whatsmeow/issues/1114>
- mautrix/whatsapp PR #1151 (call notices): <https://github.com/mautrix/whatsapp/pull/1151>; connector call handling: `pkg/connector/handlewhatsapp.go` (notice-only, never rejects)
- mautrix/signal #662 (ignore call events): <https://github.com/mautrix/signal/issues/662>

**Continuwuity / MatrixRTC**
- Calls docs: <https://continuwuity.org/calls> and LiveKit setup: <https://continuwuity.org/calls/livekit>
- Config reference `[global.matrix_rtc]`: <https://continuwuity.org/reference/config>
- MSC4143 transports endpoint PR: <https://forgejo.ellis.link/continuwuation/continuwuity/pulls/1442>; v26.11.0 release notes; MSC4140 PR #2583 merged 2026-12-04 (issue #903); MSC4222/state_after in v26.6.0; simplified sliding sync `src/api/client/sync/v5.rs` (MSC4186), stable endpoint PR #2484 (milestone 27.1); Element-Web delayed-events flag quirk: issue #2735

**Platform limits and regulation**
- WhatsApp linked devices (phone + 4; >4 → calls ring only on phone): <https://faq.whatsapp.com/378279804439436/> , <https://faq.whatsapp.com/395911122612120/>
- Signal linked devices (limit 5): <https://support.signal.org/hc/en-us/articles/360007320551-Linked-Devices>
- DMA interoperability phases (calls 2027-09-07): <https://digital-markets-act.ec.europa.eu/businesses-portal/messaging-interoperability_en>; Meta group-chat launch Dec 2026: <https://about.fb.com/news/2026/12/messaging-interoperability-whatsapp-brings-group-messaging-to-third-party-chats-in-europe>

**Meet automation prior art**
- Vexa: <https://github.com/Vexa-ai/vexa> (bot container architecture, PulseAudio virtual mic, platform matrix)
- port-call (interactive Meet participant on Vexa): <https://github.com/amiller/port-call>
