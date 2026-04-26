# 09 — Tailscale Networking for lescreen

**Question:** Should lescreen ride on the user's existing Tailnet for transport+auth, or invent its own NAT traversal layer? This memo argues we should be Tailscale-first but not Tailscale-locked, with WebRTC fallback for non-Tailscale users.

---

## 1. tsnet — embed a Tailscale node in our binary

`tailscale.com/tsnet` is a Go library that runs a self-contained Tailscale node inside our process using a userspace TCP/IP stack (gVisor). No `tailscaled` daemon, no kernel module, no root, no `wg` interface — the binary is its own node. Multiple independent nodes can coexist in one binary.

- **Pros:** zero-config for the user, no separate Tailscale install on the server side, gets its own tailnet IP + MagicDNS hostname + LetsEncrypt cert (via `Server.CertDomains`), works on Linux/macOS/Windows servers, BSD-3 license (compatible with our AGPL/MIT plan).
- **Cons:** Go-only (we'd write the lescreen-host in Go, or embed via cgo/FFI which is painful). Pulls in ~30 MB of deps. Userspace netstack is slower than kernel WireGuard (~2-3x throughput penalty on high-bandwidth links — fine for screen frames, not for 4K@120fps).
- **iOS:** **`tsnet` does not run on iOS.** The iOS Tailscale app is a NetworkExtension (PacketTunnelProvider) that owns the system tunnel; tsnet's userspace netstack would conflict, and Apple sandboxing forbids a second tunnel. For the iOS client we either (a) require user to install Tailscale.app and have lescreen-iOS dial the host's MagicDNS name over the system tunnel, or (b) ship our own `WireGuardKit`-based NetworkExtension (see §9).
- **Sources:** [tsnet docs](https://tailscale.com/kb/1244/tsnet), [pkg.go.dev/tsnet](https://pkg.go.dev/tailscale.com/tsnet), ["The subtle magic of tsnet"](https://tailscale.com/blog/tsup-tsnet).

## 2. Tailscale identity as our auth layer

Once both peers are on the same tailnet, the WireGuard tunnel itself authenticates the caller — every packet's source IP is cryptographically tied to a known node. We replace our protocol's auth handshake with one call:

```go
who, err := server.LocalClient().WhoIs(ctx, conn.RemoteAddr().String())
// who.UserProfile.LoginName  — "arya@gmail.com"
// who.Node.Name              — "iphone-15.tailnet-name.ts.net"
// who.Node.Tags              — ["tag:lescreen-viewer"]
```

This is huge: no password, no OAuth dance, no token exchange. `WhoIs` answers "who is on the other end of this socket" with the user's verified SSO identity. Our authorization layer becomes "is this loginName/tag in the allowlist for this host?" — a single map lookup.

The full skeleton is in §11 below.

## 3. MagicDNS

Once the host node registers, it's reachable as `lescreen-arya-mbp.tail-scale.ts.net` (or whatever the tailnet domain is) from any peer in the tailnet, with a real LetsEncrypt cert. No mDNS-on-tailnet needed — MagicDNS is server-side resolution by the Tailscale control plane and propagated to every node. The iOS client just types/scans the hostname.

For discovery within the lescreen app we can either (a) query the Tailscale API for nodes tagged `tag:lescreen-host`, or (b) maintain our own tiny directory keyed on tailnet ID. Option (a) is cleaner — list-nodes is a single API call.

## 4. NAT traversal quality

Tailscale claims **>90% direct P2P connection success rate** in production. The connection lifecycle:

1. Initial dial → DERP relay (always works, encrypted end-to-end through DERP).
2. Background NAT-traversal upgrades to direct WireGuard if possible (STUN-like probing, port mapping via PCP/NAT-PMP/UPnP).
3. New "Peer Relays" (2025+) — a third tier where another tailnet node with good connectivity relays for you, before falling back to DERP.

Failures concentrate in **symmetric NATs** (carrier-grade NAT, some corporate firewalls) — these randomize outbound source ports per destination, defeating port-prediction. Roughly 5-10% of connections stay relayed.

DERP penalty: extra ~30-80ms RTT depending on geography (DERP nodes in NYC, SF, LON, FRA, SYD, BLR, TYO, GRU, JNB and more — 30+ regions). For screen-share this is fine for control plane and audio; video frames want direct. We should expose connection-type ("direct" vs "relay" vs "peer-relay") in the lescreen UI so users can debug bad sessions.

Source: [Connection types](https://tailscale.com/docs/reference/connection-types), [DERP servers](https://tailscale.com/kb/1232/derp-servers), [Peer Relays beta](https://tailscale.com/blog/peer-relays-beta).

## 5. Tailscale Funnel — public sharing without a tailnet

Funnel exposes a tsnet (or tailscaled) listener at `https://lescreen-arya-mbp.tail-scale.ts.net` reachable from the public internet — useful for sharing a session with someone who doesn't have Tailscale.

- **Bandwidth:** undisclosed cap; community reports say 4K video streams without throttling, but all Funnel traffic transits DERP, so practical ceiling is ~100 Mbps – 1 Gbps relay-bound.
- **Security:** TLS terminates at the user's node (Funnel relays don't decrypt), so end-to-end encryption is preserved. **But Funnel itself has no auth** — the URL is public. We must layer our own one-time-grant (signed token in URL fragment, expires in N minutes) before exposing a session.
- **Use case:** "share this session with my support tech for 15 minutes" without making them set up Tailscale.

Source: [Tailscale Funnel docs](https://tailscale.com/docs/features/tailscale-funnel).

## 6. ACLs — fine-grained service authorization

Tailscale's policy file (HuJSON) lets us tag the lescreen daemon and restrict who can reach which port:

```json
{
  "tagOwners": {
    "tag:lescreen-host":   ["autogroup:admin"],
    "tag:lescreen-viewer": ["autogroup:member"]
  },
  "acls": [
    { "action": "accept",
      "src": ["tag:lescreen-viewer", "group:family"],
      "dst": ["tag:lescreen-host:7777"] }
  ],
  "ssh": []
}
```

This is the killer feature for multi-user homes/teams: "my partner can view my screen but not SSH into the same machine." Tags also remove the user-ownership burden — a tagged device authenticates via a `PreAuthKey` we ship with the host installer, so the user never sees a Tailscale login for the lescreen daemon itself (only their personal client).

Source: [ACL syntax](https://tailscale.com/docs/reference/syntax/policy-file), [ACL samples](https://tailscale.com/kb/1192/acl-samples).

## 7. Tailscale SSH as inspiration

Tailscale SSH is keyless: the WireGuard tunnel proves who you are, and ACL `ssh` rules govern access. We can't piggyback the protocol (different wire format), but we can replicate the **trust model** verbatim — no per-app credentials, identity is the tunnel, authorization is JSON ACL. UX target: "click `lescreen-arya-mbp` in the app, screen appears, no passwords ever."

## 8. Cost / license / escape hatch

**Tailscale Free (Personal) plan, as of April 2026:**
- 6 users, **unlimited devices** (the old 100-device cap was removed, per pricing v4).
- Funnel and most features included.
- Free forever for personal use.

That's already enough for 99% of solo users + family. Above that, paid plans start ~$6/user/mo.

**Headscale** ([github.com/juanfont/headscale](https://github.com/juanfont/headscale)) is the BSD-3 self-hosted control plane, fully compatible with stock Tailscale clients. Missing: Funnel/Serve, dynamic ACL, OIDC-group-in-ACL. For users who refuse SaaS or hit limits, "point your Tailscale clients at our Headscale" is a clean escape hatch — we can even ship a one-line `docker run headscale` mode in the lescreen-host installer for true self-hosters.

Sources: [Tailscale pricing](https://tailscale.com/pricing), [Headscale](https://github.com/juanfont/headscale).

## 9. iOS WireGuard direct (no Tailscale.app)

If the user refuses to install Tailscale.app, the iOS lescreen client can still speak WireGuard to the host using `WireGuardKit` (Apple's Swift package, MIT/GPLv2 dual). Architecture:

- Host runs `tsnet` (or full tailscaled).
- iOS app embeds a NetworkExtension (PacketTunnelProvider) using WireGuardKit.
- We hand the iOS app a WireGuard config (host pubkey, our private key, allowed IPs, endpoint).

Caveats: NetworkExtension entitlement requires Apple Developer Program ($99/yr). Only one system-wide tunnel can be active, so it conflicts with Tailscale.app. We must run our own little control-plane (issue keys, distribute peer config). At that point we've reinvented half of Headscale — strong argument to just require Tailscale.app on iOS.

Source: [wireguard-apple](https://github.com/WireGuard/wireguard-apple).

## 10. Pure-WebRTC fallback

For users who refuse anything WireGuard-shaped, plain WebRTC works:
- We run a signaling server (cheap — websocket on a $5 VPS).
- ICE handles NAT (STUN free via Google/Cloudflare; TURN ~$0.01/GB if relay needed — budget item).
- DataChannel for control, RTP/SCTP for video, mature codec story (VP9, AV1, H.264).

This is more code and more ops (signaling, TURN, our own auth) but reaches every browser without installing anything. For a "share to anonymous viewer" mode it pairs well with Funnel (Funnel hosts the signaling endpoint at our public URL).

## Recommendation: Tailscale-first, Tailscale-aware

**Argument for require-Tailscale:**
- Simplest possible UX. Auth, NAT traversal, ACLs, hostname/cert all free.
- We ship one binary, not three. Less attack surface, less ops.
- Honest positioning: "lescreen for Tailscale users" is a real, defensible niche given Tailscale has 2M+ users.

**Argument against require-Tailscale:**
- Locks out browsers, casual viewers, "share with grandma" scenarios.
- Vendor risk (acquisition, pricing changes — Headscale mitigates but isn't free either).
- iOS friction if user doesn't already have Tailscale.app.

**Recommendation:** ship in three layered modes, in this order:

1. **Tailscale mode (default, ship first).** Host = `tsnet` binary, viewer = native app on tailnet. WhoIs-based auth, ACL-based authz, MagicDNS for discovery. This gets us to a working product in the smallest amount of code and the cleanest security story.
2. **Funnel mode (ship second).** One-off public links for ad-hoc sharing. Reuses #1's transport. Implementation is ~50 lines.
3. **WebRTC mode (ship third, opt-in).** For the "no Tailscale" market segment. Self-host signaling, optional TURN, our own short-lived JWT auth. Different code path, document it as the "advanced" mode.

We do **not** require users to use Tailscale's hosted control plane — Headscale support is a config flag (`--control-url=...`), and we document the self-host story prominently. That neutralizes vendor-lock criticism while keeping mode #1's UX win.

## 11. tsnet server skeleton — Go code

```go
package main

import (
	"context"
	"fmt"
	"log"
	"net/http"

	"tailscale.com/client/tailscale"
	"tailscale.com/tsnet"
)

func main() {
	srv := &tsnet.Server{
		Hostname: "lescreen-host",
		Dir:      "/var/lib/lescreen/tsnet",       // state: keys, certs, prefs
		AuthKey:  os.Getenv("TS_AUTHKEY"),         // tagged pre-auth key
		// Hostname -> lescreen-host.<tailnet>.ts.net
	}
	defer srv.Close()

	ln, err := srv.Listen("tcp", ":7777")
	if err != nil {
		log.Fatal(err)
	}

	lc, err := srv.LocalClient()
	if err != nil {
		log.Fatal(err)
	}

	mux := http.NewServeMux()
	mux.HandleFunc("/session", func(w http.ResponseWriter, r *http.Request) {
		who, err := lc.WhoIs(r.Context(), r.RemoteAddr)
		if err != nil {
			http.Error(w, "unauthenticated peer", http.StatusUnauthorized)
			return
		}
		// who.UserProfile.LoginName e.g. "arya@gmail.com"
		// who.Node.Name             e.g. "ipad-arya.tail-scale.ts.net"
		// who.Node.Tags             e.g. ["tag:lescreen-viewer"]
		if !authorized(who) {
			http.Error(w, fmt.Sprintf("forbidden: %s", who.UserProfile.LoginName),
				http.StatusForbidden)
			return
		}
		// upgrade to lescreen wire protocol — identity is now trusted
		startSession(w, r, who)
	})

	log.Fatal(http.Serve(ln, mux))
}

func authorized(who *tailscale.WhoIsResponse) bool {
	for _, tag := range who.Node.Tags {
		if tag == "tag:lescreen-viewer" {
			return true
		}
	}
	// fallback: explicit user allowlist
	return allowedLogins[who.UserProfile.LoginName]
}
```

Three lines (`tsnet.Server`, `Listen`, `LocalClient().WhoIs`) replace what would otherwise be hundreds of lines of cert pinning, OAuth, NAT traversal, and key management. That's the case for going Tailscale-first.

---

**Sources**
- [tsnet docs](https://tailscale.com/kb/1244/tsnet) · [pkg.go.dev/tsnet](https://pkg.go.dev/tailscale.com/tsnet) · [tsnet blog](https://tailscale.com/blog/tsup-tsnet)
- [Connection types](https://tailscale.com/docs/reference/connection-types) · [DERP servers](https://tailscale.com/kb/1232/derp-servers) · [Peer Relays](https://tailscale.com/blog/peer-relays-beta)
- [Funnel](https://tailscale.com/docs/features/tailscale-funnel)
- [Policy file syntax](https://tailscale.com/docs/reference/syntax/policy-file) · [ACL samples](https://tailscale.com/kb/1192/acl-samples)
- [Pricing](https://tailscale.com/pricing) · [Free plans](https://tailscale.com/docs/account/manage-plans/free-plans-discounts)
- [Headscale](https://github.com/juanfont/headscale)
- [wireguard-apple](https://github.com/WireGuard/wireguard-apple)
- [tsnet.Server API](https://tailscale.com/docs/reference/tsnet-server-api) · [Hello tsnet](https://tailscale.com/docs/features/tsnet/how-to/create-basic-tsnet-app)
